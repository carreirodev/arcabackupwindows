//! A cópia: lê os blocos do plano, na ordem, comprime e grava a imagem.
//!
//! São dois SHA-256. O do VHDX é calculado sobre o que foi lido da origem, antes
//! de comprimir: é ele que prova que a compressão não mudou nada. O do arquivo
//! comprimido é calculado antes de ir para o destino, e é igual ao que
//! `Get-FileHash` mostra no Windows.

use crate::comprimida::{Gravado, Gravador, compressor};
use crate::erro::{Erro, Local, Resultado};
use crate::esteira;
use crate::fonte::{Buffer, Fonte};
use crate::plano::{Extensao, Foto, Origem, Plano};
use crate::vhdx::{TAM_BLOCO, inicio_do_arquivo};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel};

/// Blocos lidos esperando a vez. O bastante para o disco não ficar parado.
const FILA: usize = 8;

/// Blocos comprimidos para estimar o tamanho da imagem. Dá uns 3 segundos num
/// SSD e erra cerca de 4%.
const AMOSTRA: u64 = 256;

/// Chamado com (bytes feitos, bytes no total). Na cópia, do VHDX; na
/// conferência, do arquivo que está sendo lido.
pub type Progresso<'a> = &'a mut dyn FnMut(u64, u64);

pub fn hexadecimal(resumo: &[u8]) -> String {
    resumo.iter().map(|b| format!("{b:02x}")).collect()
}

/// O que saiu da cópia.
pub struct Copiada {
    /// Do VHDX, antes de comprimir.
    pub sha256_do_vhdx: String,
    pub gravada: Gravado,
}

/// Tamanho aproximado da imagem comprimida, por uma amostra de blocos
/// espalhados pelo disco inteiro.
pub fn estimar(
    plano: &Plano,
    disco: &mut dyn Fonte,
    fotos: &mut [Foto],
    cancelar: &AtomicBool,
) -> Resultado<u64> {
    let total = plano.blocos.len() as u64;
    let amostra = total.min(AMOSTRA);
    let mut compressor = compressor().map_err(Erro::Gravacao)?;
    let mut bloco = Buffer::novo(TAM_BLOCO as usize);
    let mut soma = 0;
    for i in 0..amostra {
        if cancelar.load(Ordering::Relaxed) {
            return Err(Erro::Cancelado);
        }
        let ini = plano.blocos[(i * total / amostra) as usize] * TAM_BLOCO;
        let primeira = plano.extensoes.partition_point(|e| e.fim() <= ini);
        ler_bloco(ini, &plano.extensoes[primeira..], disco, fotos, &mut bloco)?;
        soma += compressor.compress(&bloco).map_err(Erro::Gravacao)?.len() as u64;
    }
    Ok(soma * total / amostra.max(1))
}

/// Copia tudo.
pub fn copiar(
    plano: &Plano,
    disco: &mut dyn Fonte,
    fotos: &mut [Foto],
    destino: &mut (dyn Write + Send),
    progresso: Progresso<'_>,
    cancelar: &AtomicBool,
) -> Resultado<Copiada> {
    let total = plano.tamanho_do_arquivo();
    let mut feito = plano.geometria.tamanho_do_inicio();
    let mut hash = Sha256::new();
    let mut gravador = Gravador::novo(destino);
    gravar_inicio(plano, &mut hash, &mut gravador).map_err(Erro::Gravacao)?;

    // Os blocos passam por quatro etapas ao mesmo tempo: leitura, soma,
    // compressão (em vários núcleos) e gravação.
    let (vazios, livres) = channel::<Buffer>();
    let trabalhadores = (0..esteira::trabalhadores())
        .map(|_| {
            let mut c = compressor()?;
            let vazios = vazios.clone();
            Ok(move |bloco: Buffer| {
                let quadro = c.compress(&bloco);
                // Se a leitura já parou, ninguém precisa do buffer de volta.
                let _ = vazios.send(bloco);
                quadro
            })
        })
        .collect::<io::Result<Vec<_>>>()
        .map_err(Erro::Gravacao)?;
    for _ in 0..FILA + 2 * trabalhadores.len() {
        let _ = vazios.send(Buffer::novo(TAM_BLOCO as usize));
    }
    // Sem isto, a leitura esperaria para sempre se os trabalhadores saíssem.
    drop(vazios);

    std::thread::scope(|escopo| {
        let (cheios, a_somar) = sync_channel::<Buffer>(FILA);
        let (mut entrada, mut quadros) = esteira::montar(escopo, trabalhadores);
        let somador = escopo.spawn(move || {
            for bloco in a_somar {
                hash.update(&bloco[..]);
                if !entrada.enviar(bloco) {
                    break;
                }
            }
            hash
        });
        let gravacao = escopo.spawn(move || {
            // Conta os blocos: uma fila que acaba antes da hora é falha, e não fim.
            for _ in &plano.blocos {
                let quadro = quadros
                    .receber()
                    .ok_or_else(|| io::Error::other("a cópia parou antes do fim"))??;
                gravador.quadro(&quadro, TAM_BLOCO as usize)?;
            }
            gravador.terminar()
        });

        let mut leitura = Ok(());
        let mut resto = &plano.extensoes[..];
        for &numero in &plano.blocos {
            if cancelar.load(Ordering::Relaxed) {
                leitura = Err(Erro::Cancelado);
                break;
            }
            // Só falha se os outros saíram, e o erro deles é o que interessa.
            let Ok(mut bloco) = livres.recv() else { break };
            let ini = numero * TAM_BLOCO;
            while resto.first().is_some_and(|e| e.fim() <= ini) {
                resto = &resto[1..];
            }
            if let Err(e) = ler_bloco(ini, resto, disco, fotos, &mut bloco) {
                leitura = Err(e);
                break;
            }
            if cheios.send(bloco).is_err() {
                break;
            }
            feito += TAM_BLOCO;
            progresso(feito, total);
        }
        drop(cheios);
        let hash = somador.join().expect("a soma não entra em pânico");
        let gravada = gravacao.join().expect("a gravação não entra em pânico");
        leitura?;
        Ok(Copiada {
            gravada: gravada.map_err(Erro::Gravacao)?,
            sha256_do_vhdx: hexadecimal(&hash.finalize()),
        })
    })
}

