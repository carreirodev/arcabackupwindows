//! O backup inteiro sobre discos de mentira, inclusive o que dá errado.
#![allow(clippy::single_range_in_vec_init)]

mod apoio;

use apoio::*;
use arca_motor::conferencia::{Defeito, Laudo, conferir};
use arca_motor::copia::{copiar, estimar};
use arca_motor::descompactar::descompactar;
use arca_motor::erro::{CopiaGpt, DefeitoGpt, Erro, Recusa, Resultado};
use arca_motor::ficha::{Ficha, Forma};
use arca_motor::fonte::{Fonte, ler_trecho};
use arca_motor::gpt;
use arca_motor::imagem::{Ambiente, Etapa, Feito, Pedido, criar, sobras};
use arca_motor::ntfs::Motivo;
use arca_motor::plano::{Alcance, Foto, Origem, Plano, montar};
use arca_motor::protecao::Impedimento;
use arca_motor::vhdx::{Geometria, TAM_BLOCO};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

fn pedido(pasta: &Path) -> Pedido<'_> {
    Pedido {
        pasta,
        nome: "teste",
        modelo: "Disco de mentira",
        criada_em: "2026-12-30 06:00:00 -03:00",
        programa: "arca teste",
        tamanho_estimado: 0,
    }
}
const FARTO: Local = Local { livre: u64::MAX };

fn planejar(disco: &mut dyn Fonte, setor: u32, fotos: &mut [Foto]) -> Resultado<Plano> {
    let g = gpt::ler(disco, setor)?;
    let geo = Geometria {
        tamanho_disco: disco.tamanho(),
        setor_logico: setor,
        setor_fisico: 4096,
    };
    montar(disco, &g, fotos, geo)
}

fn backup(pasta: &Path, disco: &mut dyn Fonte, setor: u32) -> Resultado<Feito> {
    let plano = planejar(disco, setor, &mut [])?;
    let pedido = pedido(pasta);
    criar(
        &pedido,
        &plano,
        disco,
        vec![],
        &FARTO,
        || Ok(()),
        &mut |_, _, _| {},
        &AtomicBool::new(false),
    )
}

fn reconferir(imagem: &Path) -> Resultado<Laudo> {
    let ficha = Ficha::ler(imagem)?;
    let arquivo = FARTO.abrir_sem_cache(imagem).unwrap();
    conferir(
        arquivo,
        &ficha,
        Forma::do_nome(imagem),
        &mut |_, _| {},
        &AtomicBool::new(false),
    )
}

fn voltar_ao_vhdx(imagem: &Path, pasta: &Path) -> Resultado<(PathBuf, Laudo)> {
    descompactar(
        imagem,
        pasta,
        &FARTO,
        &mut |_, _, _| {},
        &AtomicBool::new(false),
    )
}

#[test]
fn imagem_tem_tudo_que_estava_em_uso_e_nada_do_que_estava_livre() {
    for setor in [512, 4096] {
        let usados = [100..101, 700..2000, 9000..9001, 16382..16383];
        let original = disco_de_windows(setor as usize, &usados);
        let pasta = Pasta::nova();
        let feito = backup(&pasta, &mut original.clone(), setor).unwrap();
        assert!(feito.laudo.aprovada(), "{:?}", feito.laudo);
        assert_eq!(pasta.arquivos(), ["teste.ficha.txt", "teste.vhdx.zst"]);

        let mut imagem = abrir_imagem(&feito.imagem);
        let copia = ler_trecho(&mut imagem, 0, original.len()).unwrap();
        let ntfs = INICIO_WINDOWS as usize;
        let fim_ntfs = ntfs + 64 * MB as usize;
        // GPT principal, EFI e reservada: iguais por inteiro.
        assert!(copia[MB as usize..ntfs] == original[MB as usize..ntfs]);
        let s = setor as usize;
        assert!(copia[..6 * s] == original[..6 * s]);
        // GPT de reserva.
        let n = original.len();
        assert!(copia[n - 5 * s..] == original[n - 5 * s..]);
        // Dentro do NTFS: em uso é igual, livre é zero.
        for (i, (c, o)) in copia[ntfs..fim_ntfs]
            .chunks(4096)
            .zip(original[ntfs..fim_ntfs].chunks(4096))
            .enumerate()
        {
            if o[0] == 0xDD && i != 16383 {
                assert!(c.iter().all(|b| *b == 0), "cluster livre {i} foi copiado");
            } else {
                assert!(c == o, "cluster {i} difere");
            }
        }
        // O espaço sem partição não é copiado.
        assert!(
            copia[fim_ntfs..fim_ntfs + 4 * MB as usize]
                .iter()
                .all(|b| *b == 0)
        );
    }
}

