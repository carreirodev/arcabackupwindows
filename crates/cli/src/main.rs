//! Linha de comando do Arca. Aqui ficam as frases; as decisões ficam
//! no motor.

mod argumentos;
#[cfg(windows)]
mod backup;
mod conferir;
#[cfg(windows)]
mod descompactar;
#[cfg(windows)]
mod discos;
mod texto;

use argumentos::Comando;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

/// Ligado pelo Ctrl+C e ao fechar a janela.
static CANCELAR: AtomicBool = AtomicBool::new(false);

/// Como o programa terminou, para quem o chama de um script.
pub enum Fim {
    Certo,
    /// O usuário não confirmou ou cancelou.
    Desistiu,
    Reprovada,
}

/// Mensagem de erro pronta: o que houve e o que fazer.
pub struct Mensagem(pub String);

impl From<&str> for Mensagem {
    fn from(t: &str) -> Self {
        Self(t.into())
    }
}

impl From<String> for Mensagem {
    fn from(t: String) -> Self {
        Self(t)
    }
}

const AJUDA: &str = "\
Arca: copia o disco inteiro para um arquivo, com o Windows ligado.

  arca discos
      Mostra os discos do computador. Não altera nada.

  arca backup --para PASTA [--disco N] [--nome NOME] [--sim] [--sem-criptografia]
      Copia um disco para uma imagem comprimida dentro de PASTA e confere a
      imagem.
      Sem --disco, copia o disco do Windows.
      Com --sim, não pede confirmação.
      Um disco com BitLocker vira uma imagem sem criptografia. O Arca pergunta se
      pode; com --sem-criptografia, você já responde que sim.

  arca conferir IMAGEM.vhdx.zst
      Relê uma imagem inteira e diz se ela continua fiel. Também aceita .vhdx.

  arca descompactar IMAGEM.vhdx.zst [--para PASTA]
      Cria o .vhdx comum, que o Windows e o Hyper-V abrem. Precisa de espaço
      para a imagem sem compressão. A imagem comprimida continua onde está.

Os comandos `discos` e `backup` precisam de um terminal de administrador.
Esta versão ainda não restaura. Não use o Arca como único backup.
";

fn main() -> ExitCode {
    let comando = match argumentos::ler(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(m) => {
            eprintln!("{m}\n\n{AJUDA}");
            return ExitCode::from(2);
        }
    };
    if ctrlc::set_handler(|| CANCELAR.store(true, Ordering::Relaxed)).is_err() {
        eprintln!("Aviso: o Ctrl+C vai interromper o programa sem limpar o arquivo parcial.");
    }
    // Só `ajuda` e `discos` são rápidos demais para isto importar. Se falhar, o
    // Arca funciona igual, só cede menos a vez.
    #[cfg(windows)]
    let _ = arca_windows::prioridade::do_processador();
    let r = match comando {
        Comando::Ajuda => {
            print!("{AJUDA}");
            Ok(Fim::Certo)
        }
        Comando::Conferir { imagem } => conferir::executar(&imagem),
        #[cfg(windows)]
        Comando::Discos => discos::executar(),
        #[cfg(windows)]
        Comando::Backup(p) => backup::executar(&p),
        #[cfg(windows)]
        Comando::Descompactar { imagem, pasta } => {
            descompactar::executar(&imagem, pasta.as_deref())
        }
        #[cfg(not(windows))]
        Comando::Discos | Comando::Backup(_) | Comando::Descompactar { .. } => {
            Err("Este comando só funciona no Windows.".into())
        }
    };
    match r {
        Ok(Fim::Certo) => ExitCode::SUCCESS,
        Ok(Fim::Desistiu) => ExitCode::from(4),
        Ok(Fim::Reprovada) => ExitCode::from(3),
        Err(Mensagem(m)) => {
            eprintln!("\nNão deu certo. {m}");
            ExitCode::FAILURE
        }
    }
}
