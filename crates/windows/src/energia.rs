//! Impede o computador de dormir durante a cópia (B-9).

use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// Enquanto existir, o computador não dorme sozinho. A tela pode apagar.
pub struct Acordado(());

impl Acordado {
    pub fn manter() -> Option<Self> {
        // SAFETY: chamada sem ponteiros.
        let antes = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        (antes != 0).then_some(Self(()))
    }
}

impl Drop for Acordado {
    fn drop(&mut self) {
        // SAFETY: idem.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}
