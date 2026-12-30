use crate::texto::{self, Barra};
use crate::{CANCELAR, Fim, Mensagem};
use arca_motor::Erro;
use arca_motor::conferencia::{Laudo, conferir};
use arca_motor::ficha::{Ficha, Forma};
use arca_motor::fonte::Fonte;
use std::io;
use std::path::Path;

pub fn executar(imagem: &Path) -> Result<Fim, Mensagem> {
    let ficha = Ficha::ler(imagem)?;
    let arquivo = abrir(imagem).map_err(|causa| Erro::Leitura {
        local: arca_motor::erro::Local::Imagem,
        pos: 0,
        causa,
    })?;
    println!(
        "Imagem de {}, disco {}",
        ficha.criada_em, ficha.disco.modelo
    );
    let mut barra = Barra::nova("Conferindo");
    let laudo = conferir(
        arquivo,
        &ficha,
        Forma::do_nome(imagem),
        &mut |a, b| barra.atualizar(a, b),
        &CANCELAR,
    );
    match laudo {
        Err(Erro::Cancelado) => {
            println!("\nConferência cancelada. A imagem não foi alterada nem aprovada.");
            Ok(Fim::Desistiu)
        }
        Err(e) => Err(e.into()),
        Ok(l) => Ok(mostrar(&l)),
    }
}

pub fn mostrar(laudo: &Laudo) -> Fim {
    if laudo.aprovada() {
        println!(
            "\nAPROVADA. A imagem é uma cópia fiel do que foi lido do disco.\n\
             Isso não prova que o Windows dela inicia: só um teste de inicialização prova."
        );
        Fim::Certo
    } else {
        println!("\nREPROVADA. Não conte com esta imagem:");
        for d in &laudo.defeitos {
            println!("  - {}", texto::defeito(d));
        }
        Fim::Reprovada
    }
}

#[cfg(windows)]
fn abrir(imagem: &Path) -> io::Result<Box<dyn Fonte>> {
    use arca_motor::imagem::Ambiente;
    arca_windows::ambiente::Windows.abrir_sem_cache(imagem)
}

#[cfg(not(windows))]
fn abrir(imagem: &Path) -> io::Result<Box<dyn Fonte>> {
    let f = std::fs::File::open(imagem)?;
    Ok(Box::new(arca_motor::fonte::ArquivoFonte::novo(f)?))
}