#[test]
fn o_conteudo_do_volume_vem_da_foto_e_nao_do_disco() {
    let mut disco = disco_de_windows(512, &[700..2000]);
    // A foto é de antes: outro conteúdo, e um cluster que depois foi liberado.
    let foto = ntfs_minimo(64 * MB, &[700..2000, 5000..5001], 0x44);
    let mut fotos = vec![Foto {
        inicio_particao: INICIO_WINDOWS,
        fonte: Box::new(foto),
    }];
    let plano = planejar(&mut disco, 512, &mut fotos).unwrap();
    assert_eq!(plano.particoes[2].origem, Origem::Foto(0));
    let pasta = Pasta::nova();
    let pedido = pedido(&pasta);
    let mut etapas = vec![];
    let feito = criar(
        &pedido,
        &plano,
        &mut disco,
        fotos,
        &FARTO,
        || Ok(()),
        &mut |e, a, b| {
            if etapas.last().is_none_or(|(u, _, _)| *u != e) {
                etapas.push((e, a, b));
            } else {
                *etapas.last_mut().unwrap() = (e, a, b);
            }
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(feito.laudo.aprovada());
    assert!(feito.ficha.particoes[2].copiada_da_foto);

    let mut l = abrir_imagem(&feito.imagem);
    for c in [700, 1999, 5000] {
        let v = ler_trecho(&mut l, INICIO_WINDOWS + c * 4096, 4096).unwrap();
        assert!(v.iter().all(|b| *b == 0x44), "cluster {c}");
    }
    // O progresso termina em 100% nas duas etapas.
    let t = plano.tamanho_do_arquivo();
    let c = std::fs::metadata(&feito.imagem).unwrap().len();
    assert!(c < t / 10, "{c} de {t}");
    assert_eq!(etapas, [(Etapa::Copiando, t, t), (Etapa::Conferindo, c, c)]);
}

/// Troca um bit em cada ponto; corta e estica o arquivo; tira a ficha.
fn estragar(imagem: &Path, pontos: &[usize]) {
    let bom = std::fs::read(imagem).unwrap();
    assert!(reconferir(imagem).unwrap().aprovada());
    for &p in pontos {
        let mut ruim = bom.clone();
        ruim[p] ^= 1;
        std::fs::write(imagem, &ruim).unwrap();
        assert!(!reconferir(imagem).unwrap().aprovada(), "byte {p}");
    }
    std::fs::write(imagem, &bom[..bom.len() - 1]).unwrap();
    assert!(!reconferir(imagem).unwrap().aprovada());
    std::fs::write(imagem, [&bom[..], &[0]].concat()).unwrap();
    assert!(!reconferir(imagem).unwrap().aprovada());

    // Sem ficha não há aprovação.
    std::fs::write(imagem, &bom).unwrap();
    std::fs::remove_file(Ficha::caminho(imagem)).unwrap();
    assert!(matches!(reconferir(imagem), Err(Erro::Ficha(_))));
}

#[test]
fn um_byte_alterado_em_qualquer_parte_reprova() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[700..2000]);
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let outra = Pasta::nova();
    let (vhdx, _) = voltar_ao_vhdx(&feito.imagem, &outra).unwrap();

    let tam = std::fs::metadata(&feito.imagem).unwrap().len() as usize;
    let pontos: Vec<_> = (0..200).map(|i| i * (tam - 1) / 199).collect();
    estragar(&feito.imagem, &pontos);

    let kb = 1024;
    let mb = 1024 * kb;
    let tam = std::fs::metadata(&vhdx).unwrap().len() as usize;
    let pontos = [
        0,                // assinatura do arquivo
        40 * kb,          // espaço reservado, que nenhum programa lê
        64 * kb + 9,      // cabeçalho
        193 * kb,         // tabela de regiões
        mb + 5,           // log
        2 * mb + 64 * kb, // metadados
        3 * mb + 8,       // tabela de blocos
        4 * mb + 513,     // GPT, no primeiro bloco
        tam / 2,          // meio
        tam - 1,          // último byte
    ];
    estragar(&vhdx, &pontos);
}

