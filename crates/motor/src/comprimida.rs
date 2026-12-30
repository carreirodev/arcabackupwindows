//! A imagem comprimida: o VHDX cortado em pedaços de até 2 MB, cada um
//! comprimido sozinho com zstd, e no fim um índice de onde cada pedaço está.
//!
//! O formato não é do Arca. É o "seekable format" do próprio projeto zstd
//! (contrib/seekable_format), e qualquer programa que entenda zstd devolve o
//! VHDX original: `zstd -d imagem.vhdx.zst`. O índice permite ler um trecho do
//! meio sem descomprimir o que vem antes.

use crate::copia::{Progresso, hexadecimal};
use crate::erro::{Erro, Local, Resultado};
use crate::esteira;
use crate::fonte::{Buffer, Fonte, ler_trecho, u32_em};
use crate::vhdx::TAM_BLOCO;
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use zstd::bulk::{Compressor, Decompressor};
use zstd::zstd_safe::CParameter;

/// Medido numa imagem real de 191 GB: o nível 9 economiza mais 3% e demora 12
/// vezes mais.
const NIVEL: i32 = 3;

const MAGICO_DO_QUADRO_DO_INDICE: u32 = 0x184D_2A5E;
const MAGICO_DO_INDICE: u32 = 0x8F92_EAB1;
const TAM_RODAPE: u64 = 9;

/// Leitura do arquivo na conferência.
const PEDACO: u64 = 4 << 20;
const FILA: usize = 4;

pub fn compressor() -> io::Result<Compressor<'static>> {
    let mut c = Compressor::new(NIVEL)?;
    // Cada quadro leva a própria soma: `zstd -t` também sabe testar a imagem.
    c.set_parameter(CParameter::ChecksumFlag(true))?;
    Ok(c)
}

/// Grava os quadros na ordem e, no fim, o índice. Soma tudo que passa por ele.
pub struct Gravador<'a> {
    destino: &'a mut (dyn Write + Send),
    hash: Sha256,
    indice: Vec<u8>,
    tamanho: u64,
}

/// O arquivo comprimido que acabou de ser gravado.
pub struct Gravado {
    pub tamanho: u64,
    pub sha256: String,
}

impl<'a> Gravador<'a> {
    pub fn novo(destino: &'a mut (dyn Write + Send)) -> Self {
        Self {
            destino,
            hash: Sha256::new(),
            indice: vec![],
            tamanho: 0,
        }
    }

    /// `quadro` já vem comprimido; `original` é o tamanho que ele tinha antes.
    pub fn quadro(&mut self, quadro: &[u8], original: usize) -> io::Result<()> {
        self.indice
            .extend_from_slice(&(quadro.len() as u32).to_le_bytes());
        self.indice
            .extend_from_slice(&(original as u32).to_le_bytes());
        self.gravar(quadro)
    }

    pub fn terminar(mut self) -> io::Result<Gravado> {
        let quadros = (self.indice.len() / 8) as u32;
        let mut fim = std::mem::take(&mut self.indice);
        fim.extend_from_slice(&quadros.to_le_bytes());
        fim.push(0);
        fim.extend_from_slice(&MAGICO_DO_INDICE.to_le_bytes());
        self.gravar(&MAGICO_DO_QUADRO_DO_INDICE.to_le_bytes())?;
        self.gravar(&(fim.len() as u32).to_le_bytes())?;
        self.gravar(&fim)?;
        Ok(Gravado {
            tamanho: self.tamanho,
            sha256: hexadecimal(&self.hash.finalize()),
        })
    }

