//! O backup do começo ao fim: copia, confere e só então dá à imagem o nome
//! definitivo (B-7 e B-10).

use crate::conferencia::{Laudo, conferir};
use crate::copia::{Copiada, copiar};
use crate::erro::{Erro, Resultado};
use crate::ficha::{self, Ficha, Forma};
use crate::fonte::Fonte;
use crate::gravacao::{Destino, Sequencia};
use crate::plano::{Alcance, Foto, Origem, Plano, Sistema};
use crate::vhdx::TAM_BLOCO;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// O que o motor precisa do sistema e que a biblioteca padrão não garante.
pub trait Ambiente {
    /// Abre para leitura sem passar pelo cache do sistema.
    fn abrir_sem_cache(&self, caminho: &Path) -> io::Result<Box<dyn Fonte>>;
    /// Cria um arquivo novo, sem passar pelo cache do sistema. Falha se já existir.
    fn criar_sem_cache(&self, caminho: &Path) -> io::Result<Box<dyn Destino>>;
    /// Muda o nome e falha se o novo nome já existir.
    fn renomear_sem_substituir(&self, de: &Path, para: &Path) -> io::Result<()>;
    fn espaco_livre(&self, pasta: &Path) -> io::Result<u64>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Etapa {
    Copiando,
    Descompactando,
    Conferindo,
}

pub struct Pedido<'a> {
    pub pasta: &'a Path,
    /// Nome da imagem, sem extensão.
    pub nome: &'a str,
    pub modelo: &'a str,
    pub criada_em: &'a str,
    pub programa: &'a str,
    /// O que [`crate::copia::estimar`] disse. O tamanho certo só se sabe no fim.
    pub tamanho_estimado: u64,
}

#[derive(Debug)]
pub struct Feito {
    /// Caminho final. Se a imagem foi reprovada, termina em `.reprovada`.
    pub imagem: PathBuf,
    pub ficha: Ficha,
    pub laudo: Laudo,
}

/// Sobra além do tamanho da imagem, para a ficha e para o próprio sistema.
const FOLGA: u64 = 64 << 20;

/// Faz a imagem. `ao_copiar` roda depois do último byte lido da origem e antes
/// da conferência: é onde se confirma que as fotos resistiram até o fim e se
/// libera cada uma. Se ele falhar, a imagem é descartada.
#[allow(clippy::too_many_arguments)]
pub fn criar(
    pedido: &Pedido<'_>,
    plano: &Plano,
    disco: &mut dyn Fonte,
    mut fotos: Vec<Foto>,
    ambiente: &dyn Ambiente,
    ao_copiar: impl FnOnce() -> Resultado<()>,
    progresso: &mut dyn FnMut(Etapa, u64, u64),
    cancelar: &AtomicBool,
) -> Resultado<Feito> {
    let com = |fim: &str| pedido.pasta.join(format!("{}{fim}", pedido.nome));
    let final_ = com(".vhdx.zst");
    let parcial = com(".vhdx.zst.parcial");
    let reprovada = com(".vhdx.zst.reprovada");
    let caminho_ficha = Ficha::caminho(&final_);
    // A mesma imagem sem compressão dividiria a ficha com esta.
    recusar_existentes(&[&final_, &com(".vhdx"), &caminho_ficha, &reprovada])?;
    exigir_espaco(ambiente, pedido.pasta, pedido.tamanho_estimado)?;

    let mut arquivo = criar_grande(ambiente, &parcial)?;
    // Daqui em diante, qualquer saída antes da aprovação apaga o parcial.
    let mut descarte = Descarte(vec![parcial.clone()]);

    let copiada = copiar(
        plano,
        disco,
        &mut fotos,
        &mut arquivo,
        &mut |a, b| progresso(Etapa::Copiando, a, b),
        cancelar,
    )?;
    arquivo.terminar().map_err(Erro::Gravacao)?;
    drop(fotos);
    ao_copiar()?;

    let ficha = montar_ficha(pedido, plano, copiada);
    let laudo = conferir(
        ambiente.abrir_sem_cache(&parcial).map_err(Erro::Gravacao)?,
        &ficha,
        Forma::Comprimida,
        &mut |a, b| progresso(Etapa::Conferindo, a, b),
        cancelar,
    )?;

    if !laudo.aprovada() {
        ambiente
            .renomear_sem_substituir(&parcial, &reprovada)
            .map_err(Erro::Gravacao)?;
        descarte.0.clear();
        return Ok(Feito {
            imagem: reprovada,
            ficha,
            laudo,
        });
    }

    gravar_ficha(&ficha, &caminho_ficha, &mut descarte)?;
    // Por último: enquanto o nome não muda, não existe imagem pronta.
    dar_o_nome(ambiente, &parcial, &final_)?;
    descarte.0.clear();
    Ok(Feito {
        imagem: final_,
        ficha,
        laudo,
    })
}