/// A compressão pode errar, ou a memória pode falhar, antes da soma do arquivo.
/// Aí o arquivo está intacto e mesmo assim não é o que foi lido do disco.
#[test]
fn arquivo_intacto_com_conteudo_errado_reprova() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[700..2000]);
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let mut ficha = feito.ficha;
    ficha.imagem.sha256 = "0".repeat(64);
    std::fs::write(Ficha::caminho(&feito.imagem), ficha.para_texto()).unwrap();
    let laudo = reconferir(&feito.imagem).unwrap();
    assert!(matches!(laudo.defeitos[..], [Defeito::Sha256 { .. }]));
}

#[test]
fn volta_a_ser_o_vhdx_que_foi_copiado() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[700..2000]);
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let antes = std::fs::read(&feito.imagem).unwrap();

    // Na mesma pasta, com a mesma ficha; e em outra, com uma cópia dela.
    let outra = Pasta::nova();
    for p in [&pasta, &outra] {
        let (vhdx, laudo) = voltar_ao_vhdx(&feito.imagem, p).unwrap();
        assert!(laudo.aprovada());
        assert_eq!(vhdx, p.join("teste.vhdx"));
        assert!(reconferir(&vhdx).unwrap().aprovada());
        // De novo não: já existe.
        let r = voltar_ao_vhdx(&feito.imagem, p);
        assert!(matches!(r, Err(Erro::JaExiste(_))));
    }
    assert_eq!(
        pasta.arquivos(),
        ["teste.ficha.txt", "teste.vhdx", "teste.vhdx.zst"]
    );
    assert_eq!(outra.arquivos(), ["teste.ficha.txt", "teste.vhdx"]);
    assert!(antes == std::fs::read(&feito.imagem).unwrap());
    // O que já é VHDX não tem o que descompactar.
    assert!(voltar_ao_vhdx(&outra.join("teste.vhdx"), &pasta).is_err());
}

#[test]
fn descompactar_que_nao_termina_nao_deixa_nada() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[700..2000]);
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let outra = Pasta::nova();

    for etapa in [Etapa::Descompactando, Etapa::Conferindo] {
        let cancelar = AtomicBool::new(false);
        let r = descompactar(
            &feito.imagem,
            &outra,
            &FARTO,
            &mut |e, _, _| cancelar.store(e == etapa, Ordering::Relaxed),
            &cancelar,
        );
        assert!(matches!(r, Err(Erro::Cancelado)));
        assert!(outra.arquivos().is_empty(), "{:?}", outra.arquivos());
    }

    let sem_espaco = Local {
        livre: feito.ficha.imagem.tamanho_do_arquivo,
    };
    let r = descompactar(
        &feito.imagem,
        &outra,
        &sem_espaco,
        &mut |_, _, _| {},
        &AtomicBool::new(false),
    );
    assert!(matches!(r, Err(Erro::SemEspaco { .. })));

    // Ficha de outra imagem, com o mesmo nome.
    std::fs::write(outra.join("teste.ficha.txt"), "outra").unwrap();
    let r = voltar_ao_vhdx(&feito.imagem, &outra);
    assert!(matches!(r, Err(Erro::JaExiste(_))));
    std::fs::remove_file(outra.join("teste.ficha.txt")).unwrap();

    let mut ruim = std::fs::read(&feito.imagem).unwrap();
    let meio = ruim.len() / 2;
    ruim[meio] ^= 1;
    std::fs::write(&feito.imagem, ruim).unwrap();
    let (_, laudo) = voltar_ao_vhdx(&feito.imagem, &outra).unwrap();
    assert!(!laudo.aprovada());
    assert!(outra.arquivos().is_empty(), "{:?}", outra.arquivos());
}

