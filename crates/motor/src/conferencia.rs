//! A conferência: relê a imagem inteira e diz se ela é fiel (C-1, C-2 e C-3).
//!
//! "Não consegui verificar" nunca vira aprovação: ou volta um [`Laudo`] com
//! defeitos, ou volta um erro.

use crate::comprimida::Comprimida;
use crate::copia::{Progresso, hexadecimal};
use crate::erro::{Erro, Local, Resultado};
use crate::ficha::{Ficha, Forma};
use crate::fonte::{Buffer, Fonte, Janela};
use crate::gpt;
use crate::ntfs::Volume;
use crate::vhdx::Leitor;
use sha2::{Digest, Sha256};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

const PEDACO: u64 = 4 << 20;

#[derive(Debug)]
pub enum Defeito {
    /// O arquivo tem outro tamanho.
    Tamanho { esperado: u64, encontrado: u64 },
    /// O conteúdo mudou em algum ponto.
    Sha256 {
        esperado: String,
        encontrado: String,
    },
    /// O formato da imagem ou a tabela de partições não abre.
    Estrutura(Erro),
    /// As partições da imagem não são as da ficha.
    ParticoesDiferentes,
    /// Um volume NTFS não abre.
    VolumeNtfs { particao: u32 },
}

#[derive(Debug)]
pub struct Laudo {
    pub defeitos: Vec<Defeito>,
}

impl Laudo {
    pub fn aprovada(&self) -> bool {
        self.defeitos.is_empty()
    }
}

/// Confere o arquivo contra a ficha. `arquivo` deve ler do disco de destino, e
/// não do cache do sistema.
pub fn conferir(
    arquivo: Box<dyn Fonte>,
    ficha: &Ficha,
    forma: Forma,
    progresso: Progresso<'_>,
    cancelar: &AtomicBool,
) -> Resultado<Laudo> {
    match forma {
        Forma::Vhdx => conferir_vhdx(arquivo, ficha, progresso, cancelar),
        Forma::Comprimida => {
            let (laudo, imagem) = percorrer(arquivo, ficha, &mut |_| Ok(()), progresso, cancelar)?;
            match imagem {
                Some(imagem) if laudo.aprovada() => laudo_de_dentro(imagem, ficha, vec![]),
                _ => Ok(laudo),
            }
        }
    }
}

type Aberta = Comprimida<Box<dyn Fonte>>;

/// Relê a imagem comprimida, entrega o VHDX a `saida` e compara tudo com a
/// ficha: o arquivo como ele é, que cobre cada byte gravado, e o VHDX de dentro,
/// que cobre a própria compressão.
pub(crate) fn percorrer(
    arquivo: Box<dyn Fonte>,
    ficha: &Ficha,
    saida: &mut (dyn FnMut(&[u8]) -> io::Result<()> + Send),
    progresso: Progresso<'_>,
    cancelar: &AtomicBool,
) -> Resultado<(Laudo, Option<Aberta>)> {
    let Some(esperada) = &ficha.comprimida else {
        return Err(Erro::Ficha("ela é de uma imagem sem compressão".into()));
    };
    let reprovada = |d| {
        let defeitos = vec![d];
        Ok((Laudo { defeitos }, None))
    };
    let tamanho = |esperado, encontrado| Defeito::Tamanho {
        esperado,
        encontrado,
    };
    if arquivo.tamanho() != esperada.tamanho_do_arquivo {
        return reprovada(tamanho(esperada.tamanho_do_arquivo, arquivo.tamanho()));
    }
    let mut imagem = match Comprimida::abrir(arquivo) {
        Err(e @ Erro::Comprimida(_)) => return reprovada(Defeito::Estrutura(e)),
        r => r?,
    };
    if imagem.tamanho() != ficha.imagem.tamanho_do_arquivo {
        return reprovada(tamanho(ficha.imagem.tamanho_do_arquivo, imagem.tamanho()));
    }
    let somas = match imagem.percorrer(saida, progresso, cancelar) {
        Err(e @ Erro::Comprimida(_)) => return reprovada(Defeito::Estrutura(e)),
        r => r?,
    };
    let pares = [
        (&esperada.sha256, somas.comprimida),
        (&ficha.imagem.sha256, somas.original),
    ];
    let defeitos = pares
        .into_iter()
        .filter(|(esperado, encontrado)| *esperado != encontrado)
        .map(|(esperado, encontrado)| Defeito::Sha256 {
            esperado: esperado.clone(),
            encontrado,
        })
        .collect();
    Ok((Laudo { defeitos }, Some(imagem)))
}

