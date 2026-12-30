//! Arquivo VHDX dinâmico, segundo a especificação \[MS-VHDX\] da Microsoft.
//!
//! O Arca sabe quais blocos vão existir antes de copiar o primeiro. Por isso
//! tudo que não é conteúdo (cabeçalhos, tabelas e metadados) sai pronto em
//! [`inicio_do_arquivo`], e os blocos vêm depois, em ordem. O arquivo é gravado
//! do começo ao fim sem voltar, e um SHA-256 só cobre todos os bytes dele.

use crate::crc::crc32c;
use crate::erro::{Erro, Local, Resultado};
use crate::fonte::{Fonte, ler_trecho, u16_em, u32_em, u64_em};
use std::io;
use uuid::{Uuid, uuid};

const KB: u64 = 1 << 10;
const MB: u64 = 1 << 20;

/// Tamanho do bloco. Menor desperdiça menos espaço com arquivos espalhados.
pub const TAM_BLOCO: u64 = 2 * MB;

const POS_CABECALHOS: [u64; 2] = [64 * KB, 128 * KB];
const POS_REGIOES: [u64; 2] = [192 * KB, 256 * KB];
const POS_LOG: u64 = MB;
const TAM_LOG: u64 = MB;
const POS_METADADOS: u64 = 2 * MB;
const TAM_METADADOS: u64 = MB;
const POS_BAT: u64 = 3 * MB;
/// Onde começam os itens dentro da região de metadados.
const ITENS: usize = 64 << 10;

const REGIAO_BAT: Uuid = uuid!("2dc27766-f623-4200-9d64-115e9bfd4a08");
const REGIAO_METADADOS: Uuid = uuid!("8b7ca206-4790-4b9a-b8fe-575f050f886e");
const META_PARAMETROS: Uuid = uuid!("caa16737-fa36-4d43-b3b6-33f0aa44e76b");
const META_TAMANHO: Uuid = uuid!("2fa54224-cd1b-4876-b211-5dbed83bf4b8");
const META_ID: Uuid = uuid!("beca12ab-b2e6-4523-93ef-c309e000c746");
const META_SETOR_LOGICO: Uuid = uuid!("8141bf1d-a96f-4709-ba47-f233a8faab5f");
const META_SETOR_FISICO: Uuid = uuid!("cda348c7-445d-4471-9cc9-e9885251c556");

const VIRTUAL: u32 = 1 << 1;
const OBRIGATORIO: u32 = 1 << 2;
const TEM_PAI: u32 = 1 << 1;
const BLOCO_PRESENTE: u64 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometria {
    /// Bytes do disco virtual, iguais aos do disco copiado.
    pub tamanho_disco: u64,
    pub setor_logico: u32,
    pub setor_fisico: u32,
}

impl Geometria {
    pub fn total_de_blocos(&self) -> u64 {
        self.tamanho_disco.div_ceil(TAM_BLOCO)
    }

    /// Quantos blocos de conteúdo há entre duas entradas de mapa de setores.
    fn razao(&self) -> u64 {
        (1 << 23) * u64::from(self.setor_logico) / TAM_BLOCO
    }

    fn entradas_da_bat(&self) -> u64 {
        let blocos = self.total_de_blocos();
        blocos + blocos.saturating_sub(1) / self.razao()
    }

    /// Bytes antes do primeiro bloco de conteúdo.
    pub fn tamanho_do_inicio(&self) -> u64 {
        POS_BAT + (self.entradas_da_bat() * 8).next_multiple_of(MB)
    }

    /// Tamanho final do arquivo. É exato, e não estimativa.
    pub fn tamanho_do_arquivo(&self, blocos_presentes: u64) -> u64 {
        self.tamanho_do_inicio() + blocos_presentes * TAM_BLOCO
    }
}

