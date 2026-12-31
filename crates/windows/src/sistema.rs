use std::fs::{File, OpenOptions};
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// Uma chamada ao Windows que não deu certo.
#[derive(Debug, thiserror::Error)]
pub enum Falha {
    #[error("sem permissão de administrador ({operacao})")]
    SemPermissao { operacao: &'static str },
    #[error("{operacao}: {causa}")]
    Sistema {
        operacao: &'static str,
        causa: io::Error,
    },
    /// Falha do serviço de fotos, com o código que ele devolveu.
    #[error("VSS, {passo}: 0x{codigo:08X}")]
    Vss { passo: &'static str, codigo: u32 },
    /// O Windows não disse o estado do BitLocker.
    #[error("BitLocker: {0}")]
    Protecao(String),
}

impl Falha {
    pub(crate) fn de(operacao: &'static str, causa: io::Error) -> Self {
        if causa.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
            Self::SemPermissao { operacao }
        } else {
            Self::Sistema { operacao, causa }
        }
    }
}

pub(crate) type R<T> = Result<T, Falha>;

/// Abre um dispositivo só para leitura, deixando os outros programas em paz.
pub(crate) fn abrir_para_ler(caminho: &str) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(caminho)
}

/// Abre um dispositivo só para perguntar coisas a ele. Não exige administrador
/// e não permite nem ler o conteúdo.
pub(crate) fn abrir_para_consultar(caminho: &str) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(caminho)
}

/// `seek_read` pode devolver menos do que foi pedido.
pub(crate) fn ler_tudo_em(arquivo: &File, mut pos: u64, mut buf: &mut [u8]) -> io::Result<()> {
    while !buf.is_empty() {
        match arquivo.seek_read(buf, pos)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = &mut buf[n..];
                pos += n as u64;
            }
        }
    }
    Ok(())
}

/// Pergunta de tamanho variável: devolve só os bytes preenchidos.
pub(crate) fn ioctl(
    arquivo: &File,
    codigo: u32,
    entrada: &[u8],
    saida: &mut [MaybeUninit<u64>],
) -> io::Result<usize> {
    let mut n = 0;
    let ptr_entrada = if entrada.is_empty() {
        null()
    } else {
        entrada.as_ptr().cast()
    };
    // SAFETY: os ponteiros e tamanhos descrevem fatias vivas durante a chamada.
    let ok = unsafe {
        DeviceIoControl(
            arquivo.as_raw_handle(),
            codigo,
            ptr_entrada,
            entrada.len() as u32,
            saida.as_mut_ptr().cast(),
            size_of_val(saida) as u32,
            &mut n,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n as usize)
}

/// Pergunta cuja resposta é uma estrutura de tamanho fixo.
///
/// # Safety
/// `T` precisa ser uma estrutura do Windows em que qualquer padrão de bits vale.
pub(crate) unsafe fn ioctl_de<T: Copy>(
    arquivo: &File,
    codigo: u32,
    entrada: &[u8],
) -> io::Result<T> {
    let mut saida = vec![MaybeUninit::new(0u64); size_of::<T>().div_ceil(8) + 32];
    let n = ioctl(arquivo, codigo, entrada, &mut saida)?;
    if n < size_of::<T>() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // SAFETY: o buffer é maior que T, alinhado a 8 e todo inicializado.
    Ok(unsafe { saida.as_ptr().cast::<T>().read() })
}

pub(crate) fn larga(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Até o primeiro zero.
pub(crate) fn estreita(s: &[u16]) -> String {
    let fim = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..fim])
}

/// Transforma o retorno BOOL do Windows em resultado.
pub(crate) fn verificar(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
