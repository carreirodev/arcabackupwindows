//! Discos de mentira para os testes: GPT montada à mão e um NTFS mínimo.
#![allow(dead_code)]
#![allow(clippy::single_range_in_vec_init)]

use arca_motor::comprimida::Comprimida;
use arca_motor::crc::crc32;
use arca_motor::fonte::{ALINHAMENTO, ArquivoFonte, Fonte};
use arca_motor::gpt;
use arca_motor::gravacao::Destino;
use arca_motor::imagem::Ambiente;
use arca_motor::vhdx::Leitor;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;

pub const MB: u64 = 1 << 20;

pub struct Parte {
    pub tipo: Uuid,
    pub nome: &'static str,
    pub conteudo: Vec<u8>,
}

pub fn parte(tipo: Uuid, nome: &'static str, conteudo: Vec<u8>) -> Parte {
    assert_eq!(conteudo.len() as u64 % MB, 0);
    Parte {
        tipo,
        nome,
        conteudo,
    }
}

/// Um disco GPT com as partições em sequência a partir de 1 MB. O espaço sem
/// partição é preenchido com lixo, para se notar se ele for copiado.
pub fn disco(setor: usize, partes: &[Parte], sobra: u64) -> Vec<u8> {
    let corpo: usize = partes.iter().map(|p| p.conteudo.len()).sum();
    let tam = MB as usize + corpo + sobra as usize + MB as usize;
    let mut d = vec![0xEE; tam];
    let total = (tam / setor) as u64;
    let setores_entradas = (128 * 128usize).div_ceil(setor) as u64;
    let primeiro = 2 + setores_entradas;
    let ultimo = total - 2 - setores_entradas;
    d[..primeiro as usize * setor].fill(0);
    d[(ultimo as usize + 1) * setor..].fill(0);

    let mut entradas = vec![0u8; 128 * 128];
    let mut onde = MB as usize;
    for (e, p) in entradas.chunks_exact_mut(128).zip(partes) {
        d[onde..onde + p.conteudo.len()].copy_from_slice(&p.conteudo);
        e[..16].copy_from_slice(&p.tipo.to_bytes_le());
        e[16..32].copy_from_slice(&Uuid::new_v4().to_bytes_le());
        e[32..40].copy_from_slice(&((onde / setor) as u64).to_le_bytes());
        onde += p.conteudo.len();
        e[40..48].copy_from_slice(&((onde / setor) as u64 - 1).to_le_bytes());
        for (c, u) in e[56..].chunks_exact_mut(2).zip(p.nome.encode_utf16()) {
            c.copy_from_slice(&u.to_le_bytes());
        }
    }

    // MBR de proteção.
    d[450] = 0xEE;
    d[454..458].copy_from_slice(&1u32.to_le_bytes());
    d[458..462].copy_from_slice(&(total as u32 - 1).to_le_bytes());
    d[510..512].copy_from_slice(&[0x55, 0xAA]);

    let guid = Uuid::new_v4();
    let copias = [
        (1, total - 1, 2),
        (total - 1, 1, total - 1 - setores_entradas),
    ];
    for (lba, outra, lba_entradas) in copias {
        let mut c = [0u8; 92];
        c[..8].copy_from_slice(b"EFI PART");
        c[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        c[12..16].copy_from_slice(&92u32.to_le_bytes());
        c[24..32].copy_from_slice(&u64::to_le_bytes(lba));
        c[32..40].copy_from_slice(&u64::to_le_bytes(outra));
        c[40..48].copy_from_slice(&primeiro.to_le_bytes());
        c[48..56].copy_from_slice(&ultimo.to_le_bytes());
        c[56..72].copy_from_slice(&guid.to_bytes_le());
        c[72..80].copy_from_slice(&u64::to_le_bytes(lba_entradas));
        c[80..84].copy_from_slice(&128u32.to_le_bytes());
        c[84..88].copy_from_slice(&128u32.to_le_bytes());
        c[88..92].copy_from_slice(&crc32(&entradas).to_le_bytes());
        let crc = crc32(&c);
        c[16..20].copy_from_slice(&crc.to_le_bytes());
        d[lba as usize * setor..][..92].copy_from_slice(&c);
        d[lba_entradas as usize * setor..][..entradas.len()].copy_from_slice(&entradas);
    }
    d
}

/// Um volume NTFS só com o que o Arca lê: setor de boot, MFT e `$Bitmap`.
///
/// Os clusters em uso têm o byte `marca`; os livres têm 0xDD. O `$Bitmap` fica
/// em dois trechos fora de ordem quando o volume é grande o bastante.
pub fn ntfs_minimo(tam: u64, usados: &[std::ops::Range<u64>], marca: u8) -> Vec<u8> {
    const C: usize = 4096;
    let mut v = vec![0xDD; tam as usize];
    let setores = tam / 512 - 1;
    let clusters = setores / 8;
    let tam_mapa = clusters.div_ceil(8) as usize;
    let c_mapa = tam_mapa.div_ceil(C) as u64;
    let (lcn_mft, lcn_mapa_a, lcn_mapa_b) = (4u64, 40u64, 20u64);
    let metade = c_mapa / 2;

    let mut b = [0u8; 512];
    b[3..11].copy_from_slice(b"NTFS    ");
    b[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
    b[0x0D] = 8;
    b[0x28..0x30].copy_from_slice(&setores.to_le_bytes());
    b[0x30..0x38].copy_from_slice(&lcn_mft.to_le_bytes());
    b[0x38..0x40].copy_from_slice(&2u64.to_le_bytes());
    b[0x40] = 0xF6;
    b[510..512].copy_from_slice(&[0x55, 0xAA]);

    let mut mapa = vec![0u8; tam_mapa.next_multiple_of(C)];
    let sistema = [
        0..1,
        lcn_mft..lcn_mft + 4,
        lcn_mapa_a..lcn_mapa_a + (c_mapa - metade),
        lcn_mapa_b..lcn_mapa_b + metade,
    ];
    for c in sistema.iter().chain(usados).cloned().flatten() {
        mapa[c as usize / 8] |= 1 << (c % 8);
        v[c as usize * C..][..C].fill(marca);
    }

    v[..C].fill(0);
    v[..512].copy_from_slice(&b);
    let fim = v.len() - 512;
    v[fim..].copy_from_slice(&b);

    let mut trechos_mapa = vec![(c_mapa - metade, lcn_mapa_a as i64)];
    if metade > 0 {
        trechos_mapa.push((metade, lcn_mapa_b as i64 - lcn_mapa_a as i64));
    }
    for n in 0..16u64 {
        let reg = match n {
            0 => registro(&[(4, lcn_mft as i64)], 16 * 1024),
            6 => registro(&trechos_mapa, tam_mapa as u64),
            _ => registro(&[], 0),
        };
        v[lcn_mft as usize * C + n as usize * 1024..][..1024].copy_from_slice(&reg);
    }
    let (a, b) = mapa.split_at((c_mapa - metade) as usize * C);
    v[lcn_mapa_a as usize * C..][..a.len()].copy_from_slice(a);
    v[lcn_mapa_b as usize * C..][..b.len()].copy_from_slice(b);
    v
}

fn registro(trechos: &[(u64, i64)], tam: u64) -> [u8; 1024] {
    let mut r = [0u8; 1024];
    r[..4].copy_from_slice(b"FILE");
    r[4..6].copy_from_slice(&48u16.to_le_bytes());
    r[6..8].copy_from_slice(&3u16.to_le_bytes());
    r[0x14..0x16].copy_from_slice(&56u16.to_le_bytes());
    let mut p = 56;
    if !trechos.is_empty() {
        let a = &mut r[p..p + 96];
        a[..4].copy_from_slice(&0x80u32.to_le_bytes());
        a[4..8].copy_from_slice(&96u32.to_le_bytes());
        a[8] = 1;
        a[32..34].copy_from_slice(&64u16.to_le_bytes());
        a[48..56].copy_from_slice(&tam.to_le_bytes());
        let mut q = 64;
        for (n, desloc) in trechos {
            a[q] = 0x22;
            a[q + 1..q + 3].copy_from_slice(&(*n as u16).to_le_bytes());
            a[q + 3..q + 5].copy_from_slice(&(*desloc as i16).to_le_bytes());
            q += 5;
        }
        p += 96;
    }
    r[p..p + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    // Os dois últimos bytes de cada setor trocam de lugar com a marca.
    r[48..50].copy_from_slice(&7u16.to_le_bytes());
    for s in 1..3 {
        let fim = s * 512 - 2;
        r.copy_within(fim..fim + 2, 48 + 2 * s);
        r[fim..fim + 2].copy_from_slice(&7u16.to_le_bytes());
    }
    r
}

/// EFI, reservada e um NTFS de 64 MB com os clusters pedidos em uso.
pub fn disco_de_windows(setor: usize, usados: &[std::ops::Range<u64>]) -> Vec<u8> {
    let mut efi = vec![0x11; 3 * MB as usize];
    efi[82..87].copy_from_slice(b"FAT32");
    disco(
        setor,
        &[
            parte(gpt::TIPO_EFI, "EFI system partition", efi),
            parte(gpt::TIPO_RESERVADA, "MSR", vec![0x22; MB as usize]),
            parte(
                gpt::TIPO_DADOS,
                "Windows",
                ntfs_minimo(64 * MB, usados, 0x33),
            ),
        ],
        5 * MB,
    )
}

pub const INICIO_WINDOWS: u64 = 5 * MB;

/// Pasta própria do teste, apagada no fim.
pub struct Pasta(PathBuf);

impl Pasta {
    pub fn nova() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("arca-teste-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    pub fn arquivos(&self) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        v.sort();
        v
    }
}

impl std::ops::Deref for Pasta {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// O disco que está dentro de uma imagem comprimida.
pub fn abrir_imagem(imagem: &Path) -> Leitor<Comprimida<Box<dyn Fonte>>> {
    let arquivo = Local { livre: 0 }.abrir_sem_cache(imagem).unwrap();
    Leitor::abrir(Comprimida::abrir(arquivo).unwrap()).unwrap()
}

/// Reclama do que o Windows recusa numa leitura sem cache. Só o fim do arquivo
/// pode ter tamanho quebrado.
struct Exigente(ArquivoFonte);

impl Fonte for Exigente {
    fn tamanho(&self) -> u64 {
        self.0.tamanho()
    }
    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        let n = buf.len() as u64;
        assert_eq!(pos % ALINHAMENTO, 0);
        assert!(n.is_multiple_of(ALINHAMENTO) || pos + n == self.tamanho());
        assert_eq!(buf.as_ptr() as u64 % ALINHAMENTO, 0);
        self.0.ler_em(pos, buf)
    }
}

/// O mesmo para a gravação sem cache.
struct DestinoExigente(File);

impl Destino for DestinoExigente {
    fn acrescentar(&mut self, dados: &[u8]) -> io::Result<()> {
        assert!((dados.len() as u64).is_multiple_of(ALINHAMENTO));
        assert_eq!(dados.as_ptr() as u64 % ALINHAMENTO, 0);
        self.0.acrescentar(dados)
    }
    fn fechar(&mut self, tamanho: u64) -> io::Result<()> {
        self.0.fechar(tamanho)
    }
}

pub struct Local {
    pub livre: u64,
}

impl Ambiente for Local {
    fn abrir_sem_cache(&self, caminho: &Path) -> io::Result<Box<dyn Fonte>> {
        let arquivo = ArquivoFonte::novo(File::open(caminho)?)?;
        Ok(Box::new(Exigente(arquivo)))
    }

    fn criar_sem_cache(&self, caminho: &Path) -> io::Result<Box<dyn Destino>> {
        Ok(Box::new(DestinoExigente(File::create_new(caminho)?)))
    }

    fn renomear_sem_substituir(&self, de: &Path, para: &Path) -> io::Result<()> {
        if para.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        std::fs::rename(de, para)
    }

    fn espaco_livre(&self, _: &Path) -> io::Result<u64> {
        Ok(self.livre)
    }
}
