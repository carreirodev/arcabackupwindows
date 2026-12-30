//! Tudo que o Arca sabe sobre o Windows.
//!
//! Regra 1 da seção 6 do PRD: nenhum disco, volume ou foto é aberto com
//! permissão de escrita. Os únicos lugares que abrem dispositivos são
//! [`disco::DiscoFisico`] e [`vss`], e os dois pedem só leitura.
#![cfg(windows)]

pub mod ambiente;
pub mod disco;
pub mod energia;
mod sistema;
pub mod volume;
pub mod vss;

pub use sistema::Falha;