/// Imagens da fase 0 continuam valendo.
#[test]
fn ficha_antiga_sem_compressao_ainda_confere() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[700..2000]);
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let outra = Pasta::nova();
    let (vhdx, _) = voltar_ao_vhdx(&feito.imagem, &outra).unwrap();
    let nova = feito.ficha.para_texto();
    let ini = nova.find("[comprimida]").unwrap();
    let fim = nova.find("[[particao]]").unwrap();
    let antiga = format!("{}{}", &nova[..ini], &nova[fim..])
        .replace("versao_da_ficha = 2", "versao_da_ficha = 1");
    std::fs::write(Ficha::caminho(&vhdx), &antiga).unwrap();
    assert_eq!(Ficha::ler(&vhdx).unwrap().versao_da_ficha, 1);
    assert!(reconferir(&vhdx).unwrap().aprovada());

    // E uma ficha do futuro é recusada, em vez de lida pela metade.
    let futura = nova.replace("versao_da_ficha = 2", "versao_da_ficha = 3");
    std::fs::write(Ficha::caminho(&vhdx), futura).unwrap();
    assert!(matches!(Ficha::ler(&vhdx), Err(Erro::Ficha(_))));
}

/// Disco de destino que enche no meio.
struct Enche(usize);

impl Write for Enche {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(buf.len())
            .ok_or(io::ErrorKind::StorageFull)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn destino_que_enche_no_meio_derruba_a_copia_sem_travar() {
    let mut disco = disco_de_windows(512, &[700..9000]);
    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let cancelar = AtomicBool::new(false);
    let mut copiar = |cabe| {
        copiar(
            &plano,
            &mut disco,
            &mut [],
            &mut Enche(cabe),
            &mut |_, _| {},
            &cancelar,
        )
    };
    let tamanho = copiar(usize::MAX).unwrap().gravada.tamanho as usize;
    // Cada imagem sorteia os próprios identificadores, e eles não comprimem
    // sempre igual: o tamanho varia uns poucos bytes de uma cópia para outra.
    let variacao = 64;
    assert!(copiar(tamanho + variacao).is_ok());
    for cabe in [0, 100, tamanho / 2, tamanho - variacao] {
        let Err(Erro::Gravacao(e)) = copiar(cabe) else {
            panic!("coube em {cabe} de {tamanho}")
        };
        assert_eq!(e.kind(), io::ErrorKind::StorageFull);
    }
}

#[test]
fn a_estimativa_acerta_o_tamanho() {
    let mut disco = disco_de_windows(512, &[700..9000]);
    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let nunca = AtomicBool::new(false);
    let estimado = estimar(&plano, &mut disco, &mut [], &nunca).unwrap();
    let pasta = Pasta::nova();
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let real = std::fs::metadata(&feito.imagem).unwrap().len();
    // Disco pequeno: todos os blocos entram na amostra, e só falta o começo do
    // arquivo e o índice.
    assert!(
        (estimado..estimado + 4096).contains(&real),
        "{estimado} {real}"
    );
}

/// Disco com um setor que não pode ser lido.
struct ComDefeito {
    dados: Vec<u8>,
    setor_ruim: u64,
}

impl Fonte for ComDefeito {
    fn tamanho(&self) -> u64 {
        self.dados.tamanho()
    }
    fn ler_em(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<()> {
        if (pos..pos + buf.len() as u64).contains(&self.setor_ruim) {
            return Err(io::Error::other("setor ruim"));
        }
        self.dados.ler_em(pos, buf)
    }
}

#[test]
fn setor_ruim_em_area_livre_nao_atrapalha_e_em_area_usada_derruba() {
    let usados = [1000..1001, 1010..1011];
    let em = |cluster: u64| INICIO_WINDOWS + cluster * 4096;

    let pasta = Pasta::nova();
    let mut disco = ComDefeito {
        dados: disco_de_windows(512, &usados),
        setor_ruim: em(1005),
    };
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    assert!(feito.laudo.aprovada());
    let mut l = abrir_imagem(&feito.imagem);
    assert_eq!(ler_trecho(&mut l, em(1010), 1).unwrap(), [0x33]);

    let pasta = Pasta::nova();
    disco.setor_ruim = em(1010);
    let erro = backup(&pasta, &mut disco, 512).unwrap_err();
    assert!(matches!(erro, Erro::Leitura { .. }), "{erro}");
    assert!(pasta.arquivos().is_empty(), "{:?}", pasta.arquivos());
}

#[test]
fn cancelar_nao_deixa_nada_para_tras() {
    // Uma vez durante a cópia, outra durante a conferência.
    for etapa in [Etapa::Copiando, Etapa::Conferindo] {
        let pasta = Pasta::nova();
        let mut disco = disco_de_windows(512, &[700..9000]);
        let plano = planejar(&mut disco, 512, &mut []).unwrap();
        let pedido = pedido(&pasta);
        let cancelar = AtomicBool::new(false);
        let r = criar(
            &pedido,
            &plano,
            &mut disco,
            vec![],
            &FARTO,
            || Ok(()),
            &mut |e, _, _| cancelar.store(e == etapa, Ordering::Relaxed),
            &cancelar,
        );
        assert!(matches!(r, Err(Erro::Cancelado)));
        assert!(pasta.arquivos().is_empty(), "{:?}", pasta.arquivos());
    }
}

#[test]
fn foto_perdida_durante_a_copia_descarta_a_imagem() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[]);
    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let pedido = pedido(&pasta);
    let r = criar(
        &pedido,
        &plano,
        &mut disco,
        vec![],
        &FARTO,
        || Err(Erro::Ambiente("a foto sumiu".into())),
        &mut |_, _, _| {},
        &AtomicBool::new(false),
    );
    assert!(matches!(r, Err(Erro::Ambiente(_))));
    assert!(pasta.arquivos().is_empty());
}

