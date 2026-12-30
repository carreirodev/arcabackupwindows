//! O backup inteiro sobre discos de mentira, inclusive o que dá errado.
#![allow(clippy::single_range_in_vec_init)]

mod apoio;

use apoio::*;
use arca_motor::conferencia::{Defeito, Laudo, conferir};
use arca_motor::erro::{CopiaGpt, DefeitoGpt, Erro, Recusa, Resultado};
use arca_motor::ficha::Ficha;
use arca_motor::fonte::{Fonte, ler_trecho};
use arca_motor::gpt;
use arca_motor::imagem::{Ambiente, Etapa, Feito, Pedido, criar};
use arca_motor::ntfs::Motivo;
use arca_motor::plano::{Alcance, Foto, Origem, Plano, montar};
use arca_motor::vhdx::{Geometria, Leitor, TAM_BLOCO};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

fn pedido(pasta: &Path) -> Pedido<'_> {
    Pedido {
        pasta,
        nome: "teste",
        modelo: "Disco de mentira",
        criada_em: "2026-12-30 06:00:00 -03:00",
        programa: "arca teste",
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
    conferir(arquivo, &ficha, &mut |_, _| {}, &AtomicBool::new(false))
}

#[test]
fn imagem_tem_tudo_que_estava_em_uso_e_nada_do_que_estava_livre() {
    for setor in [512, 4096] {
        let usados = [100..101, 700..2000, 9000..9001, 16382..16383];
        let original = disco_de_windows(setor as usize, &usados);
        let pasta = Pasta::nova();
        let feito = backup(&pasta, &mut original.clone(), setor).unwrap();
        assert!(feito.laudo.aprovada(), "{:?}", feito.laudo);
        assert_eq!(pasta.arquivos(), ["teste.ficha.txt", "teste.vhdx"]);

        let arquivo = FARTO.abrir_sem_cache(&feito.imagem).unwrap();
        let mut imagem = Leitor::abrir(arquivo).unwrap();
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

    let mut l = Leitor::abrir(FARTO.abrir_sem_cache(&feito.imagem).unwrap()).unwrap();
    for c in [700, 1999, 5000] {
        let v = ler_trecho(&mut l, INICIO_WINDOWS + c * 4096, 4096).unwrap();
        assert!(v.iter().all(|b| *b == 0x44), "cluster {c}");
    }
    // O progresso termina em 100% nas duas etapas.
    let t = plano.tamanho_do_arquivo();
    assert_eq!(etapas, [(Etapa::Copiando, t, t), (Etapa::Conferindo, t, t)]);
}

#[test]
fn um_byte_alterado_em_qualquer_parte_reprova() {
    let pasta = Pasta::nova();
    let mut disco = disco_de_windows(512, &[700..2000]);
    let feito = backup(&pasta, &mut disco, 512).unwrap();
    let bom = std::fs::read(&feito.imagem).unwrap();
    assert!(reconferir(&feito.imagem).unwrap().aprovada());

    let kb = 1024;
    let mb = 1024 * kb;
    let pontos = [
        0,                // assinatura do arquivo
        40 * kb,          // espaço reservado, que nenhum programa lê
        64 * kb + 9,      // cabeçalho
        193 * kb,         // tabela de regiões
        mb + 5,           // log
        2 * mb + 64 * kb, // metadados
        3 * mb + 8,       // tabela de blocos
        4 * mb + 513,     // GPT, no primeiro bloco
        bom.len() / 2,    // meio
        bom.len() - 1,    // último byte
    ];
    for p in pontos {
        let mut ruim = bom.clone();
        ruim[p] ^= 1;
        std::fs::write(&feito.imagem, &ruim).unwrap();
        let laudo = reconferir(&feito.imagem).unwrap();
        assert!(
            laudo
                .defeitos
                .iter()
                .any(|d| matches!(d, Defeito::Sha256 { .. })),
            "byte {p}: {laudo:?}"
        );
    }

    // Arquivo cortado e arquivo com sobra.
    std::fs::write(&feito.imagem, &bom[..bom.len() - 1]).unwrap();
    assert!(!reconferir(&feito.imagem).unwrap().aprovada());
    std::fs::write(&feito.imagem, [&bom[..], &[0]].concat()).unwrap();
    assert!(!reconferir(&feito.imagem).unwrap().aprovada());

    // Sem ficha não há aprovação.
    std::fs::write(&feito.imagem, &bom).unwrap();
    std::fs::remove_file(Ficha::caminho(&feito.imagem)).unwrap();
    assert!(matches!(reconferir(&feito.imagem), Err(Erro::Ficha(_))));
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
    let mut l = Leitor::abrir(FARTO.abrir_sem_cache(&feito.imagem).unwrap()).unwrap();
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
    for nome in ["teste.vhdx", "teste.ficha.txt", "teste.vhdx.parcial"] {
        let c = pasta.join(nome);
        std::fs::write(&c, b"antigo").unwrap();
        let r = backup(&pasta, &mut disco, 512);
        assert!(matches!(r, Err(Erro::JaExiste(_))), "{nome}");
        assert_eq!(std::fs::read(&c).unwrap(), b"antigo");
        assert_eq!(pasta.arquivos(), [nome]);
        std::fs::remove_file(c).unwrap();
    }

    let plano = planejar(&mut disco, 512, &mut []).unwrap();
    let pedido = pedido(&pasta);
    let r = criar(
        &pedido,
        &plano,
        &mut disco,
        vec![],
        &Local {
            livre: plano.tamanho_do_arquivo(),
        },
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

    let mut cifrado = disco_de_windows(512, &[]);
    let boot = INICIO_WINDOWS as usize + 3;
    cifrado[boot..boot + 8].copy_from_slice(b"-FVE-FS-");
    assert!(matches!(
        recusa(cifrado, 512),
        Erro::NaoSuportado(Recusa::BitLocker { particao: 3 })
    ));
}

#[test]
fn bitlocker_e_recusado_mesmo_quando_ha_foto_legivel() {
    let mut cifrado = disco_de_windows(512, &[]);
    let boot = INICIO_WINDOWS as usize + 3;
    cifrado[boot..boot + 8].copy_from_slice(b"-FVE-FS-");
    let mut fotos = [Foto {
        inicio_particao: INICIO_WINDOWS,
        fonte: Box::new(ntfs_minimo(64 * MB, &[], 0x44)),
    }];
    assert!(matches!(
        planejar(&mut cifrado, 512, &mut fotos),
        Err(Erro::NaoSuportado(Recusa::BitLocker { .. }))
    ));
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
