//! Discos físicos: listar (B-1) e ler.

use crate::prioridade;
use crate::sistema::*;
use arca_motor::fonte::Fonte;
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use windows_sys::Win32::Storage::FileSystem::{BusTypeRAID, BusTypeSpaces};
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::SystemInformation::{FirmwareTypeUefi, GetFirmwareType};

/// O Windows numera os discos a partir de zero, com buracos.
const MAIOR_NUMERO: u32 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ligacao {
    Comum,
    /// Pode ser RAID de verdade ou só o modo RAID da placa-mãe com um disco só.
    Raid,
    /// Disco virtual do Storage Spaces: não suportado.
    StorageSpaces,
}

#[derive(Debug, Clone)]
pub struct Disco {
    pub numero: u32,
    pub modelo: String,
    pub tamanho: u64,
    pub setor_logico: u32,
    pub setor_fisico: u32,
    pub ligacao: Ligacao,
}

fn caminho(numero: u32) -> String {
    format!(r"\\.\PhysicalDrive{numero}")
}

/// Todos os discos com mídia. Leitor de cartão vazio fica de fora.
pub fn listar() -> Vec<Disco> {
    (0..MAIOR_NUMERO)
        .filter_map(|n| consultar(n).ok())
        .filter(|d| d.tamanho > 0)
        .collect()
}

fn consultar(numero: u32) -> io::Result<Disco> {
    let f = abrir_para_consultar(&caminho(numero))?;
    // SAFETY: DISK_GEOMETRY_EX só tem inteiros.
    let g: DISK_GEOMETRY_EX = unsafe { ioctl_de(&f, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[])? };
    let setor_logico = g.Geometry.BytesPerSector;
    // Alguns adaptadores USB não respondem; nesse caso vale o setor lógico.
    let setor_fisico = setor_fisico(&f).unwrap_or(setor_logico);
    let (modelo, ligacao) = descricao(&f).unwrap_or_default();
    Ok(Disco {
        numero,
        modelo,
        tamanho: g.DiskSize as u64,
        setor_logico,
        setor_fisico,
        ligacao: if ligacao == BusTypeRAID {
            Ligacao::Raid
        } else if ligacao == BusTypeSpaces {
            Ligacao::StorageSpaces
        } else {
            Ligacao::Comum
        },
    })
}

fn pergunta(propriedade: STORAGE_PROPERTY_ID) -> [u8; 12] {
    let mut p = [0; 12];
    p[..4].copy_from_slice(&propriedade.to_le_bytes());
    p[4..8].copy_from_slice(&PropertyStandardQuery.to_le_bytes());
    p
}

fn setor_fisico(f: &File) -> Option<u32> {
    let p = pergunta(StorageAccessAlignmentProperty);
    // SAFETY: a estrutura só tem inteiros.
    let a: STORAGE_ACCESS_ALIGNMENT_DESCRIPTOR =
        unsafe { ioctl_de(f, IOCTL_STORAGE_QUERY_PROPERTY, &p).ok()? };
    // O VHDX só aceita estes dois. Setor físico é só uma dica de desempenho.
    Some(if a.BytesPerPhysicalSector > 512 {
        4096
    } else {
        512
    })
}

fn descricao(f: &File) -> Option<(String, i32)> {
    let mut saida = vec![MaybeUninit::new(0u64); 512];
    let n = ioctl(
        f,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &pergunta(StorageDeviceProperty),
        &mut saida,
    )
    .ok()?;
    if n < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return None;
    }
    // SAFETY: o buffer foi todo inicializado com zeros e tem pelo menos n bytes.
    let b = unsafe { std::slice::from_raw_parts(saida.as_ptr().cast::<u8>(), n) };
    // SAFETY: há bytes para a estrutura, o buffer é alinhado a 8 e ela só tem inteiros.
    let d = unsafe { b.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>().read() };
    let texto = |pos: u32| {
        let t = b.get(pos as usize..).filter(|_| pos != 0).unwrap_or(&[]);
        let fim = t.iter().position(|c| *c == 0).unwrap_or(t.len());
        String::from_utf8_lossy(&t[..fim]).trim().to_owned()
    };
    let modelo = format!("{} {}", texto(d.VendorIdOffset), texto(d.ProductIdOffset));
    Some((modelo.trim().to_owned(), d.BusType))
}

/// O computador iniciou por UEFI? BIOS legada não é suportada (R-3).
pub fn iniciou_por_uefi() -> bool {
    let mut t = 0;
    // SAFETY: o ponteiro é de uma variável viva.
    unsafe { GetFirmwareType(&mut t) != 0 && t == FirmwareTypeUefi }
}

/// Um disco inteiro, aberto só para leitura.
pub struct DiscoFisico {
    arquivo: File,
    tamanho: u64,
}

impl DiscoFisico {
    pub fn abrir(disco: &Disco) -> Result<Self, Falha> {
        let arquivo =
            abrir_para_ler(&caminho(disco.numero)).map_err(|e| Falha::de("abrir o disco", e))?;
        let _ = prioridade::do_disco(&arquivo);
        Ok(Self {
            arquivo,
            tamanho: disco.tamanho,
        })
    }
}

impl Fonte for DiscoFisico {
    fn tamanho(&self) -> u64 {
        self.tamanho
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        ler_tudo_em(&self.arquivo, pos, buf)
    }
}
