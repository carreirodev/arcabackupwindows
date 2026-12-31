//! Volumes: letras, sistema de arquivos e em que disco cada um está.

use crate::sistema::*;
use std::io;
use std::mem::MaybeUninit;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Ioctl::{DISK_EXTENT, VOLUME_DISK_EXTENTS};
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;

/// Um pedaço de disco ocupado por um volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pedaco {
    pub disco: u32,
    pub inicio: u64,
    pub tamanho: u64,
}

#[derive(Debug, Clone)]
pub struct Volume {
    /// `\\?\Volume{...}\`, com a barra no fim.
    pub nome: String,
    /// Letras e pastas onde aparece, como `C:\`. Vazio se não aparece.
    pub caminhos: Vec<String>,
    /// `NTFS`, `FAT32`... Vazio se o Windows não reconhece.
    pub sistema: String,
    pub rotulo: String,
    pub pedacos: Vec<Pedaco>,
    pub total: u64,
    pub livre: u64,
}

impl Volume {
    pub fn esta_no_disco(&self, disco: u32) -> bool {
        self.pedacos.iter().any(|p| p.disco == disco)
    }

    /// Precisa de foto: é NTFS e alguém pode estar usando (B-2).
    pub fn precisa_de_foto(&self) -> bool {
        self.sistema == "NTFS" && !self.caminhos.is_empty()
    }
}

/// Todos os volumes montáveis que estão em discos.
pub fn listar() -> R<Vec<Volume>> {
    let erro = |e| Falha::de("listar os volumes", e);
    let mut nome = [0u16; 64];
    // SAFETY: o buffer está vivo e o tamanho passado é o dele.
    let busca = unsafe { FindFirstVolumeW(nome.as_mut_ptr(), nome.len() as u32) };
    if busca == INVALID_HANDLE_VALUE {
        return Err(erro(io::Error::last_os_error()));
    }
    let mut volumes = Vec::new();
    loop {
        // Unidade de CD e leitor vazio não têm pedaço de disco.
        if let Ok(v) = consultar(&estreita(&nome)) {
            volumes.push(v);
        }
        // SAFETY: `busca` é válida até FindVolumeClose.
        if unsafe { FindNextVolumeW(busca, nome.as_mut_ptr(), nome.len() as u32) } == 0 {
            break;
        }
    }
    // SAFETY: fecha a busca aberta acima, uma vez só.
    unsafe { FindVolumeClose(busca) };
    Ok(volumes)
}

fn consultar(nome: &str) -> io::Result<Volume> {
    let pedacos = pedacos(nome)?;
    let l = larga(nome);
    let (mut rotulo, mut sistema) = ([0u16; 261], [0u16; 261]);
    // SAFETY: buffers vivos, com os tamanhos corretos. Falha em volume que o
    // Windows não reconhece, e aí os textos ficam vazios.
    unsafe {
        GetVolumeInformationW(
            l.as_ptr(),
            rotulo.as_mut_ptr(),
            rotulo.len() as u32,
            null_mut(),
            null_mut(),
            null_mut(),
            sistema.as_mut_ptr(),
            sistema.len() as u32,
        )
    };
    let (total, livre) = espaco(nome).unwrap_or_default();
    Ok(Volume {
        nome: nome.to_owned(),
        caminhos: caminhos(nome)?,
        sistema: estreita(&sistema),
        rotulo: estreita(&rotulo),
        pedacos,
        total,
        livre,
    })
}

fn pedacos(nome: &str) -> io::Result<Vec<Pedaco>> {
    // Sem a barra do fim, o nome é o do volume, e não o da pasta raiz dele.
    let f = abrir_para_consultar(nome.trim_end_matches('\\'))?;
    let mut saida = vec![MaybeUninit::new(0u64); 512];
    let n = ioctl(&f, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut saida)?;
    if n < size_of::<VOLUME_DISK_EXTENTS>() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // SAFETY: o buffer é alinhado a 8, inicializado, e o Windows escreveu a
    // quantidade de pedaços seguida dos pedaços; o limite vem do tamanho dele.
    let lista = unsafe {
        let v = saida.as_ptr().cast::<VOLUME_DISK_EXTENTS>();
        let max =
            (n - std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents)) / size_of::<DISK_EXTENT>();
        std::slice::from_raw_parts(
            (&raw const (*v).Extents).cast::<DISK_EXTENT>(),
            ((*v).NumberOfDiskExtents as usize).min(max),
        )
    };
    Ok(lista
        .iter()
        .map(|e| Pedaco {
            disco: e.DiskNumber,
            inicio: e.StartingOffset as u64,
            tamanho: e.ExtentLength as u64,
        })
        .collect())
}