/// Monta tudo que vem antes do primeiro bloco. `presentes` tem os números dos
/// blocos que serão gravados em seguida, na ordem em que serão gravados.
pub fn inicio_do_arquivo(geo: &Geometria, presentes: &[u64]) -> Vec<u8> {
    let mut a = vec![0u8; geo.tamanho_do_inicio() as usize];
    let tam_bat = geo.tamanho_do_inicio() - POS_BAT;

    a[..8].copy_from_slice(b"vhdxfile");
    let criador: Vec<u8> = "Arca".encode_utf16().flat_map(u16::to_le_bytes).collect();
    a[8..8 + criador.len()].copy_from_slice(&criador);

    let (escrita, dados) = (Uuid::new_v4(), Uuid::new_v4());
    for (i, pos) in POS_CABECALHOS.into_iter().enumerate() {
        let c = &mut a[pos as usize..][..4096];
        c[..4].copy_from_slice(b"head");
        por_u64(c, 8, i as u64 + 1);
        c[16..32].copy_from_slice(&escrita.to_bytes_le());
        c[32..48].copy_from_slice(&dados.to_bytes_le());
        // LogGuid (48..64) fica zerado: não há nada no log para refazer.
        c[66..68].copy_from_slice(&1u16.to_le_bytes());
        por_u32(c, 68, TAM_LOG as u32);
        por_u64(c, 72, POS_LOG);
        selar(c);
    }

    for pos in POS_REGIOES {
        let r = &mut a[pos as usize..][..ITENS];
        r[..4].copy_from_slice(b"regi");
        por_u32(r, 8, 2);
        let regioes = [
            (REGIAO_BAT, POS_BAT, tam_bat),
            (REGIAO_METADADOS, POS_METADADOS, TAM_METADADOS),
        ];
        for (e, (id, onde, tam)) in r[16..].chunks_exact_mut(32).zip(regioes) {
            e[..16].copy_from_slice(&id.to_bytes_le());
            por_u64(e, 16, onde);
            por_u32(e, 24, tam as u32);
            por_u32(e, 28, 1);
        }
        selar(r);
    }

    let m = &mut a[POS_METADADOS as usize..][..TAM_METADADOS as usize];
    m[..8].copy_from_slice(b"metadata");
    let itens: [(Uuid, u32, Vec<u8>); 5] = [
        (
            META_PARAMETROS,
            OBRIGATORIO,
            [(TAM_BLOCO as u32).to_le_bytes(), [0; 4]].concat(),
        ),
        (
            META_TAMANHO,
            VIRTUAL | OBRIGATORIO,
            geo.tamanho_disco.to_le_bytes().to_vec(),
        ),
        (
            META_ID,
            VIRTUAL | OBRIGATORIO,
            Uuid::new_v4().to_bytes_le().to_vec(),
        ),
        (
            META_SETOR_LOGICO,
            VIRTUAL | OBRIGATORIO,
            geo.setor_logico.to_le_bytes().to_vec(),
        ),
        (
            META_SETOR_FISICO,
            VIRTUAL | OBRIGATORIO,
            geo.setor_fisico.to_le_bytes().to_vec(),
        ),
    ];
    m[10..12].copy_from_slice(&(itens.len() as u16).to_le_bytes());
    let mut onde = ITENS;
    for (i, (id, marcas, valor)) in itens.into_iter().enumerate() {
        let e = &mut m[32 * (i + 1)..][..32];
        e[..16].copy_from_slice(&id.to_bytes_le());
        por_u32(e, 16, onde as u32);
        por_u32(e, 20, valor.len() as u32);
        por_u32(e, 24, marcas);
        m[onde..onde + valor.len()].copy_from_slice(&valor);
        onde += valor.len();
    }

    let bat = &mut a[POS_BAT as usize..];
    for (i, bloco) in presentes.iter().enumerate() {
        let onde = geo.tamanho_do_arquivo(i as u64);
        // FileOffsetMB ocupa os bits 20 em diante, e `onde` é múltiplo de 1 MB:
        // o próprio deslocamento em bytes já cai no lugar certo.
        por_u64(
            bat,
            (bloco + bloco / geo.razao()) as usize * 8,
            onde | BLOCO_PRESENTE,
        );
    }
    a
}

/// Calcula e grava o CRC-32C, que nas duas estruturas fica nos bytes 4 a 7.
fn selar(estrutura: &mut [u8]) {
    let crc = crc32c(estrutura);
    por_u32(estrutura, 4, crc);
}

fn selo_confere(estrutura: &[u8]) -> bool {
    let mut e = estrutura.to_vec();
    e[4..8].fill(0);
    crc32c(&e) == u32_em(estrutura, 4)
}

fn por_u32(b: &mut [u8], p: usize, v: u32) {
    b[p..p + 4].copy_from_slice(&v.to_le_bytes());
}

