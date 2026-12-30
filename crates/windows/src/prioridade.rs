//! Ceder a vez aos outros programas, para o computador continuar utilizável
//! durante uma cópia de centenas de GB.

use crate::sistema::verificar;
use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Threading::*;

/// O processador fica primeiro com os outros programas. Vale para o processo
/// inteiro, até ele acabar.
///
/// Não usa `PROCESS_MODE_BACKGROUND_BEGIN`, que faria também o papel de
/// [`do_disco`]: ele aperta a memória do processo.
pub fn do_processador() -> io::Result<()> {
    // SAFETY: o identificador do próprio processo é sempre válido.
    verificar(unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) })
}

/// O que for lido ou gravado por este arquivo espera os outros programas. É um
/// pedido, e o disco pode não atender: por isso a falha não interrompe nada.
pub(crate) fn do_disco(arquivo: &File) {
    /// A documentação exige alinhamento de 8 bytes.
    #[repr(C, align(8))]
    struct Alinhada(FILE_IO_PRIORITY_HINT_INFO);
    let nivel = match std::env::var("ARCA_TESTE_DISCO").as_deref() {
        Ok("normal") => IoPriorityHintNormal,
        Ok("minima") => IoPriorityHintVeryLow,
        _ => IoPriorityHintLow,
    };
    let pedido = Alinhada(FILE_IO_PRIORITY_HINT_INFO {
        PriorityHint: nivel,
    });
    // SAFETY: a estrutura vive durante a chamada, e o tamanho é o dela.
    let ok = unsafe {
        SetFileInformationByHandle(
            arquivo.as_raw_handle(),
            FileIoPriorityHintInfo,
            (&raw const pedido).cast(),
            size_of::<Alinhada>() as u32,
        )
    };
    if std::env::var_os("ARCA_TESTE_DISCO").is_some() {
        eprintln!("prioridade {nivel}: {:?}", verificar(ok));
    }
}
