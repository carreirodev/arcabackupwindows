use crate::argumentos::PedidoDeBackup;
use crate::discos::{avisos_da_foto, cabecalho, comeca_em, situacao, tipo, volume_da_particao};
use crate::texto::{Barra, tamanho};
use crate::{CANCELAR, Fim, Mensagem, conferir};
use arca_motor::Erro;
use arca_motor::copia::estimar;
use arca_motor::erro::Recusa;
use arca_motor::gpt::{self, Gpt, Particao};
use arca_motor::imagem::{Ambiente, Etapa, Pedido, criar, sobras};
use arca_motor::plano::{Alcance, identificar, montar};
use arca_motor::protecao::{Estado, avaliar};
use arca_motor::vhdx::Geometria;
use arca_windows::Falha;
use arca_windows::ambiente::Windows;
use arca_windows::disco::{self, Disco, DiscoFisico, Ligacao};
use arca_windows::energia::Acordado;
use arca_windows::onedrive;
use arca_windows::protecao::{self, Estados};
use arca_windows::volume::{self, RecusaDestino, Volume};
use arca_windows::vss::Fotos;
use std::io::{self, Write};
use std::path::Path;

/// Tudo que muda no disco durante a cópia ocupa espaço nele, para a foto
/// continuar igual. Estes limites são prudência, e não regra do Windows.
const LIVRE_MINIMO: u64 = 1 << 30;
const LIVRE_CONFORTAVEL: u64 = 10 << 30;

