//! Confere o motor contra programas feitos por outras pessoas: `mkntfs`,
//! `sgdisk`, `qemu-img`, `zstd` e as ferramentas do ntfs-3g. Se o Arca errar a leitura
//! de um formato do mesmo jeito nos dois sentidos, só um teste assim percebe.
//!
//! Precisa de: apt install ntfs-3g gdisk qemu-utils zstd
#![cfg(target_os = "linux")]

mod apoio;

use apoio::*;
use arca_motor::fonte::{Fonte, ler_trecho};
use arca_motor::gpt;
use arca_motor::imagem::{Pedido, criar};
use arca_motor::plano::{Alcance, montar};
use arca_motor::vhdx::Geometria;
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;

fn rodar<S: AsRef<OsStr>>(programa: &str, args: &[S]) -> Vec<u8> {
    let s = Command::new(programa)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("{programa} não rodou ({e}); veja o topo deste arquivo"));
    assert!(
        s.status.success(),
        "{programa}: {}{}",
        String::from_utf8_lossy(&s.stdout),
        String::from_utf8_lossy(&s.stderr)
    );
    s.stdout
}

fn texto(c: &Path) -> &str {
    c.to_str().unwrap()
}

/// Conteúdo previsível e diferente para cada arquivo.
fn conteudo(n: usize) -> Vec<u8> {
    let tam = [0, 1, 700, 4096, 70_000, 1_500_000][n % 6] + n;
    let mut x = n as u32 + 1;
    (0..tam)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

const ARQUIVOS: usize = 60;

fn volume_ntfs(pasta: &Path, setor: u32, cluster: u32) -> Vec<u8> {
    let vol = pasta.join("volume.img");
    let tam = 96 * MB;
    std::fs::File::create(&vol).unwrap().set_len(tam).unwrap();
    rodar(
        "mkntfs",
        &[
            "-F",
            "-Q",
            "-q",
            "-s",
            &setor.to_string(),
            "-c",
            &cluster.to_string(),
            "-p",
            &(MB / u64::from(setor)).to_string(),
            "-H",
            "255",
            "-S",
            "63",
            texto(&vol),
        ],
    );
    let origem = pasta.join("entrada");
    for n in 0..ARQUIVOS {
        std::fs::write(&origem, conteudo(n)).unwrap();
        rodar(
            "ntfscp",
            &["-f", "-q", texto(&vol), texto(&origem), &format!("arq{n}")],
        );
    }
    std::fs::read(&vol).unwrap()
}

/// Clusters livres segundo o `ntfsinfo`.
fn livres(vol: &Path) -> u64 {
    let s = String::from_utf8(rodar("ntfsinfo", &["-f", "-m", texto(vol)])).unwrap();
    let linha = s.lines().find(|l| l.contains("Free Clusters")).unwrap();
    let valor = linha.split(':').nth(1).unwrap();
    valor.split_whitespace().next().unwrap().parse().unwrap()
}

fn caso(setor: u32, cluster: u32) {
    let pasta = Pasta::nova();
    let volume = volume_ntfs(&pasta, setor, cluster);
    let mut d = disco(
        setor as usize,
        &[
            // A partição tem 2 MB a mais que o volume de dentro dela.
            parte(gpt::TIPO_DADOS, "Windows", {
                let mut v = volume.clone();
                v.extend(vec![0xAB; 2 * MB as usize]);
                v
            }),
            parte(gpt::TIPO_EFI, "EFI", vec![0x5A; 4 * MB as usize]),
        ],
        MB,
    );
    let geo = Geometria {
        tamanho_disco: d.tamanho(),
        setor_logico: setor,
        setor_fisico: 4096,
    };
    let g = gpt::ler(&mut d, setor).unwrap();
    let plano = montar(&mut d, &g, &mut [], geo).unwrap();
    let p = &plano.particoes[0];
    assert_eq!(p.alcance, Alcance::EmUso);

    // O total em uso bate com o de outra ferramenta. Além dos clusters, vai a
    // cópia de reserva do setor de boot, no fim.
    let em_uso = volume.len() as u64 / u64::from(cluster) - livres(&pasta.join("volume.img"));
    let c = u64::from(cluster);
    assert!(
        (em_uso.saturating_sub(1) * c..=(em_uso + 1) * c).contains(&p.bytes),
        "Arca: {} bytes; ntfsinfo: {em_uso} clusters",
        p.bytes
    );

    let feito = criar(
        &Pedido {
            pasta: &pasta,
            nome: "externo",
            modelo: "x",
            criada_em: "x",
            programa: "x",
            tamanho_estimado: 0,
        },
        &plano,
        &mut d,
        vec![],
        &Local { livre: u64::MAX },
        || Ok(()),
        &mut |_, _, _| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(feito.laudo.aprovada(), "{:?}", feito.laudo);

    // Quem descomprime é o `zstd`, e não o Arca. Os dois SHA-256 da ficha são os
    // dos arquivos, calculados por outro programa.
    let vhdx = pasta.join("por-fora.vhdx");
    rodar("zstd", &["-t", "-q", texto(&feito.imagem)]);
    rodar(
        "zstd",
        &["-d", "-q", texto(&feito.imagem), "-o", texto(&vhdx)],
    );
    let ficha = &feito.ficha;
    let comprimida = ficha.comprimida.as_ref().unwrap();
    for (arquivo, sha256) in [
        (&feito.imagem, &comprimida.sha256),
        (&vhdx, &ficha.imagem.sha256),
    ] {
        let s = String::from_utf8(rodar("sha256sum", &[texto(arquivo)])).unwrap();
        assert!(s.starts_with(sha256));
    }

    let copia = if setor == 512 {
        // O qemu aceita o arquivo e vê o mesmo disco.
        rodar("qemu-img", &["check", "-f", "vhdx", texto(&vhdx)]);
        let bruto = pasta.join("bruto.img");
        let args = ["convert", "-f", "vhdx", "-O", "raw"];
        rodar(
            "qemu-img",
            &[&args[..], &[texto(&vhdx), texto(&bruto)]].concat(),
        );
        let s = String::from_utf8(rodar("sgdisk", &["-v", texto(&bruto)])).unwrap();
        assert!(s.contains("No problems found"), "{s}");
        std::fs::read(&bruto).unwrap()
    } else {
        // O qemu não abre VHDX com setor de 4096. Quem confere esse caso por
        // fora é o próprio Windows, em `testes/prova-windows.ps1`.
        ler_trecho(&mut abrir_imagem(&feito.imagem), 0, d.len()).unwrap()
    };
    assert_eq!(copia.len(), d.len());

    // O volume que saiu da imagem abre no ntfs-3g, com todos os arquivos.
    let ini = MB as usize;
    let vol = pasta.join("volta.img");
    std::fs::write(&vol, &copia[ini..ini + volume.len()]).unwrap();
    rodar("ntfsfix", &["-n", texto(&vol)]);
    for n in 0..ARQUIVOS {
        let lido = rodar("ntfscat", &["-f", texto(&vol), &format!("arq{n}")]);
        assert!(lido == conteudo(n), "arq{n} difere");
    }
    // E a cópia de reserva do setor de boot veio junto.
    let s = setor as usize;
    assert!(copia[ini + volume.len() - s..][..s] == volume[volume.len() - s..]);
}

#[test]
fn setor_512_cluster_4096() {
    caso(512, 4096);
}

#[test]
fn setor_512_cluster_512() {
    caso(512, 512);
}

#[test]
fn setor_512_cluster_64k() {
    caso(512, 65536);
}

#[test]
fn setor_4096_cluster_4096() {
    caso(4096, 4096);
}
