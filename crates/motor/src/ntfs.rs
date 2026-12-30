//! O mínimo de NTFS para saber quais clusters estão em uso (B-4) e para
//! conferir que o volume abre (C-2).
//!
//! O mapa vem do arquivo de sistema `$Bitmap`, lido da própria fonte. Lido de
//! dentro da foto, ele corresponde exatamente ao instante dela.

use crate::erro::Resultado;
use crate::erro::{Erro, Local};
use crate::fonte::{Buffer, Fonte, ler_trecho, u16_em, u32_em, u64_em};
use std::ops::Range;

const REGISTRO_MFT: u64 = 0;
const REGISTRO_BITMAP: u64 = 6;
const ATRIBUTO_DADOS: u32 = 0x80;
const FIM_DOS_ATRIBUTOS: u32 = 0xFFFF_FFFF;
/// Registros de sistema que todo volume NTFS tem no começo da MFT.
const REGISTROS_DE_SISTEMA: u64 = 12;

/// Por que o mapa não pôde ser usado. Não é erro fatal: a partição passa a ser
/// copiada inteira.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motivo {
    SetorDeBoot,
    RegistroDaMft,
    AtributoDeDados,
    ListaDeTrechos,
    MapaIncoerente,
}

/// Falha ao abrir: ou a leitura falhou (fatal), ou o conteúdo não faz sentido.
#[derive(Debug)]
pub enum Falha {
    Leitura { pos: u64, causa: std::io::Error },
    Conteudo(Motivo),
}

impl Falha {
    /// Separa o que é fatal do que só impede de usar o mapa.
    pub fn motivo(self, local: Local, base: u64) -> Resultado<Motivo> {
        match self {
            Falha::Conteudo(m) => Ok(m),
            Falha::Leitura { pos, causa } => Err(Erro::Leitura {
                local,
                pos: base + pos,
                causa,
            }),
        }
    }
}

type R<T> = std::result::Result<T, Falha>;

/// Um pedaço contíguo do arquivo no volume. `lcn` vazio é trecho esparso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Trecho {
    lcn: Option<u64>,
    clusters: u64,
}

#[derive(Debug)]
pub struct Volume {
    pub tam_cluster: u64,
    pub total_clusters: u64,
    /// Tamanho do volume segundo o próprio NTFS, sem a cópia do setor de boot.
    pub tamanho: u64,
    pub tam_setor: u64,
    tam_registro: usize,
    mft: Vec<Trecho>,
}

/// O setor começa como o de um volume NTFS?
pub fn parece_ntfs(setor_de_boot: &[u8]) -> bool {
    setor_de_boot.get(3..11) == Some(b"NTFS    ")
}

impl Volume {
    pub fn abrir(fonte: &mut dyn Fonte) -> R<Self> {
        let ruim = || Falha::Conteudo(Motivo::SetorDeBoot);
        let b = ler(fonte, 0, 512)?;
        if !parece_ntfs(&b) || b[510..512] != [0x55, 0xAA] {
            return Err(ruim());
        }
        let tam_setor = u64::from(u16_em(&b, 0x0B));
        let setores_por_cluster = match b[0x0D] {
            n @ 1..=0x80 => u64::from(n),
            // Clusters acima de 64 KB guardam o expoente como número negativo.
            n @ 0xF4.. => 1 << (256 - u32::from(n)),
            _ => return Err(ruim()),
        };
        let total_setores = u64_em(&b, 0x28);
        let tam_cluster = tam_setor * setores_por_cluster;
        let tam_registro = match b[0x40] as i8 {
            n if n > 0 => tam_cluster * n as u64,
            n @ -16..=-9 => 1 << -n,
            _ => return Err(ruim()),
        };
        let tamanho = total_setores.checked_mul(tam_setor).ok_or_else(ruim)?;
        if !matches!(tam_setor, 512 | 1024 | 2048 | 4096)
            || !setores_por_cluster.is_power_of_two()
            || tam_cluster > 2 << 20
            || !(512..=65536).contains(&tam_registro)
            || !tam_registro.is_power_of_two()
            || tamanho < tam_cluster
            || tamanho > fonte.tamanho()
        {
            return Err(ruim());
        }
        let total_clusters = total_setores / setores_por_cluster;
        let lcn_mft = u64_em(&b, 0x30);
        if lcn_mft == 0 || lcn_mft >= total_clusters {
            return Err(ruim());
        }

        let mut v = Self {
            tam_cluster,
            total_clusters,
            tamanho,
            tam_setor,
            tam_registro: tam_registro as usize,
            // O bastante para achar o registro 0, que descreve o resto.
            mft: vec![Trecho {
                lcn: Some(lcn_mft),
                clusters: tam_registro.div_ceil(tam_cluster),
            }],
        };
        let (mft, _) = v.dados_do_registro(fonte, REGISTRO_MFT)?;
        if mft.first().and_then(|t| t.lcn) != Some(lcn_mft) {
            return Err(Falha::Conteudo(Motivo::ListaDeTrechos));
        }
        v.mft = mft;
        for n in 0..REGISTROS_DE_SISTEMA {
            v.registro(fonte, n)?;
        }
        Ok(v)
    }

