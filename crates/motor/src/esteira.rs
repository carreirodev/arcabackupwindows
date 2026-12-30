//! Trabalho pesado em vários núcleos, com as saídas na mesma ordem das entradas.
//!
//! Cada trabalhador tem a própria fila de entrada e de saída. As duas pontas
//! passam por eles em rodízio, e por isso a ordem se mantém sem numerar nada.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::Scope;

/// Trabalhos esperando em cada fila, para ninguém ficar parado à toa.
const FILA: usize = 2;

pub struct Entrada<E> {
    filas: Vec<SyncSender<E>>,
    vez: usize,
}

pub struct Saida<S> {
    filas: Vec<Receiver<S>>,
    vez: usize,
}

/// Metade dos núcleos: o computador continua em uso durante a cópia.
pub fn trabalhadores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 8))
}

/// Põe cada função da lista para trabalhar na sua própria linha.
pub fn montar<'e, E, S, F>(
    escopo: &'e Scope<'e, '_>,
    trabalhadores: Vec<F>,
) -> (Entrada<E>, Saida<S>)
where
    E: Send + 'e,
    S: Send + 'e,
    F: FnMut(E) -> S + Send + 'e,
{
    assert!(!trabalhadores.is_empty());
    let (mut entradas, mut saidas) = (vec![], vec![]);
    for mut fazer in trabalhadores {
        let (entrada, a_fazer) = sync_channel::<E>(FILA);
        let (feitos, saida) = sync_channel::<S>(FILA);
        entradas.push(entrada);
        saidas.push(saida);
        escopo.spawn(move || {
            for e in a_fazer {
                // Só falha se quem recebe já desistiu.
                if feitos.send(fazer(e)).is_err() {
                    break;
                }
            }
        });
    }
    let entrada = Entrada {
        filas: entradas,
        vez: 0,
    };
    let saida = Saida {
        filas: saidas,
        vez: 0,
    };
    (entrada, saida)
}

impl<E> Entrada<E> {
    /// `false` se o trabalho parou e não adianta mandar mais.
    #[must_use]
    pub fn enviar(&mut self, e: E) -> bool {
        let fila = &self.filas[self.vez];
        self.vez = (self.vez + 1) % self.filas.len();
        fila.send(e).is_ok()
    }
}

impl<S> Saida<S> {
    /// `None` se não vem mais nada. Isso também acontece quando algo deu errado
    /// do outro lado: quem recebe tem que saber quantas saídas esperar.
    pub fn receber(&mut self) -> Option<S> {
        let fila = &self.filas[self.vez];
        self.vez = (self.vez + 1) % self.filas.len();
        fila.recv().ok()
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_ordem_se_mantem_mesmo_com_trabalhos_desiguais() {
        for n in [1, 3, 8] {
            let fazer = |i: u64| {
                std::thread::sleep(Duration::from_micros(i * 37 % 300));
                i * 2
            };
            let recebidos: Vec<u64> = std::thread::scope(|escopo| {
                let (mut entrada, mut saida) = montar(escopo, vec![fazer; n]);
                escopo.spawn(move || {
                    for i in 0..500 {
                        assert!(entrada.enviar(i));
                    }
                });
                std::iter::from_fn(|| saida.receber()).collect()
            });
            assert_eq!(recebidos, (0..500).map(|i| i * 2).collect::<Vec<_>>());
        }
    }

    #[test]
    fn quem_envia_percebe_que_ninguem_recebe_mais() {
        std::thread::scope(|escopo| {
            let (mut entrada, saida) = montar(escopo, vec![|i: u32| i; 2]);
            drop(saida);
            assert!((0..100).any(|i| !entrada.enviar(i)));
        });
    }
}
