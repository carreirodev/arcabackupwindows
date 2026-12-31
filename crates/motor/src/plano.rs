//! O que copiar de cada parte do disco, e de onde (B-3, B-4 e B-6).

use crate::erro::{Erro, Local, Recusa, Resultado};
use crate::fonte::{ALINHAMENTO, Fonte, Janela, ler_trecho};
use crate::gpt::{Gpt, Particao};
use crate::ntfs::{self, Motivo, Volume};
use crate::protecao::{self, Impedimento};
use crate::vhdx::{Geometria, TAM_BLOCO};

/// Visão congelada de uma partição, criada antes do plano.
pub struct Foto {
    /// Onde a partição começa no disco.
    pub inicio_particao: u64,
    pub fonte: Box<dyn Fonte>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origem {
    Disco,
    /// Índice na lista de fotos.
    Foto(usize),
}

/// Um pedaço contíguo do disco que vai para a imagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extensao {
    /// Posição no disco, que é também a posição na imagem.
    pub inicio: u64,
    pub tamanho: u64,
    pub origem: Origem,
    /// Posição correspondente na origem.
    pub na_origem: u64,
}

impl Extensao {
    pub fn fim(&self) -> u64 {
        self.inicio + self.tamanho
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sistema {
    Ntfs,
    Fat,
    Desconhecido,
}

/// Quanto da partição é copiado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alcance {
    /// Só os clusters em uso.
    EmUso,
    /// Tudo, porque não é NTFS.
    Inteira,
    /// Tudo, porque o mapa do NTFS não pôde ser lido. O usuário é avisado.
    InteiraPorFalta(Motivo),
}

#[derive(Debug, Clone)]
pub struct ParticaoNoPlano {
    pub particao: Particao,
    pub sistema: Sistema,
    pub origem: Origem,
    /// Tem BitLocker no disco. Na imagem, sai decifrada.
    pub protegida: bool,
    pub alcance: Alcance,
    pub bytes: u64,
}

#[derive(Debug)]
pub struct Plano {
    pub geometria: Geometria,
    pub particoes: Vec<ParticaoNoPlano>,
    /// Em ordem de posição, sem sobreposição.
    pub extensoes: Vec<Extensao>,
    /// Números dos blocos da imagem que terão conteúdo, em ordem.
    pub blocos: Vec<u64>,
}

impl Plano {
    pub fn bytes_a_copiar(&self) -> u64 {
        self.extensoes.iter().map(|e| e.tamanho).sum()
    }

