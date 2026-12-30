//! O que o motor pede ao sistema: reler do disco de verdade, renomear sem
//! substituir e saber o espaço livre.

use crate::prioridade;
use crate::sistema::*;
use crate::volume::espaco_livre;
use arca_motor::fonte::{ALINHAMENTO, Buffer, Fonte};
use arca_motor::gravacao::Destino;
use arca_motor::imagem::Ambiente;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN, FILE_SHARE_READ, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};

pub struct Windows;

impl Ambiente for Windows {
    fn abrir_sem_cache(&self, caminho: &Path) -> io::Result<Box<dyn Fonte>> {
        let arquivo = OpenOptions::new()
            .read(true)
            // Ninguém altera a imagem enquanto ela é conferida.
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
            .open(caminho)?;
        let _ = prioridade::do_disco(&arquivo);
        let tamanho = arquivo.metadata()?.len();
        Ok(Box::new(SemCache { arquivo, tamanho }))
    }

    fn criar_sem_cache(&self, caminho: &Path) -> io::Result<Box<dyn Destino>> {
        let arquivo = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(caminho)?;
        let _ = prioridade::do_disco(&arquivo);
        Ok(Box::new(arquivo))
    }

    fn renomear_sem_substituir(&self, de: &Path, para: &Path) -> io::Result<()> {
        let l = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
        // Sem MOVEFILE_REPLACE_EXISTING, falha se o novo nome já existir.
        // SAFETY: os dois textos terminam em zero.
        let ok = unsafe { MoveFileExW(l(de).as_ptr(), l(para).as_ptr(), MOVEFILE_WRITE_THROUGH) };
        verificar(ok)
    }

    fn espaco_livre(&self, pasta: &Path) -> io::Result<u64> {
        espaco_livre(pasta)
    }
}

/// Arquivo lido direto do disco. Conferir pelo cache aprovaria o que está na
/// memória, e não o que foi gravado.
struct SemCache {
    arquivo: File,
    tamanho: u64,
}

impl Fonte for SemCache {
    fn tamanho(&self) -> u64 {
        self.tamanho
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        // Sem cache, o Windows só lê setores inteiros, e uma imagem comprimida
        // termina em qualquer byte. Pede-se o último setor inteiro, e o Windows
        // devolve o que existe dele.
        let sobra = buf.len() % ALINHAMENTO as usize;
        let (setores, fim) = buf.split_at_mut(buf.len() - sobra);
        ler_tudo_em(&self.arquivo, pos, setores)?;
        if !fim.is_empty() {
            let mut ultimo = Buffer::novo(ALINHAMENTO as usize);
            let n = self
                .arquivo
                .seek_read(&mut ultimo, pos + setores.len() as u64)?;
            if n < sobra {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            fim.copy_from_slice(&ultimo[..sobra]);
        }
        Ok(())
    }
}
