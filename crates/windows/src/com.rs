//! O preparo do COM, que o VSS e o WMI usam.

use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::RPC_E_TOO_LATE;
use windows_sys::Win32::System::Com::*;
use windows_sys::core::HRESULT;

/// Prepara o COM para este processo, como a documentação do VSS pede. Vale para
/// o processo inteiro, então tem que vir antes de qualquer outro uso do COM.
///
/// Na falha, diz qual chamada falhou e o código dela.
pub(crate) fn iniciar() -> Result<(), (&'static str, HRESULT)> {
    // SAFETY: parâmetros nulos são os documentados.
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
        if hr < 0 {
            return Err(("CoInitializeEx", hr));
        }
        let hr = CoInitializeSecurity(
            null_mut(),
            -1,
            null(),
            null(),
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IDENTIFY,
            null(),
            EOAC_NONE as u32,
            null(),
        );
        // Só pode ser feito uma vez por processo; na segunda já está pronto.
        if hr < 0 && hr != RPC_E_TOO_LATE {
            return Err(("CoInitializeSecurity", hr));
        }
    }
    Ok(())
}