#[test]
fn nunca_substitui_e_confere_o_espaco_antes_de_gravar() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[]);
    for nome in [
        "teste.vhdx.zst",
        "teste.vhdx",
        "teste.ficha.txt",
        "teste.vhdx.zst.parcial",
    ] {
        let c = pasta.join(nome);
        std::fs::write(&c, b"antigo").unwrap();
        let r = backup(&pasta, &mut disco, 512);
        assert!(matches!(r, Err(Erro::JaExiste(_))), "{nome}");
        assert_eq!(std::fs::read(&c).unwrap(), b"antigo");
        assert_eq!(pasta.arquivos(), [nome]);
        std::fs::remove_file(c).unwrap();
    }

    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let mut pedido = pedido(&pasta);
    pedido.tamanho_estimado = 1 << 30;
    let r = criar(
        &pedido,
        &plano,
        &mut disco,
        vec![],
        &Local { livre: 1 << 30 },
        || Ok(()),
        &mut |_, _, _| {},
        &AtomicBool::new(false),
    );
    assert!(matches!(r, Err(Erro::SemEspaco { .. })));
    assert!(pasta.arquivos().is_empty());
}

#[test]
fn mapa_ilegivel_copia_a_particao_inteira_e_avisa() {
    let mut disco = disco_de_windows(512, &[]);
    // Estraga o registro 6 da MFT, que descreve o $Bitmap.
    disco[(INICIO_WINDOWS + 4 * 4096 + 6 * 1024) as usize] = b'X';
    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let p = &plano.particoes[2];
    assert_eq!(p.alcance, Alcance::InteiraPorFalta(Motivo::RegistroDaMft));
    assert_eq!(p.bytes, p.particao.tamanho);

    // Mapa que diz que a própria MFT está livre.
    let mut disco = disco_de_windows(512, &[]);
    disco[(INICIO_WINDOWS + 40 * 4096) as usize] = 0;
    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    assert_eq!(
        plano.particoes[2].alcance,
        Alcance::InteiraPorFalta(Motivo::MapaIncoerente)
    );
}

