//! Leitura da tabela de partições GPT, nas duas cópias (B-3 e R-3).
//!
//! Formato: especificação UEFI, capítulo "GUID Partition Table (GPT) Disk Layout".

use crate::crc::crc32;
use crate::erro::{CopiaGpt, DefeitoGpt, Erro, Local, Recusa, Resultado};
use crate::fonte::{Fonte, ler_trecho, u32_em, u64_em};
use uuid::{Uuid, uuid};

pub const TIPO_EFI: Uuid = uuid!("c12a7328-f81f-11d2-ba4b-00a0c93ec93b");
pub const TIPO_RESERVADA: Uuid = uuid!("e3c9e316-0b5c-4db8-817d-f92df00215ae");
pub const TIPO_DADOS: Uuid = uuid!("ebd0a0a2-b9e5-4433-87c0-68b6b72699c7");
pub const TIPO_RECUPERACAO: Uuid = uuid!("de94bba4-06d1-4d40-a16a-bfd50179d6ac");
const TIPO_LDM_METADADOS: Uuid = uuid!("5808c8aa-7e8f-42e0-85d2-e1e90434cfb3");
const TIPO_LDM_DADOS: Uuid = uuid!("af9b60a0-1431-4f62-bc68-3311714a69ad");
const TIPO_STORAGE_SPACES: Uuid = uuid!("e75caf8f-f680-4cee-afa3-b001e56efc2d");

const ASSINATURA: &[u8; 8] = b"EFI PART";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Particao {
    /// Número da entrada na tabela, a partir de 1.
    pub indice: u32,
    pub tipo: Uuid,
    pub guid: Uuid,
    /// Primeiro byte, a partir do começo do disco.
    pub inicio: u64,
    /// Em bytes.
    pub tamanho: u64,
    pub nome: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpt {
    pub guid_disco: Uuid,
    /// Tudo antes deste byte é MBR de proteção e GPT principal.
    pub fim_da_principal: u64,
    /// Tudo a partir deste byte é a GPT de reserva.
    pub inicio_da_reserva: u64,
    /// Em ordem de posição no disco.
    pub particoes: Vec<Particao>,
}

struct Copia {
    guid_disco: Uuid,
    primeiro_util: u64,
    ultimo_util: u64,
    lba_outra: u64,
    lba_entradas: u64,
    entradas: Vec<u8>,
    tam_entrada: usize,
}

/// Lê e valida as duas cópias. Uma tabela com defeito é recusada, nunca consertada.
pub fn ler(disco: &mut dyn Fonte, setor: u32) -> Resultado<Gpt> {
    if setor != 512 && setor != 4096 {
        return Err(Erro::NaoSuportado(Recusa::SetorNaoSuportado {
            bytes: setor,
        }));
    }
    let s = u64::from(setor);
    let total = disco.tamanho() / s;

    let principal = ler_copia(disco, s, total, 1, CopiaGpt::Principal)?;
    let reserva = ler_copia(disco, s, total, principal.lba_outra, CopiaGpt::Reserva)?;
    if reserva.lba_outra != 1
        || reserva.guid_disco != principal.guid_disco
        || reserva.entradas != principal.entradas
        || reserva.primeiro_util != principal.primeiro_util
        || reserva.ultimo_util != principal.ultimo_util
    {
        return Err(defeito(CopiaGpt::Reserva, DefeitoGpt::CopiasDiferentes));
    }

    let mut particoes = Vec::new();
    for (i, e) in principal
        .entradas
        .chunks_exact(principal.tam_entrada)
        .enumerate()
    {
        let tipo = guid(e, 0);
        if tipo.is_nil() {
            continue;
        }
        if tipo == TIPO_LDM_METADADOS || tipo == TIPO_LDM_DADOS {
            return Err(Erro::NaoSuportado(Recusa::DiscoDinamico));
        }
        if tipo == TIPO_STORAGE_SPACES {
            return Err(Erro::NaoSuportado(Recusa::StorageSpaces));
        }
        let (ini, fim) = (u64_em(e, 32), u64_em(e, 40));
        if ini > fim || ini < principal.primeiro_util || fim > principal.ultimo_util {
            return Err(defeito(CopiaGpt::Principal, DefeitoGpt::CampoForaDoDisco));
        }
        let nome: Vec<u16> = e[56..128]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|c| *c != 0)
            .collect();
        particoes.push(Particao {
            indice: i as u32 + 1,
            tipo,
            guid: guid(e, 16),
            inicio: ini * s,
            tamanho: (fim - ini + 1) * s,
            nome: String::from_utf16_lossy(&nome),
        });
    }
    particoes.sort_by_key(|p| p.inicio);
    if particoes
        .windows(2)
        .any(|p| p[0].inicio + p[0].tamanho > p[1].inicio)
    {
        return Err(defeito(
            CopiaGpt::Principal,
            DefeitoGpt::ParticoesSobrepostas,
        ));
    }

    Ok(Gpt {
        guid_disco: principal.guid_disco,
        fim_da_principal: principal.primeiro_util * s,
        inicio_da_reserva: reserva.lba_entradas * s,
        particoes,
    })
}