    fn gravar(&mut self, dados: &[u8]) -> io::Result<()> {
        self.destino.write_all(dados)?;
        self.hash.update(dados);
        self.tamanho += dados.len() as u64;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct Quadro {
    /// Onde começa no arquivo comprimido.
    onde: u64,
    tam: usize,
    /// Onde começa no VHDX.
    inicio: u64,
    original: usize,
}

/// Os dois resumos, calculados numa passada só pelo arquivo.
pub struct Somas {
    pub comprimida: String,
    pub original: String,
}

/// Lê o VHDX de dentro da imagem comprimida, como se ela não fosse comprimida.
pub struct Comprimida<F> {
    arquivo: F,
    quadros: Vec<Quadro>,
    tamanho: u64,
    descompressor: Decompressor<'static>,
    /// O último quadro usado. As leituras costumam ser vizinhas.
    aberto: Option<(usize, Vec<u8>)>,
}

impl<F: Fonte> Comprimida<F> {
    pub fn abrir(mut arquivo: F) -> Resultado<Self> {
        let ruim = |m| Err(Erro::Comprimida(m));
        let f = &mut arquivo;
        let total = f.tamanho();
        let Some(pos_rodape) = total.checked_sub(TAM_RODAPE) else {
            return ruim("o arquivo é pequeno demais");
        };
        let rodape = ler(f, pos_rodape, TAM_RODAPE as usize)?;
        if u32_em(&rodape, 5) != MAGICO_DO_INDICE {
            return ruim("o índice do fim não está lá: o arquivo pode estar cortado");
        }
        if rodape[4] != 0 {
            return ruim("o índice é de um tipo que o Arca não grava");
        }
        let n = u32_em(&rodape, 0) as usize;
        let tam_indice = n as u64 * 8 + TAM_RODAPE;
        let Some(pos_indice) = total.checked_sub(tam_indice + 8) else {
            return ruim("o índice não cabe no arquivo");
        };
        let cabeca = ler(f, pos_indice, 8)?;
        if u32_em(&cabeca, 0) != MAGICO_DO_QUADRO_DO_INDICE
            || u64::from(u32_em(&cabeca, 4)) != tam_indice
        {
            return ruim("o começo do índice não confere");
        }
        let indice = ler(f, pos_indice + 8, n * 8)?;

        let maior = zstd::zstd_safe::compress_bound(TAM_BLOCO as usize);
        let (mut onde, mut inicio) = (0u64, 0u64);
        let mut quadros = Vec::with_capacity(n);
        for e in indice.chunks_exact(8) {
            let (tam, original) = (u32_em(e, 0) as usize, u32_em(e, 4) as usize);
            if tam > maior || !(1..=TAM_BLOCO as usize).contains(&original) {
                return ruim("um pedaço tem tamanho impossível");
            }
            quadros.push(Quadro {
                onde,
                tam,
                inicio,
                original,
            });
            onde += tam as u64;
            inicio += original as u64;
        }
        if onde != pos_indice {
            return ruim("o índice não corresponde ao arquivo");
        }
        Ok(Self {
            arquivo,
            quadros,
            tamanho: inicio,
            descompressor: Decompressor::new().map_err(sem_memoria)?,
            aberto: None,
        })
    }

    /// Lê o arquivo do primeiro ao último byte, entrega o VHDX a `saida` na
    /// ordem e soma os dois. Se um pedaço não abrir, volta `Erro::Comprimida`.
    pub fn percorrer(
        &mut self,
        saida: &mut (dyn FnMut(&[u8]) -> io::Result<()> + Send),
        progresso: Progresso<'_>,
        cancelar: &AtomicBool,
    ) -> Resultado<Somas> {
        let total = self.arquivo.tamanho();
        let (arquivo, quadros) = (&mut self.arquivo, &self.quadros[..]);
        let trabalhadores = (0..esteira::trabalhadores())
            .map(|_| {
                let mut d = Decompressor::new()?;
                Ok(move |(q, dados): (Quadro, Vec<u8>)| abrir_quadro(&mut d, &q, &dados))
            })
            .collect::<io::Result<Vec<_>>>()
            .map_err(sem_memoria)?;

        std::thread::scope(|escopo| {
            let (cheios, a_cortar) = sync_channel::<(Buffer, usize)>(FILA);
            let (vazios, livres) = sync_channel::<Buffer>(FILA + 2);
            for _ in 0..FILA + 2 {
                vazios.send(Buffer::novo(PEDACO as usize)).unwrap();
            }
            let (mut entrada, mut abertos) = esteira::montar(escopo, trabalhadores);

            // Soma o arquivo como ele é e separa os quadros.
            let cortador = escopo.spawn(move || {
                let mut hash = Sha256::new();
                let mut faltam = quadros.iter();
                let mut atual = faltam.next();
                let mut dados = vec![];
                for (buf, n) in a_cortar {
                    hash.update(&buf[..n]);
                    let mut resto = &buf[..n];
                    while let Some(q) = atual {
                        let (parte, depois) = resto.split_at(resto.len().min(q.tam - dados.len()));
                        dados.extend_from_slice(parte);
                        resto = depois;
                        if dados.len() < q.tam {
                            break;
                        }
                        let inteiro = std::mem::take(&mut dados);
                        if !entrada.enviar((*q, inteiro)) {
                            return hash;
                        }
                        atual = faltam.next();
                    }
                    // Se a leitura já parou, ninguém precisa do buffer de volta.
                    let _ = vazios.send(buf);
                }
                hash
            });

            // Soma o VHDX que sai de dentro.
            let somador = escopo.spawn(move || {
                let mut hash = Sha256::new();
                for _ in quadros {
                    let dados = abertos
                        .receber()
                        .ok_or(Erro::Comprimida("a leitura parou antes do fim"))??;
                    hash.update(&dados);
                    saida(&dados).map_err(Erro::Gravacao)?;
                }
                Ok(hash)
            });

            let mut leitura = Ok(());
            let mut pos = 0;
            while pos < total {
                if cancelar.load(Ordering::Relaxed) {
                    leitura = Err(Erro::Cancelado);
                    break;
                }
                // Só falha se os outros saíram, e o erro deles é o que interessa.
                let Ok(mut buf) = livres.recv() else { break };
                let n = PEDACO.min(total - pos) as usize;
                if let Err(causa) = arquivo.ler_em(pos, &mut buf[..n]) {
                    leitura = Err(Erro::Leitura {
                        local: Local::Imagem,
                        pos,
                        causa,
                    });
                    break;
                }
                if cheios.send((buf, n)).is_err() {
                    break;
                }
                pos += n as u64;
                progresso(pos, total);
            }
            drop(cheios);
            // Uma imagem pequena é lida inteira antes de dar tempo de cancelar.
            if leitura.is_ok() && cancelar.load(Ordering::Relaxed) {
                leitura = Err(Erro::Cancelado);
            }
            let comprimida = cortador.join().expect("a soma não entra em pânico");
            let original: Resultado<Sha256> = somador.join().expect("a soma não entra em pânico");
            leitura?;
            let original = original?;
            Ok(Somas {
                comprimida: hexadecimal(&comprimida.finalize()),
                original: hexadecimal(&original.finalize()),
            })
        })
    }
}

impl<F: Fonte> Fonte for Comprimida<F> {
    fn tamanho(&self) -> u64 {
        self.tamanho
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        let fim = pos.checked_add(buf.len() as u64);
        if fim.is_none_or(|f| f > self.tamanho) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut i = self.quadros.partition_point(|q| q.inicio <= pos);
        let mut feito = 0;
        while feito < buf.len() {
            // O primeiro quadro começa em zero, então `i` começa em 1 ou mais.
            let q = self.quadros[i - 1];
            if self.aberto.as_ref().is_none_or(|(n, _)| *n != i) {
                let dados = ler_trecho(&mut self.arquivo, q.onde, q.tam)?;
                let aberto = abrir_quadro(&mut self.descompressor, &q, &dados)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                self.aberto = Some((i, aberto));
            }
            let (_, dados) = self.aberto.as_ref().expect("acabou de ser aberto");
            let dados = &dados[(pos + feito as u64 - q.inicio) as usize..];
            let n = dados.len().min(buf.len() - feito);
            buf[feito..feito + n].copy_from_slice(&dados[..n]);
            feito += n;
            i += 1;
        }
        Ok(())
    }
}

fn abrir_quadro(d: &mut Decompressor<'_>, q: &Quadro, dados: &[u8]) -> Resultado<Vec<u8>> {
    match d.decompress(dados, q.original) {
        Ok(v) if v.len() == q.original => Ok(v),
        _ => Err(Erro::Comprimida("um pedaço não abre: o conteúdo mudou")),
    }
}

/// O zstd só se recusa a começar quando falta memória.
fn sem_memoria(e: io::Error) -> Erro {
    Erro::Ambiente(format!("Não foi possível preparar a compressão ({e})."))
}

fn ler(f: &mut dyn Fonte, pos: u64, tam: usize) -> Resultado<Vec<u8>> {
    ler_trecho(f, pos, tam).map_err(|causa| Erro::Leitura {
        local: Local::Imagem,
        pos,
        causa,
    })
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Três pedaços de tamanhos diferentes: repetido, variado e zerado.
    fn exemplo() -> (Vec<u8>, Vec<u8>) {
        let mut x = 1u32;
        let variado = (0..TAM_BLOCO).map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        });
        let pedacos = [vec![7; 5000], variado.collect(), vec![0; 1 << 20]];
        let mut arquivo = vec![];
        let mut g = Gravador::novo(&mut arquivo);
        let mut c = compressor().unwrap();
        for p in &pedacos {
            g.quadro(&c.compress(p).unwrap(), p.len()).unwrap();
        }
        let feito = g.terminar().unwrap();
        assert_eq!(feito.tamanho, arquivo.len() as u64);
        assert_eq!(feito.sha256, hexadecimal(&Sha256::digest(&arquivo)));
        (pedacos.concat(), arquivo)
    }

