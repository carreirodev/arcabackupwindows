//! A cópia: lê os blocos do plano, na ordem, e grava o arquivo da imagem.
//!
//! O SHA-256 é calculado sobre o que foi lido da origem, antes de ir para o
//! destino. Ele cobre o arquivo inteiro, do primeiro ao último byte, e por isso
//! é igual ao que `Get-FileHash` mostra no Windows.

use crate::erro::{Erro, Local, Resultado};
use crate::fonte::{Buffer, Fonte};
use crate::plano::{Extensao, Foto, Origem, Plano};
use crate::vhdx::{TAM_BLOCO, inicio_do_arquivo};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;

/// Blocos prontos esperando a gravação. O bastante para o disco não ficar parado.
const FILA: usize = 8;

/// Chamado com (bytes feitos, bytes no total) do arquivo da imagem.
pub type Progresso<'a> = &'a mut dyn FnMut(u64, u64);

pub fn hexadecimal(resumo: &[u8]) -> String {
    resumo.iter().map(|b| format!("{b:02x}")).collect()
}

/// Copia tudo e devolve o SHA-256 do arquivo.
pub fn copiar(
    plano: &Plano,
    disco: &mut dyn Fonte,
    fotos: &mut [Foto],
    destino: &mut (dyn Write + Send),
    progresso: Progresso<'_>,
    cancelar: &AtomicBool,
) -> Resultado<String> {
    let total = plano.tamanho_do_arquivo();
    let inicio = inicio_do_arquivo(&plano.geometria, &plano.blocos);
    let mut feito = inicio.len() as u64;
    let mut hash = Sha256::new();
    hash.update(&inicio);
    destino.write_all(&inicio).map_err(Erro::Gravacao)?;
    drop(inicio);

    std::thread::scope(|escopo| {
        let (cheios, a_gravar) = sync_channel::<Buffer>(FILA);
        let (vazios, livres) = sync_channel::<Buffer>(FILA + 2);
        for _ in 0..FILA + 2 {
            vazios.send(Buffer::novo(TAM_BLOCO as usize)).unwrap();
        }
        let gravador = escopo.spawn(move || {
            for bloco in a_gravar {
                hash.update(&bloco[..]);
                destino.write_all(&bloco)?;
                // Se a leitura já parou, ninguém precisa do buffer de volta.
                let _ = vazios.send(bloco);
            }
            Ok(hash)
        });

        let mut leitura = Ok(());
        let mut resto = &plano.extensoes[..];
        for &numero in &plano.blocos {
            if cancelar.load(Ordering::Relaxed) {
                leitura = Err(Erro::Cancelado);
                break;
            }
            // Só falha se o gravador saiu, e o erro dele é o que interessa.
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
        let gravacao = gravador.join().expect("a gravação não entra em pânico");
        leitura?;
        let hash = gravacao.map_err(Erro::Gravacao)?;
        Ok(hexadecimal(&hash.finalize()))
    })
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