#[test]
fn so_copia_blocos_necessarios() {
    let mut disco = disco_de_windows(512, &[]);
    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let esperado = plano.geometria.tamanho_do_inicio() + plano.blocos.len() as u64 * TAM_BLOCO;
    assert_eq!(plano.tamanho_do_arquivo(), esperado);
    assert!(plano.blocos.len() < 8, "{:?}", plano.blocos);
}

fn recusa(mut disco: Vec<u8>, setor: u32) -> Erro {
    planejar(&mut disco, setor, &mut []).unwrap_err()
}

#[test]
fn discos_fora_do_suportado_sao_recusados() {
    let vazio = vec![0u8; 8 << 20];
    assert!(matches!(
        recusa(vazio, 512),
        Erro::NaoSuportado(Recusa::SemGpt)
    ));

    let com_tipo = |guid: &str| {
        disco(
            512,
            &[parte(guid.parse().unwrap(), "x", vec![0; MB as usize])],
            0,
        )
    };
    for guid in [
        "5808c8aa-7e8f-42e0-85d2-e1e90434cfb3",
        "af9b60a0-1431-4f62-bc68-3311714a69ad",
    ] {
        assert!(matches!(
            recusa(com_tipo(guid), 512),
            Erro::NaoSuportado(Recusa::DiscoDinamico)
        ));
    }
    assert!(matches!(
        recusa(com_tipo("e75caf8f-f680-4cee-afa3-b001e56efc2d"), 512),
        Erro::NaoSuportado(Recusa::StorageSpaces)
    ));
}

/// Um disco em que a partição do Windows está cifrada: tudo nela é 0xEE, menos
/// a assinatura do BitLocker.
fn disco_cifrado() -> Vec<u8> {
    let mut d = disco_de_windows(512, &[]);
    let ini = INICIO_WINDOWS as usize;
    d[ini..ini + 64 * MB as usize].fill(0xEE);
    d[ini + 3..ini + 11].copy_from_slice(b"-FVE-FS-");
    d
}

fn foto_do_windows(volume: Vec<u8>) -> [Foto; 1] {
    [Foto {
        inicio_particao: INICIO_WINDOWS,
        fonte: Box::new(volume),
    }]
}