fn caminhos(nome: &str) -> io::Result<Vec<String>> {
    let l = larga(nome);
    let mut buf = vec![0u16; 1024];
    loop {
        let mut n = 0;
        // SAFETY: buffer vivo, com o tamanho dele.
        let ok = unsafe {
            GetVolumePathNamesForVolumeNameW(l.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, &mut n)
        };
        match verificar(ok) {
            Ok(()) => break,
            Err(e) if e.raw_os_error() == Some(ERROR_MORE_DATA as i32) => {
                buf.resize(n as usize, 0);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(buf
        .split(|c| *c == 0)
        .take_while(|p| !p.is_empty())
        .map(String::from_utf16_lossy)
        .collect())
}

/// `(total, livre)` em bytes. Aceita volume ou pasta.
fn espaco(caminho: &str) -> io::Result<(u64, u64)> {
    let l = larga(caminho);
    let (mut disponivel, mut total) = (0, 0);
    // SAFETY: ponteiros de variáveis vivas.
    let ok = unsafe { GetDiskFreeSpaceExW(l.as_ptr(), &mut disponivel, &mut total, null_mut()) };
    verificar(ok)?;
    Ok((total, disponivel))
}

pub(crate) fn espaco_livre(pasta: &Path) -> io::Result<u64> {
    let texto = pasta.to_str().ok_or(io::ErrorKind::InvalidFilename)?;
    Ok(espaco(texto)?.1)
}

/// Número do disco onde está o Windows em uso.
pub fn disco_do_windows() -> R<u32> {
    let erro = |e| Falha::de("achar o disco do Windows", e);
    let mut buf = [0u16; 261];
    // SAFETY: buffer vivo, com o tamanho dele.
    if unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return Err(erro(io::Error::last_os_error()));
    }
    let v = do_caminho(&estreita(&buf)).map_err(erro)?;
    match v.pedacos.first() {
        Some(p) => Ok(p.disco),
        None => Err(erro(io::ErrorKind::NotFound.into())),
    }
}

fn raiz(caminho: &str) -> io::Result<Vec<u16>> {
    let mut buf = vec![0u16; 32768];
    // SAFETY: buffer vivo, com o tamanho dele.
    let ok =
        unsafe { GetVolumePathNameW(larga(caminho).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    verificar(ok)?;
    Ok(buf)
}

/// O volume que contém uma pasta ou arquivo.
fn do_caminho(caminho: &str) -> io::Result<Volume> {
    let raiz = raiz(caminho)?;
    let mut nome = [0u16; 64];
    // SAFETY: `raiz` termina em zero e `nome` está vivo com o tamanho dele.
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(raiz.as_ptr(), nome.as_mut_ptr(), nome.len() as u32)
    };
    verificar(ok)?;
    consultar(&estreita(&nome))
}

pub(crate) fn da_pasta(pasta: &Path) -> io::Result<Volume> {
    do_caminho(pasta.to_str().ok_or(io::ErrorKind::InvalidFilename)?)
}

/// Por que uma pasta não serve de destino (R-1 e R-2).
#[derive(Debug)]
pub enum RecusaDestino {
    NaoEPasta,
    Rede,
    /// FAT32 não aceita arquivo de 4 GB ou mais.
    Fat32,
    MesmoDisco,
    /// Não deu para saber em que disco a pasta está. Na dúvida, não grava.
    DiscoDesconhecido(io::Error),
}

/// Confere se a pasta serve de destino. `origem` é o disco que está sendo
/// copiado, quando há um.
pub fn conferir_destino(pasta: &Path, origem: Option<u32>) -> Result<Volume, RecusaDestino> {
    if !pasta.is_dir() {
        return Err(RecusaDestino::NaoEPasta);
    }
    let desconhecido = RecusaDestino::DiscoDesconhecido;
    // Caminho real: uma pasta no disco externo pode ser um atalho para o C:.
    let real = std::fs::canonicalize(pasta).map_err(desconhecido)?;
    let texto = real
        .to_str()
        .ok_or_else(|| desconhecido(io::ErrorKind::InvalidFilename.into()))?;
    if texto.starts_with(r"\\?\UNC\") {
        return Err(RecusaDestino::Rede);
    }
    let raiz = raiz(texto).map_err(desconhecido)?;
    // SAFETY: `raiz` termina em zero.
    if unsafe { GetDriveTypeW(raiz.as_ptr()) } == DRIVE_REMOTE {
        return Err(RecusaDestino::Rede);
    }
    let v = do_caminho(texto).map_err(desconhecido)?;
    if v.pedacos.is_empty() {
        return Err(desconhecido(io::ErrorKind::NotFound.into()));
    }
    if origem.is_some_and(|d| v.esta_no_disco(d)) {
        return Err(RecusaDestino::MesmoDisco);
    }
    if v.sistema.starts_with("FAT") {
        return Err(RecusaDestino::Fat32);
    }
    Ok(v)
}
