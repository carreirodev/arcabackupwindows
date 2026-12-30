use crate::argumentos::PedidoDeBackup;
use crate::discos::{avisos_da_foto, cabecalho, tipo, volume_da_particao};
use crate::texto::{Barra, tamanho};
use crate::{CANCELAR, Fim, Mensagem, conferir};
use arca_motor::Erro;
use arca_motor::copia::estimar;
use arca_motor::gpt::{self, Gpt};
use arca_motor::imagem::{Ambiente, Etapa, Pedido, criar};
use arca_motor::plano::{Alcance, montar, recusar_bitlocker};
use arca_motor::vhdx::Geometria;
use arca_windows::ambiente::Windows;
use arca_windows::disco::{self, Disco, DiscoFisico, Ligacao};
use arca_windows::energia::Acordado;
use arca_windows::volume::{self, RecusaDestino, Volume};
use arca_windows::vss::Fotos;
use std::io::{self, Write};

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
        let r = arca_motor::erro::Recusa::StorageSpaces;
        return Err(Erro::NaoSuportado(r).into());
    }
    let mut origem = DiscoFisico::abrir(&d)?;
    let g = gpt::ler(&mut origem, d.setor_logico)?;
    recusar_bitlocker(&mut origem, &g)?;
    let com_foto = volumes_com_foto(&volumes, &g, numero)?;
    let destino = volume::conferir_destino(&p.pasta, Some(numero)).map_err(recusa_destino)?;

    mostrar_plano(&d, do_windows, &g, &volumes, &destino);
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
    if !p.sim && !confirmar()? {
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
             A imagem não é criptografada: quem pegar este disco lê tudo que há nela.",
            tamanho(c.tamanho_do_arquivo),
            c.sha256
        );
    }
    Ok(fim)
}

fn cancelado() -> Fim {
    println!("\nCancelado. Nenhuma imagem foi criada.");
    Fim::Desistiu
}

/// Os volumes que precisam de foto. Cada um tem que ser uma partição inteira;
/// qualquer outra coisa é um arranjo que o Arca não entende.
fn volumes_com_foto<'a>(
    volumes: &'a [Volume],
    g: &Gpt,
    disco: u32,
) -> Result<Vec<&'a Volume>, Mensagem> {
    let lista: Vec<_> = volumes.iter().filter(|v| v.precisa_de_foto()).collect();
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

fn mostrar_plano(d: &Disco, do_windows: u32, g: &Gpt, volumes: &[Volume], destino: &Volume) {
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

fn confirmar() -> Result<bool, Mensagem> {
    print!("\nDigite sim para começar: ");
    let mut linha = String::new();
    io::stdout()
        .flush()
        .and_then(|()| io::stdin().read_line(&mut linha))
        .map_err(|e| format!("Não foi possível ler a resposta ({e})."))?;
    Ok(linha.trim().eq_ignore_ascii_case("sim"))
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
