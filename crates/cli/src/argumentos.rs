use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct PedidoDeBackup {
    pub pasta: PathBuf,
    pub disco: Option<u32>,
    pub nome: Option<String>,
    pub sim: bool,
    /// A confirmação própria de K-3, que `sim` não substitui.
    pub sem_criptografia: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Comando {
    Ajuda,
    Discos,
    Backup(PedidoDeBackup),
    Conferir {
        imagem: PathBuf,
    },
    Descompactar {
        imagem: PathBuf,
        /// Sem ela, a mesma pasta da imagem.
        pasta: Option<PathBuf>,
    },
}

pub fn ler(args: impl Iterator<Item = String>) -> Result<Comando, String> {
    let mut args = args.peekable();
    let comando = args.next();
    match comando.as_deref() {
        None | Some("ajuda" | "--ajuda" | "--help" | "-h" | "/?") => Ok(Comando::Ajuda),
        Some("discos") => fim(args, Comando::Discos),
        Some("conferir") => {
            let imagem = args.next().ok_or("Falta dizer qual imagem conferir.")?;
            let imagem = imagem.into();
            fim(args, Comando::Conferir { imagem })
        }
        Some("descompactar") => {
            let imagem = args.next().ok_or("Falta dizer qual imagem descompactar.")?;
            let imagem = imagem.into();
            let pasta = match args.next_if_eq("--para") {
                Some(_) => Some(args.next().ok_or("Falta o valor de --para.")?.into()),
                None => None,
            };
            fim(args, Comando::Descompactar { imagem, pasta })
        }
        Some("backup") => backup(args),
        Some(outro) => Err(format!("Não conheço o comando \"{outro}\".")),
    }
}

fn backup(mut args: impl Iterator<Item = String>) -> Result<Comando, String> {
    let (mut pasta, mut disco, mut nome) = (None, None, None);
    let (mut sim, mut sem_criptografia) = (false, false);
    while let Some(a) = args.next() {
        let mut valor = || args.next().ok_or(format!("Falta o valor de {a}."));
        match a.as_str() {
            "--para" => pasta = Some(PathBuf::from(valor()?)),
            "--disco" => {
                let v = valor()?;
                let n = v.parse();
                disco = Some(n.map_err(|_| format!("\"{v}\" não é um número de disco."))?);
            }
            "--nome" => {
                let v = valor()?;
                if !nome_valido(&v) {
                    return Err(format!(
                        "\"{v}\" não serve como nome. Use letras, números, espaço, ponto, - e _."
                    ));
                }
                nome = Some(v);
            }
            "--sim" => sim = true,
            "--sem-criptografia" => sem_criptografia = true,
            _ => return Err(format!("Não conheço a opção \"{a}\".")),
        }
    }
    Ok(Comando::Backup(PedidoDeBackup {
        pasta: pasta.ok_or("Falta dizer a pasta de destino, com --para.")?,
        disco,
        nome,
        sim,
        sem_criptografia,
    }))
}

/// Só o que é nome de arquivo em qualquer sistema, sem jeito de sair da pasta.
fn nome_valido(n: &str) -> bool {
    !n.starts_with(['.', ' '])
        && !n.ends_with(['.', ' '])
        && !n.is_empty()
        && n.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'))
}

fn fim(mut args: impl Iterator<Item = String>, c: Comando) -> Result<Comando, String> {
    match args.next() {
        None => Ok(c),
        Some(a) => Err(format!("Sobrou \"{a}\" no comando.")),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn l(s: &[&str]) -> Result<Comando, String> {
        ler(s.iter().map(|s| s.to_string()))
    }

    #[test]
    fn backup_com_tudo() {
        let c = l(&["backup", "--disco", "2", "--para", r"E:\Imagens", "--sim"]).unwrap();
        assert_eq!(
            c,
            Comando::Backup(PedidoDeBackup {
                pasta: r"E:\Imagens".into(),
                disco: Some(2),
                nome: None,
                sim: true,
                sem_criptografia: false,
            })
        );
    }

    #[test]
    fn sim_nao_vale_como_aceite_da_imagem_sem_criptografia() {
        let aceite = |a: &[&str]| match l(a).unwrap() {
            Comando::Backup(p) => (p.sim, p.sem_criptografia),
            c => panic!("{c:?}"),
        };
        let base = ["backup", "--para", "x"];
        assert_eq!(aceite(&base), (false, false));
        assert_eq!(aceite(&[&base[..], &["--sim"]].concat()), (true, false));
        let so = [&base[..], &["--sem-criptografia"]].concat();
        assert_eq!(aceite(&so), (false, true));
    }

    #[test]
    fn descompactar_com_e_sem_pasta() {
        let imagem = || PathBuf::from("x.vhdx.zst");
        assert_eq!(
            l(&["descompactar", "x.vhdx.zst"]).unwrap(),
            Comando::Descompactar {
                imagem: imagem(),
                pasta: None
            }
        );
        assert_eq!(
            l(&["descompactar", "x.vhdx.zst", "--para", r"E:\Imagens"]).unwrap(),
            Comando::Descompactar {
                imagem: imagem(),
                pasta: Some(r"E:\Imagens".into())
            }
        );
    }

    #[test]
    fn pedidos_incompletos_ou_estranhos_nao_passam() {
        for ruim in [
            &["backup"][..],
            &["backup", "--para"],
            &["backup", "--para", "x", "--disco", "C:"],
            &["backup", "--para", "x", "--nome", r"..\fora"],
            &["backup", "--para", "x", "--nome", "a:b"],
            &["backup", "--para", "x", "--forca"],
            &["discos", "sobra"],
            &["conferir"],
            &["descompactar"],
            &["descompactar", "x.vhdx.zst", "--para"],
            &["descompactar", "x.vhdx.zst", "y.vhdx"],
            &["restaurar"],
        ] {
            assert!(l(ruim).is_err(), "{ruim:?}");
        }
    }
}
