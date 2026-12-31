//! O que o Windows diz sobre o BitLocker de cada volume (K-1).
//!
//! Só consulta duas propriedades. Nenhum método da classe é chamado, e é por
//! método que se desliga, suspende ou lê chave (K-7).

use crate::com;
use crate::sistema::{Falha, R};
use crate::volume::Volume;
use arca_motor::protecao::Estado;
use serde::Deserialize;
use wmi::{AuthLevel, WMIConnection, WMIResult};

#[derive(Deserialize)]
#[serde(rename = "Win32_EncryptableVolume", rename_all = "PascalCase")]
struct Linha {
    /// `\\?\Volume{...}\`, igual a [`Volume::nome`].
    #[serde(rename = "DeviceID")]
    volume: String,
    conversion_status: Option<u32>,
    protection_status: Option<u32>,
}

/// O estado de cada volume, no instante da consulta.
pub struct Estados(Vec<(String, Estado)>);

impl Estados {
    /// `None` se o Windows não falou deste volume.
    pub fn de(&self, volume: &Volume) -> Option<Estado> {
        let achado = self
            .0
            .iter()
            .find(|(nome, _)| nome.eq_ignore_ascii_case(&volume.nome));
        achado.map(|(_, e)| *e)
    }
}

pub fn consultar() -> R<Estados> {
    com::iniciar()
        .map_err(|(passo, codigo)| Falha::Protecao(format!("{passo}: 0x{codigo:08X}")))?;
    let linhas = linhas().map_err(|e| Falha::Protecao(e.to_string()))?;
    Ok(Estados(
        linhas
            .into_iter()
            .map(|l| {
                let estado = Estado::do_windows(l.conversion_status, l.protection_status);
                (l.volume, estado)
            })
            .collect(),
    ))
}

fn linhas() -> WMIResult<Vec<Linha>> {
    let wmi = WMIConnection::with_namespace_path(r"ROOT\CIMV2\Security\MicrosoftVolumeEncryption")?;
    // Esta classe só responde a uma conexão cifrada.
    wmi.set_proxy_blanket(AuthLevel::PktPrivacy)?;
    wmi.query()
}