fn conferir_vhdx(
    mut arquivo: Box<dyn Fonte>,
    ficha: &Ficha,
    progresso: Progresso<'_>,
    cancelar: &AtomicBool,
) -> Resultado<Laudo> {
    let mut defeitos = Vec::new();
    let tamanho = arquivo.tamanho();
    if tamanho != ficha.imagem.tamanho_do_arquivo {
        defeitos.push(Defeito::Tamanho {
            esperado: ficha.imagem.tamanho_do_arquivo,
            encontrado: tamanho,
        });
        // O SHA-256 não teria como bater; reler tudo só gastaria tempo.
        return Ok(Laudo { defeitos });
    }

    let mut hash = Sha256::new();
    let mut buf = Buffer::novo(PEDACO as usize);
    let mut pos = 0;
    while pos < tamanho {
        if cancelar.load(Ordering::Relaxed) {
            return Err(Erro::Cancelado);
        }
        let n = PEDACO.min(tamanho - pos) as usize;
        arquivo
            .ler_em(pos, &mut buf[..n])
            .map_err(|causa| Erro::Leitura {
                local: Local::Imagem,
                pos,
                causa,
            })?;
        hash.update(&buf[..n]);
        pos += n as u64;
        progresso(pos, tamanho);
    }
    let encontrado = hexadecimal(&hash.finalize());
    if encontrado != ficha.imagem.sha256 {
        defeitos.push(Defeito::Sha256 {
            esperado: ficha.imagem.sha256.clone(),
            encontrado,
        });
    }

    laudo_de_dentro(arquivo, ficha, defeitos)
}

fn laudo_de_dentro(
    vhdx: impl Fonte,
    ficha: &Ficha,
    mut defeitos: Vec<Defeito>,
) -> Resultado<Laudo> {
    match abrir_por_dentro(vhdx, ficha) {
        Ok(mais) => defeitos.extend(mais),
        Err(e @ Erro::Leitura { .. }) => return Err(e),
        Err(e) => defeitos.push(Defeito::Estrutura(e)),
    }
    Ok(Laudo { defeitos })
}

/// C-2: a tabela de partições e os volumes NTFS abrem a partir da imagem.
fn abrir_por_dentro(vhdx: impl Fonte, ficha: &Ficha) -> Resultado<Vec<Defeito>> {
    let mut imagem = Leitor::abrir(vhdx)?;
    let setor = imagem.geometria.setor_logico;
    let gpt = gpt::ler(&mut imagem, setor)?;

    let mut defeitos = Vec::new();
    let iguais = gpt.particoes.len() == ficha.particoes.len()
        && gpt
            .particoes
            .iter()
            .zip(&ficha.particoes)
            .all(|(a, b)| (a.indice, a.inicio, a.tamanho) == (b.indice, b.inicio, b.tamanho));
    if !iguais || imagem.geometria.tamanho_disco != ficha.disco.tamanho {
        defeitos.push(Defeito::ParticoesDiferentes);
    }
    for p in ficha.particoes.iter().filter(|p| p.ntfs) {
        let mut janela = Janela::nova(&mut imagem, p.inicio, p.tamanho);
        let abriu = Volume::abrir(&mut janela).and_then(|v| v.clusters_em_uso(&mut janela));
        if let Err(f) = abriu {
            f.motivo(Local::Imagem, p.inicio)?;
            defeitos.push(Defeito::VolumeNtfs { particao: p.indice });
        }
    }
    Ok(defeitos)
}
