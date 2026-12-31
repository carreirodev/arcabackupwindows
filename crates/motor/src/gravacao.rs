//! Gravação em sequência que não passa pelo cache do sistema.
//!
//! Pelo cache, uma imagem de centenas de GB expulsa da memória o que os outros
//! programas estão usando e enche a fila do disco, e o computador trava. Sem
//! cache, só há um pedaço por vez a caminho do disco.

use crate::fonte::{ALINHAMENTO, Buffer};
use std::fs::File;
use std::io::{self, Write};

/// Quanto vai para o disco de cada vez.
const PEDACO: usize = 2 << 20;

/// Um arquivo novo, que só cresce.
pub trait Destino: Send {
    /// Grava no fim. Quem implementa pode exigir memória e tamanho alinhados
    /// ([`ALINHAMENTO`]).
    fn acrescentar(&mut self, dados: &[u8]) -> io::Result<()>;
    /// Corta no tamanho certo e só volta quando tudo está no disco.
    fn fechar(&mut self, tamanho: u64) -> io::Result<()>;
}

impl Destino for File {
    fn acrescentar(&mut self, dados: &[u8]) -> io::Result<()> {
        self.write_all(dados)
    }

    fn fechar(&mut self, tamanho: u64) -> io::Result<()> {
        self.set_len(tamanho)?;
        self.sync_all()
    }
}

/// Junta o que chega em pedaços alinhados.
pub struct Sequencia {
    destino: Box<dyn Destino>,
    pedaco: Buffer,
    cheio: usize,
    tamanho: u64,
}

impl Sequencia {
    pub fn nova(destino: Box<dyn Destino>) -> Self {
        Self {
            destino,
            pedaco: Buffer::novo(PEDACO),
            cheio: 0,
            tamanho: 0,
        }
    }

    /// Sem isto, o fim do arquivo não é gravado.
    pub fn terminar(mut self) -> io::Result<()> {
        let alinhado = self.cheio.next_multiple_of(ALINHAMENTO as usize);
        self.pedaco[self.cheio..alinhado].fill(0);
        if alinhado > 0 {
            self.destino.acrescentar(&self.pedaco[..alinhado])?;
        }
        self.destino.fechar(self.tamanho)
    }
}

impl Write for Sequencia {
    fn write(&mut self, dados: &[u8]) -> io::Result<usize> {
        let n = dados.len().min(PEDACO - self.cheio);
        self.pedaco[self.cheio..self.cheio + n].copy_from_slice(&dados[..n]);
        self.cheio += n;
        self.tamanho += n as u64;
        if self.cheio == PEDACO {
            self.destino.acrescentar(&self.pedaco)?;
            self.cheio = 0;
        }
        Ok(n)
    }

    /// O resto só sai em [`Sequencia::terminar`].
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