pub fn executar(p: &PedidoDeBackup) -> Result<Fim, Mensagem> {
    let do_windows = volume::disco_do_windows()?;
    let numero = p.disco.unwrap_or(do_windows);
    let d = disco::listar()
        .into_iter()
        .find(|d| d.numero == numero)
        .ok_or_else(|| format!("Não existe o disco {numero}. Veja a lista com: arca discos"))?;
    let volumes = volume::listar()?;
    let volumes: Vec<Volume> = volumes
        .into_iter()
        .filter(|v| v.esta_no_disco(numero))
        .collect();

    // Todas as recusas vêm antes de qualquer gravação.
    if numero == do_windows && !disco::iniciou_por_uefi() {
        return Err("Este computador inicia no modo antigo (BIOS), que o Arca não suporta.".into());
    }
    if d.ligacao == Ligacao::StorageSpaces {
        return Err(Erro::NaoSuportado(Recusa::StorageSpaces).into());
    }
    let mut origem = DiscoFisico::abrir(&d)?;
    let g = gpt::ler(&mut origem, d.setor_logico)?;
    let estados = protecao::consultar();
    let protegidas = particoes_protegidas(&mut origem, &g, &volumes, numero, &estados)?;
    let com_foto = volumes_com_foto(&volumes, &g, numero, &protegidas)?;
    let destino = volume::conferir_destino(&p.pasta, Some(numero)).map_err(recusa_destino)?;
    if !protegidas.is_empty() && p.sim && !p.sem_criptografia {
        return Err(
            "Este disco tem BitLocker, e a imagem dele sai sem criptografia. O --sim não\n\
                    vale para isso: se você aceita, acrescente --sem-criptografia ao comando."
                .into(),
        );
    }

    mostrar_plano(&d, do_windows, &g, &volumes, &protegidas, &destino);
    let estado_do_destino = estados.as_ref().map(|e| e.de(&destino));
    mostrar_protecao_do_destino(&estado_do_destino);
    mostrar_onedrive(numero);
    mostrar_sobras(&p.pasta);
    for v in &com_foto {
        let onde = v.caminhos.join(" ");
        if v.livre < LIVRE_MINIMO {
            return Err(format!(
                "Há só {} livres em {onde}. A foto precisa de espaço nele durante a cópia:\n\
                 libere pelo menos {}.",
                tamanho(v.livre),
                tamanho(LIVRE_MINIMO)
            )
            .into());
        }
        if v.livre < LIVRE_CONFORTAVEL {
            println!(
                "Aviso: há {} livres em {onde}. Se encher durante a cópia, o Windows descarta a\n\
                 foto e o Arca descarta a imagem.",
                tamanho(v.livre)
            );
        }
    }
    if !protegidas.is_empty() {
        avisar_sem_criptografia(&protegidas);
    }
    // K-3: cada confirmação é uma pergunta.
    let aceitou = (protegidas.is_empty()
        || p.sem_criptografia
        || perguntar(
            "Se você aceita, digite as palavras \"sem criptografia\": ",
            "sem criptografia",
        )?)
        && (p.sim || perguntar("Digite sim para começar: ", "sim")?);
    if !aceitou {
        println!("Nada foi feito.");
        return Ok(Fim::Desistiu);
    }

    let acordado = Acordado::manter();
    if acordado.is_none() {
        println!("Aviso: não foi possível impedir o computador de dormir. Não o deixe dormir.");
    }

    println!("\nTirando a foto do disco...");
    let agora = chrono::Local::now();
    let fotos = Fotos::tirar(&com_foto)?;
    avisos_da_foto(&fotos);
    let mut abertas = fotos.abrir()?;
    let geometria = Geometria {
        tamanho_disco: d.tamanho,
        setor_logico: d.setor_logico,
        setor_fisico: d.setor_fisico,
    };
    let plano = montar(&mut origem, &g, &mut abertas, geometria)?;
    for x in &plano.particoes {
        if let Alcance::InteiraPorFalta(m) = x.alcance {
            println!(
                "Aviso: não foi possível saber o que está em uso na partição {} ({m:?}). Ela será\n\
                 copiada inteira.",
                x.particao.indice
            );
        }
    }
    println!(
        "Foto pronta. Pode continuar usando o computador.\n\
         Calculando o tamanho da imagem..."
    );
    let estimado = match estimar(&plano, &mut origem, &mut abertas, &CANCELAR) {
        Err(Erro::Cancelado) => return Ok(cancelado()),
        r => r?,
    };
    println!(
        "A imagem terá cerca de {}, no lugar de {} sem compressão.\n\
         Para cancelar, aperte Ctrl+C.\n",
        tamanho(estimado),
        tamanho(plano.tamanho_do_arquivo())
    );
    // A estimativa pode errar uns 4%, e até o dobro disso num caso raro.
    if destino.livre < estimado + estimado / 10 {
        println!(
            "Aviso: há {} livres no destino, quase o tamanho da imagem. Se não couber, o Arca\n\
             avisa e apaga o que gravou.\n",
            tamanho(destino.livre)
        );
    }

    let nome = p
        .nome
        .clone()
        .unwrap_or_else(|| agora.format("Arca %Y-%m-%d %H-%M-%S").to_string());
    let criada_em = agora.format("%Y-%m-%d %H:%M:%S %:z").to_string();
    let pedido = Pedido {
        pasta: &p.pasta,
        nome: &nome,
        modelo: &d.modelo,
        criada_em: &criada_em,
        programa: concat!("Arca ", env!("CARGO_PKG_VERSION")),
        tamanho_estimado: estimado,
    };
    let (mut copia, mut releitura) = (Barra::nova("Copiando"), None);
    let feito = criar(
        &pedido,
        &plano,
        &mut origem,
        abertas,
        &Windows as &dyn Ambiente,
        || {
            fotos.encerrar().map_err(|f| {
                Erro::Ambiente(format!(
                    "O Windows descartou a foto antes do fim da cópia ({f}). A imagem foi apagada.\n\
                     Libere espaço no disco copiado e tente de novo."
                ))
            })
        },
        &mut |etapa, a, b| match etapa {
            Etapa::Conferindo => releitura
                .get_or_insert_with(|| Barra::nova("Conferindo"))
                .atualizar(a, b),
            _ => copia.atualizar(a, b),
        },
        &CANCELAR,
    );
    let feito = match feito {
        Err(Erro::Cancelado) => return Ok(cancelado()),
        r => r?,
    };
    let fim = conferir::mostrar(&feito.laudo);
    println!("\nArquivo: {}", feito.imagem.display());
    if let Some(c) = feito.ficha.comprimida.filter(|_| feito.laudo.aprovada()) {
        println!(
            "Tamanho: {}\n\
             SHA-256: {}\n\n\
             {}",
            tamanho(c.tamanho_do_arquivo),
            c.sha256,
            match estado_do_destino {
                Ok(Some(Estado::Cifrado { ligada: true })) => {
                    "A imagem não é criptografada: quem a protege é o BitLocker do disco onde ela\n\
                     está. Se você a copiar para outro lugar, ela vai aberta."
                }
                _ => "A imagem não é criptografada: quem pegar este disco lê tudo que há nela.",
            }
        );
    }
    Ok(fim)
}