    /// Lê o `$Bitmap` e confere se ele é coerente com o que já se sabe do volume.
    pub fn clusters_em_uso(&self, fonte: &mut dyn Fonte) -> R<Mapa> {
        let incoerente = || Falha::Conteudo(Motivo::MapaIncoerente);
        let (trechos, tam) = self.dados_do_registro(fonte, REGISTRO_BITMAP)?;
        let precisa = self.total_clusters.div_ceil(8);
        if tam < precisa {
            return Err(incoerente());
        }
        let mut bits = Vec::with_capacity(precisa as usize);
        for t in &trechos {
            let falta = precisa - bits.len() as u64;
            if falta == 0 {
                break;
            }
            // O $Bitmap nunca é esparso; se parecer que é, não dá para confiar.
            let lcn = t.lcn.ok_or_else(incoerente)?;
            let n = falta.min(t.clusters * self.tam_cluster) as usize;
            bits.extend(ler(fonte, lcn * self.tam_cluster, n)?);
        }
        if (bits.len() as u64) < precisa {
            return Err(incoerente());
        }
        let mapa = Mapa {
            bits,
            total: self.total_clusters,
        };
        // O setor de boot, a MFT e o próprio mapa ocupam clusters. Se o mapa
        // disser que algum deles está livre, ele não descreve este volume.
        let conhecidos = self.mft.iter().chain(&trechos);
        let ok = mapa.em_uso(0)
            && conhecidos
                .filter_map(|t| t.lcn.map(|l| l..l + t.clusters))
                .all(|r| r.into_iter().all(|c| mapa.em_uso(c)));
        if ok { Ok(mapa) } else { Err(incoerente()) }
    }

    /// Lê um registro da MFT, com os marcadores de setor conferidos e desfeitos.
    fn registro(&self, fonte: &mut dyn Fonte, numero: u64) -> R<Vec<u8>> {
        let ruim = || Falha::Conteudo(Motivo::RegistroDaMft);
        let tam = self.tam_registro as u64;
        let mut r = Vec::with_capacity(self.tam_registro);
        // Com cluster menor que o registro, ele pode cruzar trechos.
        while (r.len() as u64) < tam {
            let vbo = numero * tam + r.len() as u64;
            let pos = self.posicao(&self.mft, vbo).ok_or_else(ruim)?;
            let n = (tam - r.len() as u64).min(self.tam_cluster - vbo % self.tam_cluster);
            r.extend(ler(fonte, pos, n as usize)?);
        }
        if &r[..4] != b"FILE" {
            return Err(ruim());
        }
        let (ini, n) = (usize::from(u16_em(&r, 4)), usize::from(u16_em(&r, 6)));
        // Os marcadores são sempre a cada 512 bytes, qualquer que seja o setor.
        if n != self.tam_registro / 512 + 1 || ini + 2 * n > 510 {
            return Err(ruim());
        }
        let marca = u16_em(&r, ini);
        for i in 1..n {
            let fim = i * 512 - 2;
            if u16_em(&r, fim) != marca {
                return Err(ruim());
            }
            r.copy_within(ini + 2 * i..ini + 2 * i + 2, fim);
        }
        Ok(r)
    }

