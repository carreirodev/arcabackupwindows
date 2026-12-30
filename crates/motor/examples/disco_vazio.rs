//! Cria um disco virtual vazio, para os testes em Windows.
//!
//!   cargo run --example disco_vazio -- ARQUIVO.vhdx TAMANHO_EM_GB SETOR

use arca_motor::vhdx::{Geometria, inicio_do_arquivo};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, caminho, gb, setor] = &a[..] else {
        panic!("uso: disco_vazio ARQUIVO.vhdx TAMANHO_EM_GB SETOR");
    };
    let geo = Geometria {
        tamanho_disco: gb.parse::<u64>().unwrap() << 30,
        setor_logico: setor.parse().unwrap(),
        setor_fisico: 4096,
    };
    std::fs::File::create_new(caminho)
        .and_then(|mut f| f.write_all(&inicio_do_arquivo(&geo, &[])))
        .unwrap();
}