/// K-2, K-5 e K-6.
#[test]
fn bitlocker_vem_todo_da_foto_e_sai_decifrado() {
    // Num, o mapa diz o que está em uso; no outro, o mapa não abre e a partição
    // é copiada inteira. Nenhum pode tocar no que está cifrado no disco.
    let bom = ntfs_minimo(64 * MB, &[1000..1002], 0x44);
    let mut sem_mapa = bom.clone();
    sem_mapa[4 * 4096 + 6 * 1024] = b'X';
    for (volume, alcance) in [
        (bom, Alcance::EmUso),
        (sem_mapa, Alcance::InteiraPorFalta(Motivo::RegistroDaMft)),
    ] {
        let mut disco = disco_cifrado();
        let mut fotos = foto_do_windows(volume.clone());
        let plano = planejar(&mut disco, 512, &mut fotos).unwrap();
        assert!(plano.particoes[2].protegida);
        assert_eq!(plano.particoes[2].alcance, alcance);
        assert_eq!(plano.particoes.iter().filter(|p| p.protegida).count(), 1);
        let pasta = Pasta::nova();
        let feito = criar(
            &pedido(&pasta),
            &plano,
            &mut disco,
            fotos.into(),
            &FARTO,
            || Ok(()),
            &mut |_, _, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(feito.laudo.aprovada());
        assert!(feito.ficha.disco.origem_protegida);

        let mut l = abrir_imagem(&feito.imagem);
        let copia = ler_trecho(&mut l, INICIO_WINDOWS, 64 << 20).unwrap();
        assert!(!copia.contains(&0xEE), "veio dado cifrado do disco");
        assert!(copia[..512] == volume[..512]);
        assert!(copia[1000 * 4096..1002 * 4096].iter().all(|b| *b == 0x44));
    }
}

#[test]
fn bitlocker_sem_foto_decifrada_e_recusado() {
    let recusado = |fotos: &mut [Foto]| {
        let r = planejar(&mut disco_cifrado(), 512, fotos);
        assert!(matches!(
            r,
            Err(Erro::NaoSuportado(Recusa::BitLocker {
                particao: 3,
                motivo: Impedimento::SemFoto
            }))
        ));
    };
    recusado(&mut []);
    // Uma foto que continua cifrada não serve.
    let mut cifrada = ntfs_minimo(64 * MB, &[], 0x44);
    cifrada[3..11].copy_from_slice(b"-FVE-FS-");
    recusado(&mut foto_do_windows(cifrada));
    recusado(&mut foto_do_windows(vec![0; 64 << 20]));
}

#[test]
fn tabela_com_defeito_e_recusada() {
    let bom = disco_de_windows(512, &[]);
    let fim = bom.len();
    let casos = [
        (512, CopiaGpt::Principal, DefeitoGpt::Assinatura),
        (512 + 60, CopiaGpt::Principal, DefeitoGpt::CrcDoCabecalho),
        (1024 + 5, CopiaGpt::Principal, DefeitoGpt::CrcDasEntradas),
        (fim - 512, CopiaGpt::Reserva, DefeitoGpt::Assinatura),
        (
            fim - 512 + 60,
            CopiaGpt::Reserva,
            DefeitoGpt::CrcDoCabecalho,
        ),
        (
            fim - 33 * 512,
            CopiaGpt::Reserva,
            DefeitoGpt::CrcDasEntradas,
        ),
    ];
    for (byte, copia, defeito) in casos {
        let mut d = bom.clone();
        d[byte] ^= 1;
        match recusa(d, 512) {
            Erro::Gpt {
                copia: c,
                defeito: x,
            } => assert_eq!((c, x), (copia, defeito)),
            e => panic!("byte {byte}: {e}"),
        }
    }
}

#[test]
fn acha_o_que_sobrou_de_um_backup_interrompido() {
    let pasta = Pasta::nova();
    assert!(sobras(&pasta).unwrap().is_empty());
    for (nome, tam) in [
        ("b.vhdx.zst.parcial", 7),
        ("a.vhdx.parcial", 3),
        ("boa.vhdx.zst", 1),
        ("boa.ficha.txt", 1),
        ("outro.parcial", 1),
        ("ruim.vhdx.zst.reprovada", 1),
    ] {
        std::fs::write(pasta.join(nome), vec![0; tam]).unwrap();
    }
    let esperado = [
        (pasta.join("a.vhdx.parcial"), 3),
        (pasta.join("b.vhdx.zst.parcial"), 7),
    ];
    assert_eq!(sobras(&pasta).unwrap(), esperado);
}
