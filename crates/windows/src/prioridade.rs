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
/// pedido, e o disco pode não atender: quem chama segue adiante se falhar.
///
/// O nível `VeryLow`, medido, não deixou os outros programas mais livres que o
/// `Low`, e numa de duas medidas a gravação caiu de 124 para 28 MB/s.
pub(crate) fn do_disco(arquivo: &File) -> io::Result<()> {
    /// A documentação exige alinhamento de 8 bytes.
    #[repr(C, align(8))]
    struct Alinhada(FILE_IO_PRIORITY_HINT_INFO);
    let pedido = Alinhada(FILE_IO_PRIORITY_HINT_INFO {
        PriorityHint: IoPriorityHintLow,
    });
    // SAFETY: a estrutura vive durante a chamada, e o tamanho é o dela.
    verificar(unsafe {
        SetFileInformationByHandle(
            arquivo.as_raw_handle(),
            FileIoPriorityHintInfo,
            (&raw const pedido).cast(),
            size_of::<Alinhada>() as u32,
        )
    })
}

#[cfg(test)]
mod testes {
    #[test]
    fn o_windows_aceita_o_pedido() {
        let caminho = std::env::temp_dir().join(format!("arca-vez-{}", std::process::id()));
        let arquivo = std::fs::File::create(&caminho).unwrap();
        let pedido = super::do_disco(&arquivo);
        drop(arquivo);
        std::fs::remove_file(&caminho).unwrap();
        pedido.unwrap();
    }
}
