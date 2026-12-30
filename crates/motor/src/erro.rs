use crate::protecao::Impedimento;
use std::io;

/// Por que um disco fica de fora (R-3 e R-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recusa {
    /// Não há tabela GPT: disco MBR ou vazio.
    SemGpt,
    /// Partição de disco dinâmico do Windows.
    DiscoDinamico,
    /// Partição que pertence ao Storage Spaces.
    StorageSpaces,
    /// Partição com BitLocker num estado que não dá para copiar.
    BitLocker { particao: u32, motivo: Impedimento },
    /// Setor lógico que o formato VHDX não representa.
    SetorNaoSuportado { bytes: u32 },
}

/// O que está errado numa tabela GPT que existe, mas não é confiável.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefeitoGpt {
    Assinatura,
    CrcDoCabecalho,
    CrcDasEntradas,
    CampoForaDoDisco,
    ParticoesSobrepostas,
    CopiasDiferentes,
}

/// Qual das duas cópias da GPT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopiaGpt {
    Principal,
    Reserva,
}

/// De onde vinha a leitura que falhou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Local {
    Disco,
    /// Foto da partição que começa neste byte do disco.
    Foto {
        inicio_particao: u64,
    },
    Imagem,
}

#[derive(Debug, thiserror::Error)]
pub enum Erro {
    #[error("falha de leitura em {local:?}, byte {pos}: {causa}")]
    Leitura {
        local: Local,
        pos: u64,
        causa: io::Error,
    },
    #[error("falha de gravação: {0}")]
    Gravacao(io::Error),
    #[error("disco não suportado: {0:?}")]
    NaoSuportado(Recusa),
    #[error("tabela GPT ({copia:?}) com defeito: {defeito:?}")]
    Gpt {
        copia: CopiaGpt,
        defeito: DefeitoGpt,
    },
    #[error("a foto da partição {particao} é menor que a partição")]
    FotoMenorQueParticao { particao: u32 },
    #[error("espaço insuficiente: precisa de {precisa}, há {livre}")]
    SemEspaco { precisa: u64, livre: u64 },
    #[error("já existe um arquivo com este nome: {0}")]
    JaExiste(std::path::PathBuf),
    #[error("imagem comprimida inválida: {0}")]
    Comprimida(&'static str),
    #[error("VHDX inválido: {0}")]
    Vhdx(&'static str),
    #[error("ficha ilegível: {0}")]
    Ficha(String),
    #[error("cancelado")]
    Cancelado,
    /// Falha vinda de fora do motor (por exemplo, a foto sumiu).
    #[error("{0}")]
    Ambiente(String),
}

pub type Resultado<T> = std::result::Result<T, Erro>;
