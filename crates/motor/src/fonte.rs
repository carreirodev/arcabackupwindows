//! Leitura por posição, sem nenhuma operação de escrita.

use std::alloc::{Layout, alloc_zeroed, dealloc, handle_alloc_error};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;

/// Alinhamento aceito por qualquer disco suportado (setor de 512 ou 4096).
pub const ALINHAMENTO: u64 = 4096;

/// Algo que se lê por posição: disco, foto, partição ou imagem.
///
/// Quem implementa pode exigir posição, tamanho e memória alinhados ao setor;
/// quem precisa de um pedaço qualquer usa [`ler_trecho`].
pub trait Fonte: Send {
    fn tamanho(&self) -> u64;
    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl Fonte for Box<dyn Fonte> {
    fn tamanho(&self) -> u64 {
        (**self).tamanho()
    }
    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        (**self).ler_em(pos, buf)
    }
}

/// Memória alinhada a 4096 bytes, exigida pela leitura sem cache do Windows.
pub struct Buffer {
    ptr: NonNull<u8>,
    tam: usize,
}

// SAFETY: o buffer é dono exclusivo da memória.
unsafe impl Send for Buffer {}

impl Buffer {
    pub fn novo(tam: usize) -> Self {
        let layout = Self::layout(tam);
        // SAFETY: o layout nunca tem tamanho zero.
        let ptr = unsafe { alloc_zeroed(layout) };
        let Some(ptr) = NonNull::new(ptr) else {
            handle_alloc_error(layout)
        };
        Self { ptr, tam }
    }

    fn layout(tam: usize) -> Layout {
        Layout::from_size_align(tam.max(1), ALINHAMENTO as usize).expect("tamanho de buffer")
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: mesmo ponteiro e mesmo layout da alocação.
        unsafe { dealloc(self.ptr.as_ptr(), Self::layout(self.tam)) }
    }
}

impl Deref for Buffer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: memória inicializada com zeros, de tamanho `tam`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.tam) }
    }
}

impl DerefMut for Buffer {
    fn deref_mut(&mut self) -> &mut [u8] {
        // SAFETY: idem, com acesso exclusivo garantido por `&mut self`.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.tam) }
    }
}

/// Lê um pedaço qualquer, arredondando para fora até o alinhamento.
pub fn ler_trecho(fonte: &mut dyn Fonte, pos: u64, tam: usize) -> io::Result<Vec<u8>> {
    let fim = pos
        .checked_add(tam as u64)
        .filter(|f| *f <= fonte.tamanho())
        .ok_or(io::ErrorKind::UnexpectedEof)?;
    let ini = pos - pos % ALINHAMENTO;
    let ate = fim.next_multiple_of(ALINHAMENTO).min(fonte.tamanho());
    let mut buf = Buffer::novo((ate - ini) as usize);
    fonte.ler_em(ini, &mut buf)?;
    let desloc = (pos - ini) as usize;
    Ok(buf[desloc..desloc + tam].to_vec())
}

/// Um intervalo de outra fonte, como uma partição dentro do disco.
pub struct Janela<'a> {
    fonte: &'a mut dyn Fonte,
    inicio: u64,
    tamanho: u64,
}

impl<'a> Janela<'a> {
    /// A janela nunca passa do fim da fonte.
    pub fn nova(fonte: &'a mut dyn Fonte, inicio: u64, tamanho: u64) -> Self {
        let tamanho = tamanho.min(fonte.tamanho().saturating_sub(inicio));
        Self {
            fonte,
            inicio,
            tamanho,
        }
    }
}

impl Fonte for Janela<'_> {
    fn tamanho(&self) -> u64 {
        self.tamanho
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        match pos.checked_add(buf.len() as u64) {
            Some(fim) if fim <= self.tamanho => self.fonte.ler_em(self.inicio + pos, buf),
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

/// Um arquivo comum aberto só para leitura.
pub struct ArquivoFonte {
    arquivo: File,
    tamanho: u64,
}

impl ArquivoFonte {
    pub fn novo(arquivo: File) -> io::Result<Self> {
        let tamanho = arquivo.metadata()?.len();
        Ok(Self { arquivo, tamanho })
    }
}

impl Fonte for ArquivoFonte {
    fn tamanho(&self) -> u64 {
        self.tamanho
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        self.arquivo.seek(SeekFrom::Start(pos))?;
        self.arquivo.read_exact(buf)
    }
}

impl Fonte for Vec<u8> {
    fn tamanho(&self) -> u64 {
        self.len() as u64
    }

    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        let pos = usize::try_from(pos).map_err(|_| io::ErrorKind::UnexpectedEof)?;
        let trecho = pos
            .checked_add(buf.len())
            .and_then(|fim| self.get(pos..fim))
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(trecho);
        Ok(())
    }
}

pub(crate) fn u16_em(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
}

pub(crate) fn u32_em(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}

pub(crate) fn u64_em(b: &[u8], p: usize) -> u64 {
    u64::from_le_bytes(b[p..p + 8].try_into().unwrap())
}

#[cfg(test)]
mod testes {
    use super::*;

    /// Reclama se alguém ler desalinhado, como um disco faz no Windows.
    struct Exigente(Vec<u8>);

    impl Fonte for Exigente {
        fn tamanho(&self) -> u64 {
            self.0.len() as u64
        }
        fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
            assert_eq!(pos % 512, 0);
            assert_eq!(buf.len() % 512, 0);
            assert_eq!(buf.as_ptr() as u64 % ALINHAMENTO, 0);
            self.0.ler_em(pos, buf)
        }
    }

    #[test]
    fn trecho_desalinhado_vira_leitura_alinhada() {
        let dados: Vec<u8> = (0..9 * 512u32).map(|i| i as u8).collect();
        let mut f = Exigente(dados.clone());
        assert_eq!(ler_trecho(&mut f, 700, 33).unwrap(), &dados[700..733]);
        // O fim do disco não é múltiplo de 4096.
        assert_eq!(ler_trecho(&mut f, 4600, 8).unwrap(), &dados[4600..4608]);
        assert!(ler_trecho(&mut f, 4600, 9).is_err());
    }

    #[test]
    fn janela_nao_deixa_passar_do_fim() {
        let mut v = vec![7u8; 8192];
        let mut j = Janela::nova(&mut v, 4096, 100_000);
        assert_eq!(j.tamanho(), 4096);
        assert!(j.ler_em(4096, &mut [0; 1]).is_err());
    }
}