    pub fn tamanho_do_arquivo(&self) -> u64 {
        self.geometria.tamanho_do_arquivo(self.blocos.len() as u64)
    }
}

fn sistema(setor_de_boot: &[u8]) -> Sistema {
    if ntfs::parece_ntfs(setor_de_boot) {
        Sistema::Ntfs
    } else if setor_de_boot.get(82..87) == Some(b"FAT32")
        || setor_de_boot.get(54..57) == Some(b"FAT")
    {
        Sistema::Fat
    } else {
        Sistema::Desconhecido
    }
}

/// O que há no começo de uma partição, lido direto do disco, e se ela tem
/// BitLocker. Com BitLocker, só a foto sabe o sistema de arquivos.
pub fn identificar(disco: &mut dyn Fonte, p: &Particao) -> Resultado<(Sistema, bool)> {
    let boot = ler_trecho(disco, p.inicio, 512).map_err(|causa| Erro::Leitura {
        local: Local::Disco,
        pos: p.inicio,
        causa,
    })?;
    Ok((sistema(&boot), protecao::no_setor(&boot)))
}

pub fn montar(
    disco: &mut dyn Fonte,
    gpt: &Gpt,
    fotos: &mut [Foto],
    geometria: Geometria,
) -> Resultado<Plano> {
    let mut extensoes = vec![Extensao {
        inicio: 0,
        tamanho: gpt.fim_da_principal,
        origem: Origem::Disco,
        na_origem: 0,
    }];
    let mut particoes = Vec::new();

    for p in &gpt.particoes {
        let foto = fotos.iter().position(|f| f.inicio_particao == p.inicio);
        let (_, protegida) = identificar(disco, p)?;
        let (origem, local, base) = match foto {
            Some(i) => {
                if fotos[i].fonte.tamanho() < p.tamanho {
                    return Err(Erro::FotoMenorQueParticao { particao: p.indice });
                }
                let inicio_particao = p.inicio;
                (Origem::Foto(i), Local::Foto { inicio_particao }, 0)
            }
            None => (Origem::Disco, Local::Disco, p.inicio),
        };
        let fonte: &mut dyn Fonte = match foto {
            Some(i) => &mut *fotos[i].fonte,
            None => disco,
        };
        let mut janela = Janela::nova(fonte, base, p.tamanho);
        let boot = ler_trecho(&mut janela, 0, 512).map_err(|causa| Erro::Leitura {
            local,
            pos: base,
            causa,
        })?;
        let sistema = sistema(&boot);
        // K-5: no disco, esta partição está embaralhada. Sem uma foto que a
        // mostre decifrada, não há o que copiar.
        if protegida && (foto.is_none() || sistema != Sistema::Ntfs) {
            return Err(Erro::NaoSuportado(Recusa::BitLocker {
                particao: p.indice,
                motivo: Impedimento::SemFoto,
            }));
        }
        let (alcance, trechos) = match sistema {
            Sistema::Ntfs => match em_uso(&mut janela, p.tamanho) {
                Ok(t) => (Alcance::EmUso, t),
                Err(f) => (
                    Alcance::InteiraPorFalta(f.motivo(local, base)?),
                    vec![(0, p.tamanho)],
                ),
            },
            _ => (Alcance::Inteira, vec![(0, p.tamanho)]),
        };
        particoes.push(ParticaoNoPlano {
            particao: p.clone(),
            sistema,
            origem,
            protegida,
            alcance,
            bytes: trechos.iter().map(|t| t.1).sum(),
        });
        extensoes.extend(trechos.into_iter().map(|(ini, tamanho)| Extensao {
            inicio: p.inicio + ini,
            tamanho,
            origem,
            na_origem: base + ini,
        }));
    }
    extensoes.push(Extensao {
        inicio: gpt.inicio_da_reserva,
        tamanho: geometria.tamanho_disco - gpt.inicio_da_reserva,
        origem: Origem::Disco,
        na_origem: gpt.inicio_da_reserva,
    });

    let blocos = blocos_tocados(&extensoes);
    Ok(Plano {
        geometria,
        particoes,
        extensoes,
        blocos,
    })
}

/// Trechos `(início, tamanho)` a copiar de um volume NTFS, dentro da partição.
fn em_uso(volume: &mut dyn Fonte, tam_particao: u64) -> Result<Vec<(u64, u64)>, ntfs::Falha> {
    let v = Volume::abrir(volume)?;
    let mapa = v.clusters_em_uso(volume)?;
    let mut t: Vec<_> = mapa
        .intervalos()
        .map(|r| (r.start * v.tam_cluster, (r.end - r.start) * v.tam_cluster))
        .collect();
    // Depois do último cluster fica a cópia de reserva do setor de boot, que o
    // mapa não descreve. O bloco final é arredondado para o alinhamento.
    let ini = v.total_clusters * v.tam_cluster;
    let fim = (v.tamanho + v.tam_setor)
        .next_multiple_of(ALINHAMENTO)
        .min(tam_particao);
    if fim > ini {
        t.push((ini, fim - ini));
    }
    Ok(t)
}

fn blocos_tocados(extensoes: &[Extensao]) -> Vec<u64> {
    let mut b: Vec<u64> = Vec::new();
    for e in extensoes.iter().filter(|e| e.tamanho > 0) {
        let (ini, fim) = (e.inicio / TAM_BLOCO, (e.fim() - 1) / TAM_BLOCO);
        let ini = b.last().map_or(ini, |u| ini.max(u + 1));
        b.extend(ini..=fim);
    }
    b
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn blocos_nao_se_repetem_e_ficam_em_ordem() {
        let e = |inicio, tamanho| Extensao {
            inicio,
            tamanho,
            origem: Origem::Disco,
            na_origem: inicio,
        };
        let b = TAM_BLOCO;
        let x = [e(0, 10), e(20, b), e(b + 100, 1), e(4 * b, b), e(5 * b, 0)];
        assert_eq!(blocos_tocados(&x), [0, 1, 4]);
    }
}
