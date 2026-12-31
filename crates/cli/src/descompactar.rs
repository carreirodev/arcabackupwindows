use crate::backup::recusa_destino;
use crate::texto::{Barra, tamanho};
use crate::{CANCELAR, Fim, Mensagem, conferir};
use arca_motor::Erro;
use arca_motor::descompactar::descompactar;
use arca_motor::ficha::Ficha;
use arca_motor::imagem::Etapa;
use arca_windows::ambiente::Windows;
use arca_windows::energia::Acordado;
use arca_windows::volume::conferir_destino;
use std::path::Path;

pub fn executar(imagem: &Path, pasta: Option<&Path>) -> Result<Fim, Mensagem> {
    let ficha = Ficha::ler(imagem)?;
    let pasta = match pasta.or(imagem.parent()) {
        // `imagem.vhdx.zst`, sem pasta: é a pasta atual.
        Some(p) if p.as_os_str().is_empty() => Path::new("."),
        Some(p) => p,
        None => return Err("Falta dizer a pasta de destino, com --para.".into()),
    };
    conferir_destino(pasta, None).map_err(recusa_destino)?;
    println!(
        "Imagem de {}, disco {}\n\
         O arquivo .vhdx terá {}. A imagem comprimida não é alterada nem apagada.\n\
         Gravar tudo isso pode demorar bem mais que o backup. Para cancelar, aperte Ctrl+C.\n",
        ficha.criada_em,
        ficha.disco.modelo,
        tamanho(ficha.imagem.tamanho_do_arquivo)
    );

    let _acordado = Acordado::manter();
    let (mut leitura, mut releitura) = (Barra::nova("Descompactando"), None);
    let r = descompactar(
        imagem,
        pasta,
        &Windows,
        &mut |etapa, a, b| match etapa {
            Etapa::Conferindo => releitura
                .get_or_insert_with(|| Barra::nova("Conferindo"))
                .atualizar(a, b),
            _ => leitura.atualizar(a, b),
        },
        &CANCELAR,
    );
    let (vhdx, laudo) = match r {
        Err(Erro::Cancelado) => {
            println!("\nCancelado. Nenhum arquivo foi criado.");
            return Ok(Fim::Desistiu);
        }
        r => r?,
    };
    let fim = conferir::mostrar(&laudo);
    if laudo.aprovada() {
        println!("\nArquivo: {}", vhdx.display());
    } else {
        println!("\nNenhum arquivo foi criado.");
    }
    Ok(fim)
}
