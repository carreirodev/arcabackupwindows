//! Devolve o VHDX comum de uma imagem comprimida, para abri-la fora do Arca.

use crate::conferencia::{Laudo, conferir, percorrer};
use crate::erro::{Erro, Local, Resultado};
use crate::ficha::{Ficha, Forma};
use crate::imagem::{
    Ambiente, Descarte, Etapa, criar_novo, dar_o_nome, exigir_espaco, gravar_ficha,
    recusar_existentes,
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Cria `algo.vhdx` em `pasta` a partir de `algo.vhdx.zst`, que não é alterada.
///
/// Só existe arquivo novo se o laudo for de aprovação: a imagem é conferida
/// enquanto é lida, e o VHDX gravado é relido do disco no fim.
pub fn descompactar(
    imagem: &Path,
    pasta: &Path,
    ambiente: &dyn Ambiente,
    progresso: &mut dyn FnMut(Etapa, u64, u64),
    cancelar: &AtomicBool,
) -> Resultado<(PathBuf, Laudo)> {
    let ficha = Ficha::ler(imagem)?;
    let Some(nome) = imagem
        .file_stem()
        .filter(|_| Forma::do_nome(imagem) == Forma::Comprimida)
    else {
        return Err(Erro::Comprimida("o nome não termina em .zst"));
    };
    let final_ = pasta.join(nome);
    let mut parcial = final_.clone().into_os_string();
    parcial.push(".parcial");
    let parcial = PathBuf::from(parcial);
    recusar_existentes(&[&final_])?;
    // Na mesma pasta, a ficha que já está lá serve para as duas.
    let caminho_ficha = Ficha::caminho(&final_);
    let ja_tem_ficha = Ficha::ler(&final_).is_ok_and(|f| f == ficha);
    if !ja_tem_ficha {
        recusar_existentes(&[&caminho_ficha])?;
    }
    exigir_espaco(ambiente, pasta, ficha.imagem.tamanho_do_arquivo)?;
    let origem = ambiente
        .abrir_sem_cache(imagem)
        .map_err(|causa| Erro::Leitura {
            local: Local::Imagem,
            pos: 0,
            causa,
        })?;

    let mut arquivo = criar_novo(&parcial)?;
    let mut descarte = Descarte(vec![parcial.clone()]);
    let (laudo, _) = percorrer(
        origem,
        &ficha,
        &mut |dados| arquivo.write_all(dados),
        &mut |a, b| progresso(Etapa::Descompactando, a, b),
        cancelar,
    )?;
    if !laudo.aprovada() {
        return Ok((final_, laudo));
    }
    arquivo.sync_all().map_err(Erro::Gravacao)?;
    drop(arquivo);

    let laudo = conferir(
        ambiente.abrir_sem_cache(&parcial).map_err(Erro::Gravacao)?,
        &ficha,
        Forma::Vhdx,
        &mut |a, b| progresso(Etapa::Conferindo, a, b),
        cancelar,
    )?;
    if laudo.aprovada() {
        if !ja_tem_ficha {
            gravar_ficha(&ficha, &caminho_ficha, &mut descarte)?;
        }
        dar_o_nome(ambiente, &parcial, &final_)?;
        descarte.0.clear();
    }
    Ok((final_, laudo))
}
