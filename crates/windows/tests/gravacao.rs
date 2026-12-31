//! A gravação sem cache, no sistema de arquivos do Windows, que recusa o que
//! não estiver alinhado.
#![cfg(windows)]

use arca_motor::gravacao::Sequencia;
use arca_motor::imagem::Ambiente;
use arca_windows::ambiente::Windows;
use std::io::{ErrorKind, Write};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass,
};

#[test]
fn qualquer_tamanho_chega_inteiro_ao_disco() {
    let pasta = std::env::temp_dir().join(format!("arca-gravacao-{}", std::process::id()));
    std::fs::create_dir_all(&pasta).unwrap();
    let dados: Vec<u8> = (0..5_000_777u32).map(|i| ((i * 31) >> 7) as u8).collect();
    for tam in [0, 1, 4095, 4096, 4097, 2 << 20, (2 << 20) + 1, dados.len()] {
        let arquivo = pasta.join(tam.to_string());
        let mut s = Sequencia::nova(Windows.criar_sem_cache(&arquivo).unwrap());
        for parte in dados[..tam].chunks(700_001) {
            s.write_all(parte).unwrap();
        }
        s.terminar().unwrap();
        assert!(std::fs::read(&arquivo).unwrap() == dados[..tam], "{tam}");
        let de_novo = Windows.criar_sem_cache(&arquivo).err().unwrap();
        assert_eq!(de_novo.kind(), ErrorKind::AlreadyExists);
    }
    std::fs::remove_dir_all(&pasta).unwrap();
}

#[test]
fn o_processador_fica_primeiro_com_os_outros() {
    arca_windows::prioridade::do_processador().unwrap();
    // SAFETY: o identificador do próprio processo é sempre válido.
    let classe = unsafe { GetPriorityClass(GetCurrentProcess()) };
    assert_eq!(classe, BELOW_NORMAL_PRIORITY_CLASS);
}