    fn percorrer(arquivo: Vec<u8>) -> Resultado<(Vec<u8>, Somas)> {
        let mut saida = vec![];
        let mut gravar = |d: &[u8]| {
            saida.extend_from_slice(d);
            Ok(())
        };
        let somas = Comprimida::abrir(arquivo)?.percorrer(
            &mut gravar,
            &mut |_, _| {},
            &AtomicBool::new(false),
        )?;
        Ok((saida, somas))
    }

    #[test]
    fn devolve_o_original_inteiro_e_qualquer_trecho() {
        let (original, arquivo) = exemplo();
        let (saida, somas) = percorrer(arquivo.clone()).unwrap();
        assert!(saida == original);
        assert_eq!(somas.original, hexadecimal(&Sha256::digest(&original)));
        assert_eq!(somas.comprimida, hexadecimal(&Sha256::digest(&arquivo)));

        let mut c = Comprimida::abrir(arquivo).unwrap();
        assert_eq!(c.tamanho(), original.len() as u64);
        let fim = original.len();
        for (a, b) in [
            (0, 1),
            (0, fim),
            (4999, 5001),
            (5000, 5000),
            (4000, 5000 + (2 << 20) + 9),
            (fim - 1, fim),
            (fim, fim),
        ] {
            let mut buf = vec![1; b - a];
            c.ler_em(a as u64, &mut buf).unwrap();
            assert!(buf == original[a..b], "{a}..{b}");
        }
        assert!(c.ler_em(fim as u64, &mut [0]).is_err());
    }

