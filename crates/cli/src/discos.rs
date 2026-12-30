use crate::texto::tamanho;
use crate::{Fim, Mensagem};
use arca_motor::gpt::{self, Particao};
use arca_motor::plano::{Sistema, identificar};
use arca_motor::protecao::Estado;
use arca_windows::disco::{self, Disco, DiscoFisico, Ligacao};
use arca_windows::protecao::{self, Estados};
use arca_windows::volume::{self, Volume};
use arca_windows::{Falha, vss};

impl From<Falha> for Mensagem {
    fn from(f: Falha) -> Self {
        Self(match f {
            Falha::SemPermissao { .. } => "O Windows só deixa ler o disco como administrador.\n\
                 No menu Iniciar, procure por Terminal, clique com o botão direito, escolha\n\
                 \"Executar como administrador\" e repita o comando."
                .into(),
            Falha::Sistema { operacao, causa } => {
                format!("O Windows recusou uma operação ({operacao}): {causa}")
            }
            Falha::Vss { passo, codigo } => format!(
                "O Windows não conseguiu tirar a foto do disco (código 0x{codigo:08X}, em {passo}).\n{}",
                conselho_vss(codigo)
            ),
            Falha::Protecao(causa) => {
                format!("O Windows não disse se há BitLocker nos discos ({causa}).")
            }
        })
    }
}

fn conselho_vss(codigo: u32) -> &'static str {
    match codigo {
        0x8004_2316 => {
            "Outro programa está tirando uma foto agora. Espere alguns minutos e repita."
        }
        0x8004_231F => {
            "Falta espaço livre no disco copiado para guardar a foto. Libere espaço nele."
        }
        0x8004_2313 | 0x8004_2314 => {
            "O disco estava ocupado demais. Feche programas que gravam muito e repita."
        }
        _ => "Reinicie o computador e tente de novo. Se repetir, guarde o código acima.",
    }
}

pub fn executar() -> Result<Fim, Mensagem> {
    let volumes = volume::listar()?;
    let do_windows = volume::disco_do_windows()?;
    let estados = protecao::consultar();
    let estados = estados.as_ref().ok();
    for d in disco::listar() {
        println!("{}", cabecalho(&d, do_windows));
        match mostrar_particoes(&d, &volumes, estados) {
            Ok(()) => {}
            // Sem permissão, nenhum disco abre: dizer uma vez basta.
            Err(Problema::Falha(f @ Falha::SemPermissao { .. })) => return Err(f.into()),
            Err(Problema::Falha(f)) => println!("    {}", Mensagem::from(f).0),
            Err(Problema::Motor(e)) => println!("    {}", Mensagem::from(e).0),
        }
        println!();
    }
    Ok(Fim::Certo)
}

pub fn cabecalho(d: &Disco, do_windows: u32) -> String {
    let marca = if d.numero == do_windows {
        "  <- disco do Windows"
    } else {
        ""
    };
    let nome = if d.modelo.is_empty() {
        "(sem nome)"
    } else {
        &d.modelo
    };
    format!("Disco {}: {nome}, {}{marca}", d.numero, tamanho(d.tamanho))
}

enum Problema {
    Falha(Falha),
    Motor(arca_motor::Erro),
}

fn mostrar_particoes(
    d: &Disco,
    volumes: &[Volume],
    estados: Option<&Estados>,
) -> Result<(), Problema> {
    if d.ligacao == Ligacao::Raid {
        println!("    Aviso: ligado em modo RAID. Se for RAID de verdade, o Arca não suporta.");
    }
    let mut f = DiscoFisico::abrir(d).map_err(Problema::Falha)?;
    let g = gpt::ler(&mut f, d.setor_logico).map_err(Problema::Motor)?;
    for p in &g.particoes {
        let (sistema, bitlocker) = identificar(&mut f, p).map_err(Problema::Motor)?;
        let v = volume_da_particao(volumes, d.numero, p);
        let letras = v.map(|v| v.caminhos.join(" ")).unwrap_or_default();
        let sistema = match (bitlocker, sistema) {
            (true, _) => "BitLocker",
            (_, Sistema::Ntfs) => "NTFS",
            (_, Sistema::Fat) => "FAT32",
            (_, Sistema::Desconhecido) => "",
        };
        println!(
            "    {}. {:<14} {:>9}  {sistema:<9}  {letras}",
            p.indice,
            tipo(p),
            tamanho(p.tamanho),
        );
        let estado = v.and_then(|v| estados?.de(v));
        if bitlocker
            || !matches!(
                estado,
                None | Some(Estado::Decifrado | Estado::Desconhecido)
            )
        {
            println!("       {}", situacao(estado));
        }
    }
    Ok(())
}

/// O estado do BitLocker de uma partição, e se dá para copiar (K-1).
pub fn situacao(e: Option<Estado>) -> &'static str {
    match e {
        Some(Estado::Cifrado { ligada: true }) => "BitLocker ligado, e a unidade está destravada",
        Some(Estado::Cifrado { ligada: false }) => {
            "criptografada, mas com a proteção suspensa ou ainda não ativada"
        }
        Some(Estado::EmAndamento) => {
            "criptografia ou descriptografia em andamento: o Arca não copia agora"
        }
        Some(Estado::Travado) => "travada pelo BitLocker: o Arca não copia enquanto não destravar",
        Some(Estado::Decifrado | Estado::Desconhecido) | None => {
            "o Windows não disse o estado do BitLocker"
        }
    }
}

pub fn volume_da_particao<'a>(
    volumes: &'a [Volume],
    disco: u32,
    p: &Particao,
) -> Option<&'a Volume> {
    volumes.iter().find(|v| comeca_em(v, disco, p))
}

pub fn comeca_em(v: &Volume, disco: u32, p: &Particao) -> bool {
    let mut pedacos = v.pedacos.iter();
    pedacos.any(|x| x.disco == disco && x.inicio == p.inicio)
}

pub fn tipo(p: &Particao) -> &'static str {
    match p.tipo {
        gpt::TIPO_EFI => "Inicialização",
        gpt::TIPO_RESERVADA => "Reservada",
        gpt::TIPO_DADOS => "Dados",
        gpt::TIPO_RECUPERACAO => "Recuperação",
        _ => "Outra",
    }
}

pub fn avisos_da_foto(fotos: &vss::Fotos) {
    for f in &fotos.com_falha {
        println!(
            "Aviso: \"{}\" não se preparou para a foto (0x{:08X}). Os arquivos dele podem voltar\n\
             como se tivesse faltado luz naquele instante.",
            f.nome, f.codigo
        );
    }
}