/// O que vem antes do primeiro bloco: poucos megabytes, quase tudo zero.
fn gravar_inicio(plano: &Plano, hash: &mut Sha256, gravador: &mut Gravador<'_>) -> io::Result<()> {
    let inicio = inicio_do_arquivo(&plano.geometria, &plano.blocos);
    hash.update(&inicio);
    let mut compressor = compressor()?;
    for parte in inicio.chunks(TAM_BLOCO as usize) {
        gravador.quadro(&compressor.compress(parte)?, parte.len())?;
    }
    Ok(())
}

/// Preenche um bloco. O que não está no plano sai zerado.
fn ler_bloco(
    ini: u64,
    extensoes: &[Extensao],
    disco: &mut dyn Fonte,
    fotos: &mut [Foto],
    bloco: &mut [u8],
) -> Resultado<()> {
    let fim = ini + TAM_BLOCO;
    let recorte = |e: &Extensao| (e.inicio.max(ini), e.fim().min(fim));
    let mut zerado_ate = ini;
    let mut resto = extensoes;
    while let Some(primeira) = resto.first().filter(|e| e.inicio < fim) {
        // Pedaços vizinhos da mesma origem são lidos de uma vez, com os buracos
        // entre eles, e os buracos são zerados depois. Um volume fragmentado
        // teria milhares de leituras minúsculas.
        let n = resto
            .iter()
            .take_while(|e| e.inicio < fim && e.origem == primeira.origem)
            .count();
        let (grupo, depois) = resto.split_at(n);
        let (de, _) = recorte(primeira);
        let (_, ate) = recorte(&grupo[n - 1]);
        let parte = &mut bloco[(de - ini) as usize..(ate - ini) as usize];
        if ler(primeira, de, disco, fotos, parte).is_err() {
            // O defeito pode estar num buraco, que não interessa a ninguém.
            for e in grupo {
                let (a, b) = recorte(e);
                let parte = &mut bloco[(a - ini) as usize..(b - ini) as usize];
                ler(e, a, disco, fotos, parte)?;
            }
        }
        for e in grupo {
            let (a, b) = recorte(e);
            bloco[(zerado_ate - ini) as usize..(a - ini) as usize].fill(0);
            zerado_ate = b;
        }
        resto = depois;
    }
    bloco[(zerado_ate - ini) as usize..].fill(0);
    Ok(())
}

fn ler(
    e: &Extensao,
    de: u64,
    disco: &mut dyn Fonte,
    fotos: &mut [Foto],
    parte: &mut [u8],
) -> Resultado<()> {
    let pos = e.na_origem + (de - e.inicio);
    let (fonte, local) = match e.origem {
        Origem::Disco => (disco, Local::Disco),
        Origem::Foto(i) => {
            let inicio_particao = fotos[i].inicio_particao;
            (
                &mut *fotos[i].fonte as &mut dyn Fonte,
                Local::Foto { inicio_particao },
            )
        }
    };
    fonte
        .ler_em(pos, parte)
        .map_err(|causa| Erro::Leitura { local, pos, causa })
}