fn cancelado() -> Fim {
    println!("\nCancelado. Nenhuma imagem foi criada.");
    Fim::Desistiu
}

/// As partições com BitLocker, ou a recusa se alguma não puder ser copiada (R-4).
fn particoes_protegidas<'a>(
    origem: &mut DiscoFisico,
    g: &'a Gpt,
    volumes: &[Volume],
    disco: u32,
    estados: &Result<Estados, Falha>,
) -> Result<Vec<&'a Particao>, Mensagem> {
    let mut lista = vec![];
    for p in &g.particoes {
        let (_, cifrada) = identificar(origem, p)?;
        if let (true, Err(f)) = (cifrada, estados) {
            println!("Aviso: o Windows não respondeu sobre o BitLocker ({f}).");
        }
        let v = volume_da_particao(volumes, disco, p);
        let estado = v.and_then(|v| estados.as_ref().ok()?.de(v));
        let ntfs = v.is_some_and(|v| v.sistema == "NTFS");
        match avaliar(cifrada, estado, ntfs) {
            Ok(false) => {}
            Ok(true) => lista.push(p),
            Err(motivo) => {
                let particao = p.indice;
                return Err(Erro::NaoSuportado(Recusa::BitLocker { particao, motivo }).into());
            }
        }
    }
    Ok(lista)
}

fn avisar_sem_criptografia(protegidas: &[&Particao]) {
    let quais: Vec<_> = protegidas.iter().map(|p| p.indice.to_string()).collect();
    println!(
        "\nATENÇÃO: este disco tem BitLocker (partição {}).\n\
         1. A imagem sai SEM criptografia. Quem puser a mão no arquivo lê tudo.\n\
         2. O Windows restaurado dela volta SEM o BitLocker. Será preciso ativar de novo e\n\
            guardar a chave de recuperação nova.\n\
         O Arca não desliga nem altera o BitLocker deste disco.",
        quais.join(", ")
    );
}

/// K-4.
fn mostrar_protecao_do_destino(estado: &Result<Option<Estado>, &Falha>) {
    let texto = match estado {
        Ok(Some(Estado::Cifrado { ligada: true })) => {
            "O disco de destino está protegido pelo BitLocker. Guarde a chave de recuperação fora\n\
             dele e fora deste computador: sem ela, ninguém abre o backup."
                .to_owned()
        }
        Ok(Some(Estado::Decifrado)) => {
            "O disco de destino não tem BitLocker: quem o pegar lê o backup. No Windows Pro dá\n\
             para ativar. Guarde a chave de recuperação fora dele e fora deste computador."
                .to_owned()
        }
        Ok(e) => format!("Disco de destino: {}.", situacao(*e)),
        Err(f) => format!("Não foi possível saber se o disco de destino tem BitLocker ({f})."),
    };
    println!("\n{texto}");
}

/// B-11. Sem OneDrive, ou sem nada baixado, não diz nada.
fn mostrar_onedrive(disco: u32) {
    /// Abaixo disto, liberar espaço não muda a imagem.
    const VALE_LIBERAR: u64 = 1 << 30;
    let baixado = onedrive::baixado(disco);
    if baixado == 0 {
        return;
    }
    println!(
        "\nOneDrive: os arquivos baixados neste disco ocupam {} e vão para a imagem.",
        tamanho(baixado)
    );
    if baixado >= VALE_LIBERAR {
        println!(
            "Para deixá-los só na nuvem: espere o OneDrive terminar de sincronizar, clique com o\n\
             botão direito na pasta dele, escolha \"Liberar espaço\" e repita este comando."
        );
    }
}

fn mostrar_sobras(pasta: &Path) {
    // Se a pasta não abre, o backup vai dizer por quê.
    for (arquivo, bytes) in sobras(pasta).unwrap_or_default() {
        println!(
            "\nAviso: há um resto de backup interrompido, de {}:\n\
             {}\n\
             Não serve para restaurar. Se nenhum outro backup estiver em andamento, apague-o.",
            tamanho(bytes),
            arquivo.display()
        );
    }
}

