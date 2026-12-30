//! A ficha: arquivo de texto ao lado da imagem, com o que é preciso para
//! conferi-la de novo no futuro (C-3).

use crate::erro::{Erro, Resultado};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A versão 1 é da fase 0, quando a imagem não era comprimida.
pub const VERSAO: u32 = 2;

/// Em que forma a imagem está. A mesma ficha serve para as duas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forma {
    /// `.vhdx`, que o Windows abre.
    Vhdx,
    /// `.vhdx.zst`, a que o Arca grava.
    Comprimida,
}

impl Forma {
    pub fn do_nome(imagem: &Path) -> Self {
        match imagem.extension() {
            Some(e) if e.eq_ignore_ascii_case("zst") => Self::Comprimida,
            _ => Self::Vhdx,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ficha {
    pub versao_da_ficha: u32,
    pub programa: String,
    /// Data e hora locais em que a cópia começou, com o fuso.
    pub criada_em: String,
    pub disco: Disco,
    pub imagem: Imagem,
    /// Só não existe nas fichas da versão 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comprimida: Option<Comprimida>,
    #[serde(rename = "particao")]
    pub particoes: Vec<Particao>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disco {
    pub modelo: String,
    pub tamanho: u64,
    pub setor: u32,
    /// K-6. Na fase 0 é sempre falso, porque disco protegido é recusado.
    pub origem_protegida: bool,
}

/// O VHDX, sem compressão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imagem {
    pub tamanho_do_arquivo: u64,
    pub tamanho_do_bloco: u64,
    pub blocos: u64,
    /// Do arquivo inteiro. É o mesmo valor que `Get-FileHash` mostra.
    pub sha256: String,
}

/// O arquivo `.vhdx.zst`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comprimida {
    pub formato: String,
    pub tamanho_do_arquivo: u64,
    /// Do arquivo inteiro. É o mesmo valor que `Get-FileHash` mostra.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Particao {
    pub indice: u32,
    pub nome: String,
    pub inicio: u64,
    pub tamanho: u64,
    pub ntfs: bool,
    pub copiada_da_foto: bool,
    pub bytes_copiados: u64,
}

impl Ficha {
    /// `algo.vhdx` e `algo.vhdx.zst` têm a ficha em `algo.ficha.txt`.
    pub fn caminho(imagem: &Path) -> PathBuf {
        match Forma::do_nome(imagem) {
            Forma::Vhdx => imagem.with_extension("ficha.txt"),
            Forma::Comprimida => imagem.with_extension("").with_extension("ficha.txt"),
        }
    }

    pub fn para_texto(&self) -> String {
        let corpo = toml::to_string(self).expect("a ficha sempre vira texto");
        format!("# Ficha do Arca. Sem este arquivo a imagem não pode ser conferida.\n\n{corpo}")
    }

    pub fn ler(imagem: &Path) -> Resultado<Self> {
        let texto = std::fs::read_to_string(Self::caminho(imagem))
            .map_err(|e| Erro::Ficha(e.to_string()))?;
        let ficha: Self = toml::from_str(&texto).map_err(|e| Erro::Ficha(e.to_string()))?;
        if !(1..=VERSAO).contains(&ficha.versao_da_ficha) {
            return Err(Erro::Ficha(format!(
                "versão {} desconhecida",
                ficha.versao_da_ficha
            )));
        }
        Ok(ficha)
    }
}
