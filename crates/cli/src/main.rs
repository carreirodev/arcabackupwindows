//! Linha de comando do Arca (fase 0). Aqui ficam as frases; as decisões ficam
//! no motor.

mod argumentos;
#[cfg(windows)]
mod backup;
mod conferir;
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

  arca backup --para PASTA [--disco N] [--nome NOME] [--sim]
      Copia um disco para uma imagem dentro de PASTA e confere a imagem.
      Sem --disco, copia o disco do Windows.
      Com --sim, não pede confirmação.

  arca conferir IMAGEM.vhdx
      Relê uma imagem inteira e diz se ela continua fiel.

Os comandos `discos` e `backup` precisam de um terminal de administrador.
Esta é a fase 0: ela ainda não restaura. Não use o Arca como único backup.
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
        #[cfg(not(windows))]
        Comando::Discos | Comando::Backup(_) => Err("Este comando só funciona no Windows.".into()),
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