    /// Escrito pelo Arca, lido pelo código oficial do zstd.
    #[test]
    fn o_indice_e_o_do_projeto_zstd() {
        use zstd::zstd_safe::seekable::Seekable;
        let (original, arquivo) = exemplo();
        let mut s = Seekable::create();
        s.init_buff(&arquivo).unwrap();
        assert_eq!(s.num_frames(), 3);
        let mut meio = vec![0u8; 3000];
        let n = s.decompress(&mut meio[..], 4000).unwrap();
        assert_eq!(n, 3000);
        assert!(meio == original[4000..7000]);
    }

    #[test]
    fn indice_estragado_nunca_passa_nem_derruba_o_programa() {
        let (_, bom) = exemplo();
        assert!(Comprimida::abrir(vec![]).is_err());
        assert!(Comprimida::abrir(vec![0; 8]).is_err());
        for corte in [1, 9, 20, bom.len() / 2] {
            assert!(Comprimida::abrir(bom[..bom.len() - corte].to_vec()).is_err());
        }
        // Todos os bytes do índice, com todos os valores que mudam um bit.
        let indice = bom.len() - (8 + 3 * 8 + 9);
        for p in indice..bom.len() {
            for bit in 0..8 {
                let mut ruim = bom.clone();
                ruim[p] ^= 1 << bit;
                assert!(
                    matches!(percorrer(ruim), Err(Erro::Comprimida(_))),
                    "byte {p}, bit {bit}"
                );
            }
        }
    }

    #[test]
    fn falha_ao_gravar_ou_cancelar_interrompe_sem_travar() {
        let (_, arquivo) = exemplo();
        let mut c = Comprimida::abrir(arquivo).unwrap();
        let mut cheio = |_: &[u8]| Err(io::ErrorKind::StorageFull.into());
        let r = c.percorrer(&mut cheio, &mut |_, _| {}, &AtomicBool::new(false));
        assert!(matches!(r, Err(Erro::Gravacao(_))));
        let r = c.percorrer(&mut |_| Ok(()), &mut |_, _| {}, &AtomicBool::new(true));
        assert!(matches!(r, Err(Erro::Cancelado)));
    }
}