    /// Os trechos do atributo de dados sem nome, e o tamanho dele em bytes.
    ///
    /// Se o atributo estiver espalhado por vários registros, o tamanho em
    /// trechos não fecha com o declarado e quem chama percebe; para a MFT basta
    /// o começo, que está sempre no registro 0.
    fn dados_do_registro(&self, fonte: &mut dyn Fonte, numero: u64) -> R<(Vec<Trecho>, u64)> {
        let ruim = || Falha::Conteudo(Motivo::AtributoDeDados);
        let r = self.registro(fonte, numero)?;
        let mut p = usize::from(u16_em(&r, 0x14));
        while p + 16 <= r.len() {
            let tipo = u32_em(&r, p);
            if tipo == FIM_DOS_ATRIBUTOS {
                break;
            }
            let tam = u32_em(&r, p + 4) as usize;
            if tam < 24 || !tam.is_multiple_of(8) || p + tam > r.len() {
                return Err(ruim());
            }
            let a = &r[p..p + tam];
            let (nao_residente, tam_nome) = (a[8] != 0, a[9]);
            if tipo == ATRIBUTO_DADOS && tam_nome == 0 {
                if !nao_residente || a.len() < 64 || u64_em(a, 16) != 0 {
                    return Err(ruim());
                }
                let ini = usize::from(u16_em(a, 32));
                let lista = a.get(ini..).ok_or_else(ruim)?;
                return Ok((self.trechos(lista)?, u64_em(a, 48)));
            }
            p += tam;
        }
        Err(ruim())
    }

    fn trechos(&self, mut lista: &[u8]) -> R<Vec<Trecho>> {
        let ruim = || Falha::Conteudo(Motivo::ListaDeTrechos);
        let mut saida = Vec::new();
        let mut lcn = 0i64;
        loop {
            let (&cab, resto) = lista.split_first().ok_or_else(ruim)?;
            if cab == 0 {
                return Ok(saida);
            }
            let (nt, nd) = (usize::from(cab & 0xF), usize::from(cab >> 4));
            if nt == 0 || nt > 8 || nd > 8 || resto.len() < nt + nd {
                return Err(ruim());
            }
            let clusters = inteiro(&resto[..nt]);
            let desloc = inteiro(&resto[nt..nt + nd]);
            lista = &resto[nt + nd..];
            let clusters = u64::try_from(clusters).ok().filter(|c| *c > 0);
            let clusters = clusters.ok_or_else(ruim)?;
            let onde = if nd == 0 {
                None
            } else {
                lcn = lcn.checked_add(desloc).ok_or_else(ruim)?;
                let l = u64::try_from(lcn).map_err(|_| ruim())?;
                let dentro = l
                    .checked_add(clusters)
                    .is_some_and(|f| f <= self.total_clusters);
                if !dentro {
                    return Err(ruim());
                }
                Some(l)
            };
            saida.push(Trecho {
                lcn: onde,
                clusters,
            });
        }
    }

    /// Posição no volume do byte `vbo` do arquivo.
    fn posicao(&self, trechos: &[Trecho], vbo: u64) -> Option<u64> {
        let mut vcn = vbo / self.tam_cluster;
        for t in trechos {
            if vcn < t.clusters {
                return Some((t.lcn? + vcn) * self.tam_cluster + vbo % self.tam_cluster);
            }
            vcn -= t.clusters;
        }
        None
    }
}