fn por_u64(b: &mut [u8], p: usize, v: u64) {
    b[p..p + 8].copy_from_slice(&v.to_le_bytes());
}

/// O disco virtual de dentro da imagem, lido a partir do arquivo.
pub struct Leitor<F> {
    arquivo: F,
    pub geometria: Geometria,
    tam_bloco: u64,
    /// Para cada bloco do disco, onde ele está no arquivo.
    blocos: Vec<Option<u64>>,
}

impl<F: Fonte> Leitor<F> {
    pub fn abrir(mut arquivo: F) -> Resultado<Self> {
        let f = &mut arquivo;
        let ruim = |m| Err(Erro::Vhdx(m));

        if ler(f, 0, 8)? != b"vhdxfile" {
            return ruim("o arquivo não começa como um VHDX");
        }
        let mut atual: Option<Vec<u8>> = None;
        for pos in POS_CABECALHOS {
            let c = ler(f, pos, 4096)?;
            let vale = &c[..4] == b"head" && selo_confere(&c);
            if vale && atual.as_ref().is_none_or(|a| u64_em(a, 8) < u64_em(&c, 8)) {
                atual = Some(c);
            }
        }
        let Some(cab) = atual else {
            return ruim("nenhum dos dois cabeçalhos é válido");
        };
        if u16_em(&cab, 66) != 1 {
            return ruim("versão desconhecida");
        }
        if cab[48..64] != [0; 16] {
            return ruim("há gravações pendentes no log: outro programa abriu a imagem");
        }

        let mut tabela = None;
        for pos in POS_REGIOES {
            let r = ler(f, pos, ITENS)?;
            if &r[..4] == b"regi" && selo_confere(&r) {
                tabela = Some(r);
                break;
            }
        }
        let Some(tabela) = tabela else {
            return ruim("nenhuma das duas tabelas de regiões é válida");
        };
        let regiao = |id: Uuid| {
            let n = (u32_em(&tabela, 8) as usize).min(2047);
            tabela[16..]
                .chunks_exact(32)
                .take(n)
                .find(|e| e[..16] == id.to_bytes_le())
                .map(|e| (u64_em(e, 16), u32_em(e, 24) as usize))
        };
        let (Some((pos_bat, tam_bat)), Some((pos_meta, tam_meta))) =
            (regiao(REGIAO_BAT), regiao(REGIAO_METADADOS))
        else {
            return ruim("falta uma região obrigatória");
        };

        let meta = ler(f, pos_meta, tam_meta)?;
        if meta.len() < ITENS || &meta[..8] != b"metadata" {
            return ruim("a região de metadados não é válida");
        }
        let item = |id: Uuid, tam: usize| {
            let n = usize::from(u16_em(&meta, 10)).min(2047);
            meta[32..]
                .chunks_exact(32)
                .take(n)
                .find(|e| e[..16] == id.to_bytes_le() && u32_em(e, 20) as usize == tam)
                .and_then(|e| {
                    let p = u32_em(e, 16) as usize;
                    meta.get(p..p.checked_add(tam)?)
                })
                .ok_or(Erro::Vhdx("falta um metadado obrigatório"))
        };
        let parametros = item(META_PARAMETROS, 8)?;
        let tam_bloco = u64::from(u32_em(parametros, 0));
        if u32_em(parametros, 4) & TEM_PAI != 0 {
            return ruim("é um disco diferencial, e não uma imagem completa");
        }
        if !(MB..=256 * MB).contains(&tam_bloco) || !tam_bloco.is_power_of_two() {
            return ruim("tamanho de bloco inválido");
        }
        let geometria = Geometria {
            tamanho_disco: u64_em(item(META_TAMANHO, 8)?, 0),
            setor_logico: u32_em(item(META_SETOR_LOGICO, 4)?, 0),
            setor_fisico: u32_em(item(META_SETOR_FISICO, 4)?, 0),
        };
        if !matches!(geometria.setor_logico, 512 | 4096)
            || geometria.tamanho_disco > 64 << 40
            || !geometria
                .tamanho_disco
                .is_multiple_of(u64::from(geometria.setor_logico))
        {
            return ruim("geometria inválida");
        }

        let bat = ler(f, pos_bat, tam_bat)?;
        let razao = (1 << 23) * u64::from(geometria.setor_logico) / tam_bloco;
        let total = geometria.tamanho_disco.div_ceil(tam_bloco);
        let mut blocos = Vec::with_capacity(total as usize);
        for b in 0..total {
            let p = (b + b / razao) as usize * 8;
            if p + 8 > bat.len() {
                return ruim("a tabela de blocos é menor que o disco");
            }
            let e = u64_em(&bat, p);
            blocos.push(match e & 7 {
                BLOCO_PRESENTE => {
                    let onde = e & !(MB - 1);
                    if onde < MB || onde.saturating_add(tam_bloco) > f.tamanho() {
                        return ruim("a tabela aponta para fora do arquivo");
                    }
                    Some(onde)
                }
                0..=3 => None,
                _ => return ruim("estado de bloco inválido"),
            });
        }
        Ok(Self {
            arquivo,
            geometria,
            tam_bloco,
            blocos,
        })
    }