/// O que ficou de backups interrompidos por falta de luz ou por um programa
/// morto, com o tamanho de cada um. Também acha o de um backup em andamento,
/// então só o usuário pode dizer se é para apagar.
pub fn sobras(pasta: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut achadas = vec![];
    for item in std::fs::read_dir(pasta)? {
        let item = item?;
        let nome = item.file_name();
        let nome = nome.to_string_lossy();
        if nome.ends_with(".vhdx.zst.parcial") || nome.ends_with(".vhdx.parcial") {
            achadas.push((item.path(), item.metadata()?.len()));
        }
    }
    achadas.sort();
    Ok(achadas)
}

pub(crate) fn recusar_existentes(caminhos: &[&PathBuf]) -> Resultado<()> {
    for c in caminhos {
        if c.try_exists().map_err(Erro::Gravacao)? {
            return Err(Erro::JaExiste(c.to_path_buf()));
        }
    }
    Ok(())
}

pub(crate) fn exigir_espaco(ambiente: &dyn Ambiente, pasta: &Path, tamanho: u64) -> Resultado<()> {
    let precisa = tamanho + FOLGA;
    let livre = ambiente.espaco_livre(pasta).map_err(Erro::Gravacao)?;
    if livre < precisa {
        return Err(Erro::SemEspaco { precisa, livre });
    }
    Ok(())
}

pub(crate) fn gravar_ficha(ficha: &Ficha, em: &Path, descarte: &mut Descarte) -> Resultado<()> {
    let mut f = criar_novo(em)?;
    descarte.0.push(em.to_owned());
    f.write_all(ficha.para_texto().as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(Erro::Gravacao)
}

pub(crate) fn dar_o_nome(ambiente: &dyn Ambiente, de: &Path, para: &Path) -> Resultado<()> {
    ambiente
        .renomear_sem_substituir(de, para)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => Erro::JaExiste(para.to_owned()),
            _ => Erro::Gravacao(e),
        })
}

/// Para a imagem. Quem grava tem que chamar [`Sequencia::terminar`].
pub(crate) fn criar_grande(ambiente: &dyn Ambiente, caminho: &Path) -> Resultado<Sequencia> {
    let destino = ambiente.criar_sem_cache(caminho);
    Ok(Sequencia::nova(destino.map_err(|e| ao_criar(caminho, e))?))
}

fn criar_novo(caminho: &Path) -> Resultado<File> {
    let mut opcoes = OpenOptions::new();
    let arquivo = opcoes.write(true).create_new(true).open(caminho);
    arquivo.map_err(|e| ao_criar(caminho, e))
}

fn ao_criar(caminho: &Path, e: io::Error) -> Erro {
    match e.kind() {
        io::ErrorKind::AlreadyExists => Erro::JaExiste(caminho.to_owned()),
        _ => Erro::Gravacao(e),
    }
}

fn montar_ficha(pedido: &Pedido<'_>, plano: &Plano, copiada: Copiada) -> Ficha {
    let ntfs = |a: Alcance, s: Sistema| s == Sistema::Ntfs && a == Alcance::EmUso;
    Ficha {
        versao_da_ficha: ficha::VERSAO,
        programa: pedido.programa.to_owned(),
        criada_em: pedido.criada_em.to_owned(),
        disco: ficha::Disco {
            modelo: pedido.modelo.to_owned(),
            tamanho: plano.geometria.tamanho_disco,
            setor: plano.geometria.setor_logico,
            origem_protegida: plano.particoes.iter().any(|p| p.protegida),
        },
        imagem: ficha::Imagem {
            tamanho_do_arquivo: plano.tamanho_do_arquivo(),
            tamanho_do_bloco: TAM_BLOCO,
            blocos: plano.blocos.len() as u64,
            sha256: copiada.sha256_do_vhdx,
        },
        comprimida: Some(ficha::Comprimida {
            formato: "zstd".to_owned(),
            tamanho_do_arquivo: copiada.gravada.tamanho,
            sha256: copiada.gravada.sha256,
        }),
        particoes: plano
            .particoes
            .iter()
            .map(|p| ficha::Particao {
                indice: p.particao.indice,
                nome: p.particao.nome.clone(),
                inicio: p.particao.inicio,
                tamanho: p.particao.tamanho,
                ntfs: ntfs(p.alcance, p.sistema),
                copiada_da_foto: p.origem != Origem::Disco,
                bytes_copiados: p.bytes,
            })
            .collect(),
    }
}

/// Apaga o que sobrou de uma tentativa que não terminou.
pub(crate) struct Descarte(pub(crate) Vec<PathBuf>);

impl Drop for Descarte {
    fn drop(&mut self) {
        for c in &self.0 {
            // Se não der para apagar, o nome `.parcial` já diz que não é imagem.
            let _ = std::fs::remove_file(c);
        }
    }
}