/// Mapa de clusters: um bit por cluster, 1 é em uso.
pub struct Mapa {
    bits: Vec<u8>,
    total: u64,
}

impl std::fmt::Debug for Mapa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mapa({} clusters)", self.total)
    }
}

impl Mapa {
    pub fn em_uso(&self, cluster: u64) -> bool {
        cluster < self.total && self.bits[(cluster / 8) as usize] >> (cluster % 8) & 1 == 1
    }

    pub fn total_em_uso(&self) -> u64 {
        self.intervalos().map(|r| r.end - r.start).sum()
    }

    /// Os intervalos contíguos de clusters em uso, em ordem.
    pub fn intervalos(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        let mut pos = 0;
        std::iter::from_fn(move || {
            let ini = self.proximo(pos, true)?;
            let fim = self.proximo(ini, false).unwrap_or(self.total);
            pos = fim;
            Some(ini..fim)
        })
    }

    /// Primeiro cluster a partir de `de` que está (ou não está) em uso.
    fn proximo(&self, de: u64, em_uso: bool) -> Option<u64> {
        let pular = if em_uso { 0x00 } else { 0xFF };
        let mut c = de;
        while c < self.total {
            if c.is_multiple_of(8) && self.bits[(c / 8) as usize] == pular {
                c += 8;
            } else if self.em_uso(c) == em_uso {
                return Some(c);
            } else {
                c += 1;
            }
        }
        None
    }
}

/// Inteiro com sinal, little-endian, de 0 a 8 bytes.
fn inteiro(b: &[u8]) -> i64 {
    let negativo = b.last().is_some_and(|u| u & 0x80 != 0);
    let mut v = if negativo { [0xFF; 8] } else { [0; 8] };
    v[..b.len()].copy_from_slice(b);
    i64::from_le_bytes(v)
}

fn ler(fonte: &mut dyn Fonte, pos: u64, tam: usize) -> R<Vec<u8>> {
    const PEDACO: usize = 1 << 20;
    if tam <= PEDACO {
        return ler_trecho(fonte, pos, tam).map_err(|causa| Falha::Leitura { pos, causa });
    }
    // Leituras muito grandes de uma vez são recusadas por alguns drivers.
    let mut v = Vec::with_capacity(tam);
    let mut buf = Buffer::novo(PEDACO);
    while v.len() < tam {
        let p = pos + v.len() as u64;
        let n = PEDACO.min(tam - v.len());
        if n == PEDACO && p.is_multiple_of(crate::fonte::ALINHAMENTO) {
            fonte
                .ler_em(p, &mut buf)
                .map_err(|causa| Falha::Leitura { pos: p, causa })?;
            v.extend_from_slice(&buf);
        } else {
            v.extend(ler_trecho(fonte, p, n).map_err(|causa| Falha::Leitura { pos: p, causa })?);
        }
    }
    Ok(v)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn inteiros_com_sinal_de_tamanho_variavel() {
        assert_eq!(inteiro(&[]), 0);
        assert_eq!(inteiro(&[0x80]), -128);
        assert_eq!(inteiro(&[0x80, 0x00]), 128);
        assert_eq!(inteiro(&[0x00, 0xFF]), -256);
    }

    #[test]
    fn intervalos_atravessam_bytes_e_param_no_total() {
        // Clusters 1..=16 e 20 em uso; o 22 e o 23 existem no byte, não no volume.
        let m = Mapa {
            bits: vec![0b1111_1110, 0xFF, 0b1101_0001],
            total: 22,
        };
        assert_eq!(m.intervalos().collect::<Vec<_>>(), [1..17, 20..21]);
        assert_eq!(m.total_em_uso(), 17);
        assert!(!m.em_uso(22));
    }

    #[test]
    fn volume_todo_ocupado_e_um_intervalo_so() {
        let m = Mapa {
            bits: vec![0xFF; 3],
            total: 20,
        };
        assert!(m.intervalos().eq(std::iter::once(0..20)));
    }
}