/// Os volumes que precisam de foto. Cada um tem que ser uma partição inteira;
/// qualquer outra coisa é um arranjo que o Arca não entende.
fn volumes_com_foto<'a>(
    volumes: &'a [Volume],
    g: &Gpt,
    disco: u32,
    protegidas: &[&Particao],
) -> Result<Vec<&'a Volume>, Mensagem> {
    // Volume protegido precisa de foto mesmo sem letra: no disco, está cifrado.
    let protegido = |v: &Volume| protegidas.iter().any(|p| comeca_em(v, disco, p));
    let lista: Vec<_> = volumes
        .iter()
        .filter(|v| v.precisa_de_foto() || protegido(v))
        .collect();
    for v in &lista {
        let inteira = matches!(v.pedacos[..], [p] if p.disco == disco
            && g.particoes.iter().any(|x| x.inicio == p.inicio));
        if !inteira {
            return Err(format!(
                "O volume {} não ocupa uma partição só. O Arca não suporta volume espalhado.",
                v.caminhos.join(" ")
            )
            .into());
        }
    }
    Ok(lista)
}

fn mostrar_plano(
    d: &Disco,
    do_windows: u32,
    g: &Gpt,
    volumes: &[Volume],
    protegidas: &[&Particao],
    destino: &Volume,
) {
    println!("O que será copiado:\n\n{}", cabecalho(d, do_windows));
    if d.ligacao == Ligacao::Raid {
        println!("    Aviso: ligado em modo RAID. Se for RAID de verdade, não continue.");
    }
    let mut estimativa = 0;
    for p in &g.particoes {
        let v = volume_da_particao(volumes, d.numero, p);
        let ntfs = v.filter(|v| v.sistema == "NTFS" && v.total > 0);
        let bytes = ntfs.map_or(p.tamanho, |v| v.total - v.livre.min(v.total));
        estimativa += bytes;
        let como = match v {
            _ if protegidas.contains(&p) => "pela foto, só o que está em uso (BitLocker)",
            Some(v) if v.precisa_de_foto() => "pela foto, só o que está em uso",
            Some(v) if v.sistema == "NTFS" => "direto do disco, só o que está em uso",
            _ => "direto do disco, inteira",
        };
        let letras = v.map(|v| v.caminhos.join(" ")).unwrap_or_default();
        println!(
            "    {}. {:<14} {:>9}  {letras:<4} {como}",
            p.indice,
            tipo(p),
            tamanho(bytes)
        );
    }
    println!(
        "\nTamanho antes de comprimir: {}\n\
         Destino: {} {}, com {} livres\n\n\
         O Arca só lê o disco de origem. Os outros discos não são alterados: no destino é\n\
         criado um arquivo novo, e nada é apagado.",
        tamanho(estimativa),
        destino.caminhos.join(" "),
        destino.rotulo,
        tamanho(destino.livre)
    );
}

fn perguntar(pergunta: &str, aceite: &str) -> Result<bool, Mensagem> {
    print!("\n{pergunta}");
    let mut linha = String::new();
    io::stdout()
        .flush()
        .and_then(|()| io::stdin().read_line(&mut linha))
        .map_err(|e| format!("Não foi possível ler a resposta ({e})."))?;
    Ok(linha.trim().eq_ignore_ascii_case(aceite))
}

pub fn recusa_destino(r: RecusaDestino) -> Mensagem {
    match r {
        RecusaDestino::NaoEPasta => {
            "A pasta de destino não existe. Crie a pasta antes, ou confira a letra do disco."
        }
        RecusaDestino::Rede => {
            "O destino fica na rede. O Arca só grava em disco ligado a este computador."
        }
        RecusaDestino::Fat32 => {
            "O disco de destino usa FAT32, que não aceita arquivo de 4 GB ou mais. Use um disco\n\
             em NTFS ou exFAT. Formatar apaga tudo que há nele: copie antes o que importa."
        }
        RecusaDestino::MesmoDisco => {
            "O destino fica no mesmo disco que seria copiado. Se esse disco falhar, a imagem vai\n\
             junto. Use um disco externo."
        }
        RecusaDestino::DiscoDesconhecido(e) => {
            return format!(
                "Não foi possível saber em que disco a pasta de destino está ({e}).\n\
                 Na dúvida, o Arca não grava."
            )
            .into();
        }
    }
    .into()
}
