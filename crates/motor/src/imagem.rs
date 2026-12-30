//! O backup do começo ao fim: copia, confere e só então dá à imagem o nome
//! definitivo (B-7 e B-10).

use crate::conferencia::{Laudo, conferir};
use crate::copia::copiar;
use crate::erro::{Erro, Resultado};
use crate::ficha::{self, Ficha};
use crate::fonte::Fonte;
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
    /// Muda o nome e falha se o novo nome já existir.
    fn renomear_sem_substituir(&self, de: &Path, para: &Path) -> io::Result<()>;
    fn espaco_livre(&self, pasta: &Path) -> io::Result<u64>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Etapa {
    Copiando,
    Conferindo,
}

pub struct Pedido<'a> {
    pub pasta: &'a Path,
    /// Nome da imagem, sem extensão.
    pub nome: &'a str,
    pub modelo: &'a str,
    pub criada_em: &'a str,
    pub programa: &'a str,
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
    let final_ = pedido.pasta.join(format!("{}.vhdx", pedido.nome));
    let parcial = pedido.pasta.join(format!("{}.vhdx.parcial", pedido.nome));
    let reprovada = pedido.pasta.join(format!("{}.vhdx.reprovada", pedido.nome));
    let caminho_ficha = Ficha::caminho(&final_);
    for c in [&final_, &caminho_ficha, &reprovada] {
        if c.try_exists().map_err(Erro::Gravacao)? {
            return Err(Erro::JaExiste(c.clone()));
        }
    }

    let precisa = plano.tamanho_do_arquivo() + FOLGA;
    let livre = ambiente
        .espaco_livre(pedido.pasta)
        .map_err(Erro::Gravacao)?;
    if livre < precisa {
        return Err(Erro::SemEspaco { precisa, livre });
    }

    let arquivo = criar_novo(&parcial)?;
    // Daqui em diante, qualquer saída antes da aprovação apaga o parcial.
    let mut descarte = Descarte(vec![parcial.clone()]);

    let mut arquivo = arquivo;
    let sha256 = copiar(
        plano,
        disco,
        &mut fotos,
        &mut arquivo,
        &mut |a, b| progresso(Etapa::Copiando, a, b),
        cancelar,
    )?;
    arquivo.sync_all().map_err(Erro::Gravacao)?;
    drop(arquivo);
    drop(fotos);
    ao_copiar()?;

    let ficha = montar_ficha(pedido, plano, sha256);
    let laudo = conferir(
        ambiente.abrir_sem_cache(&parcial).map_err(Erro::Gravacao)?,
        &ficha,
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

    let mut f = criar_novo(&caminho_ficha)?;
    descarte.0.push(caminho_ficha);
    f.write_all(ficha.para_texto().as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(Erro::Gravacao)?;
    drop(f);
    // Por último: enquanto o nome não muda, não existe imagem pronta.
    ambiente
        .renomear_sem_substituir(&parcial, &final_)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => Erro::JaExiste(final_.clone()),
            _ => Erro::Gravacao(e),
        })?;
    descarte.0.clear();
    Ok(Feito {
        imagem: final_,
        ficha,
        laudo,
    })
}

fn criar_novo(caminho: &Path) -> Resultado<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(caminho)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => Erro::JaExiste(caminho.to_owned()),
            _ => Erro::Gravacao(e),
        })
}

fn montar_ficha(pedido: &Pedido<'_>, plano: &Plano, sha256: String) -> Ficha {
    let ntfs = |a: Alcance, s: Sistema| s == Sistema::Ntfs && a == Alcance::EmUso;
    Ficha {
        versao_da_ficha: ficha::VERSAO,
        programa: pedido.programa.to_owned(),
        criada_em: pedido.criada_em.to_owned(),
        disco: ficha::Disco {
            modelo: pedido.modelo.to_owned(),
            tamanho: plano.geometria.tamanho_disco,
            setor: plano.geometria.setor_logico,
            origem_protegida: false,
        },
        imagem: ficha::Imagem {
            tamanho_do_arquivo: plano.tamanho_do_arquivo(),
            tamanho_do_bloco: TAM_BLOCO,
            blocos: plano.blocos.len() as u64,
            sha256,
        },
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
struct Descarte(Vec<PathBuf>);

impl Drop for Descarte {
    fn drop(&mut self) {
        for c in &self.0 {
            // Se não der para apagar, o nome `.parcial` já diz que não é imagem.
            let _ = std::fs::remove_file(c);
        }
    }
}