fn ler_copia(
    disco: &mut dyn Fonte,
    s: u64,
    total: u64,
    lba: u64,
    copia: CopiaGpt,
) -> Resultado<Copia> {
    if lba >= total {
        return Err(match copia {
            CopiaGpt::Principal => Erro::NaoSuportado(Recusa::SemGpt),
            CopiaGpt::Reserva => defeito(copia, DefeitoGpt::CampoForaDoDisco),
        });
    }
    let c = ler_disco(disco, lba * s, s as usize)?;
    if &c[..8] != ASSINATURA {
        // Disco MBR não tem nada parecido com GPT em lugar nenhum. Se a cópia de
        // reserva existe, o disco é GPT e a principal está estragada.
        if copia == CopiaGpt::Principal {
            let fim = ler_disco(disco, (total - 1) * s, 8)?;
            if fim != ASSINATURA {
                return Err(Erro::NaoSuportado(Recusa::SemGpt));
            }
        }
        return Err(defeito(copia, DefeitoGpt::Assinatura));
    }
    let tam_cabecalho = u32_em(&c, 12) as usize;
    if !(92..=c.len()).contains(&tam_cabecalho) {
        return Err(defeito(copia, DefeitoGpt::CrcDoCabecalho));
    }
    let mut zerado = c[..tam_cabecalho].to_vec();
    zerado[16..20].fill(0);
    if crc32(&zerado) != u32_em(&c, 16) {
        return Err(defeito(copia, DefeitoGpt::CrcDoCabecalho));
    }

    let (primeiro_util, ultimo_util) = (u64_em(&c, 40), u64_em(&c, 48));
    let lba_entradas = u64_em(&c, 72);
    let (n, tam_entrada) = (u32_em(&c, 80) as usize, u32_em(&c, 84) as usize);
    let tam_entradas = n.saturating_mul(tam_entrada);
    let fim_entradas = lba_entradas.saturating_add((tam_entradas as u64).div_ceil(s));
    let no_lugar = match copia {
        CopiaGpt::Principal => lba_entradas > lba && fim_entradas <= primeiro_util,
        CopiaGpt::Reserva => lba_entradas > ultimo_util && fim_entradas <= lba,
    };
    if u64_em(&c, 24) != lba
        || primeiro_util > ultimo_util
        || ultimo_util >= total
        || !(128..=4096).contains(&tam_entrada)
        || n == 0
        || tam_entradas > 4 << 20
        || !no_lugar
    {
        return Err(defeito(copia, DefeitoGpt::CampoForaDoDisco));
    }
    let entradas = ler_disco(disco, lba_entradas * s, tam_entradas)?;
    if crc32(&entradas) != u32_em(&c, 88) {
        return Err(defeito(copia, DefeitoGpt::CrcDasEntradas));
    }
    Ok(Copia {
        guid_disco: guid(&c, 56),
        primeiro_util,
        ultimo_util,
        lba_outra: u64_em(&c, 32),
        lba_entradas,
        entradas,
        tam_entrada,
    })
}

fn ler_disco(disco: &mut dyn Fonte, pos: u64, tam: usize) -> Resultado<Vec<u8>> {
    ler_trecho(disco, pos, tam).map_err(|causa| Erro::Leitura {
        local: Local::Disco,
        pos,
        causa,
    })
}

fn defeito(copia: CopiaGpt, defeito: DefeitoGpt) -> Erro {
    Erro::Gpt { copia, defeito }
}

fn guid(b: &[u8], p: usize) -> Uuid {
    Uuid::from_bytes_le(b[p..p + 16].try_into().unwrap())
}