    pub fn blocos_presentes(&self) -> u64 {
        self.blocos.iter().flatten().count() as u64
    }
}

impl<F: Fonte> Fonte for Leitor<F> {
    fn tamanho(&self) -> u64 {
        self.geometria.tamanho_disco
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        let fim = pos.checked_add(buf.len() as u64);
        if fim.is_none_or(|f| f > self.tamanho()) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut feito = 0;
        while feito < buf.len() {
            let p = pos + feito as u64;
            let dentro = p % self.tam_bloco;
            let n = (buf.len() - feito).min((self.tam_bloco - dentro) as usize);
            let parte = &mut buf[feito..feito + n];
            match self.blocos[(p / self.tam_bloco) as usize] {
                Some(onde) => {
                    parte.copy_from_slice(&ler_trecho(&mut self.arquivo, onde + dentro, n)?)
                }
                None => parte.fill(0),
            }
            feito += n;
        }
        Ok(())
    }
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

    fn geo(tamanho_disco: u64, setor: u32) -> Geometria {
        Geometria {
            tamanho_disco,
            setor_logico: setor,
            setor_fisico: 4096,
        }
    }

    #[test]
    fn tabela_de_blocos_conta_as_entradas_intercaladas() {
        // Com setor de 512, há uma entrada extra a cada 2048 blocos (4 GB).
        assert_eq!(geo(4 << 30, 512).entradas_da_bat(), 2048);
        assert_eq!(geo((4 << 30) + 512, 512).entradas_da_bat(), 2050);
        // Com setor de 4096, a cada 16384 blocos (32 GB).
        assert_eq!(geo(32 << 30, 4096).entradas_da_bat(), 16384);
        assert_eq!(geo((32 << 30) + 4096, 4096).entradas_da_bat(), 16386);
    }

    #[test]
    fn grava_e_rele_blocos_dos_dois_lados_da_entrada_intercalada() {
        let g = geo(5 << 30, 512);
        let presentes = [0, 2047, 2048, 2559];
        let mut a = inicio_do_arquivo(&g, &presentes);
        for b in presentes {
            a.extend(std::iter::repeat_n((b % 251) as u8 + 1, TAM_BLOCO as usize));
        }
        assert_eq!(a.len() as u64, g.tamanho_do_arquivo(4));

        let mut l = Leitor::abrir(a).unwrap();
        assert_eq!(l.geometria, g);
        assert_eq!(l.blocos_presentes(), 4);
        for b in presentes {
            let v = ler_trecho(&mut l, b * TAM_BLOCO + 5, 3).unwrap();
            assert_eq!(v, [(b % 251) as u8 + 1; 3]);
        }
        // Leitura que atravessa um bloco presente e um ausente.
        let v = ler_trecho(&mut l, TAM_BLOCO - 2, 4).unwrap();
        assert_eq!(v, [1, 1, 0, 0]);
    }

    #[test]
    fn um_cabecalho_estragado_nao_impede_a_abertura_e_dois_impedem() {
        let g = geo(8 << 20, 512);
        let mut a = inicio_do_arquivo(&g, &[]);
        a[(128 << 10) + 100] ^= 1;
        assert!(Leitor::abrir(a.clone()).is_ok());
        a[(64 << 10) + 100] ^= 1;
        assert!(matches!(Leitor::abrir(a), Err(Erro::Vhdx(_))));
    }
}
