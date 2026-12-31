//! Motor do Arca.
//!
//! Tudo aqui roda e é testado sem Windows. O motor devolve dados; quem escreve
//! frases para o usuário é a interface.
//!
//! Regra 1 da seção 6 do PRD: o backup nunca abre um disco para escrita. Por
//! isso [`fonte::Fonte`] só tem leitura, e nada neste crate sabe gravar em
//! outra coisa que não seja um arquivo novo.

pub mod comprimida;
pub mod conferencia;
pub mod copia;
pub mod crc;
pub mod descompactar;
pub mod erro;
mod esteira;
pub mod ficha;
pub mod fonte;
pub mod gpt;
pub mod gravacao;
pub mod imagem;
pub mod ntfs;
pub mod plano;
pub mod protecao;
pub mod vhdx;

pub use erro::Erro;
