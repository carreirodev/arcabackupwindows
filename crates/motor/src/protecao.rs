//! Partições com BitLocker: quando dá para copiar (K-2, K-5 e R-4).
//!
//! Quem diz se uma partição está cifrada é o setor de boot, lido direto do
//! disco. O Windows diz em que estado ela está. Se os dois não combinam, o Arca
//! não copia.

/// O que o Windows diz sobre a criptografia de um volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Estado {
    /// Sem BitLocker.
    Decifrado,
    /// Cifrado e destravado. `ligada` é falso com a proteção suspensa ou à
    /// espera de ativação: a chave fica no próprio disco.
    Cifrado {
        ligada: bool,
    },
    /// Cifrando ou decifrando, mesmo que em pausa.
    EmAndamento,
    Travado,
    Desconhecido,
}

impl Estado {
    /// A partir de `ConversionStatus` e `ProtectionStatus`, da classe
    /// `Win32_EncryptableVolume` do Windows.
    pub fn do_windows(conversao: Option<u32>, protecao: Option<u32>) -> Self {
        match (conversao, protecao) {
            // "Não dá para saber": pela documentação, é o volume travado.
            (_, Some(2)) => Self::Travado,
            (Some(0), Some(0)) => Self::Decifrado,
            (Some(1), Some(p @ 0..=1)) => Self::Cifrado { ligada: p == 1 },
            (Some(2..=5), _) => Self::EmAndamento,
            _ => Self::Desconhecido,
        }
    }
}

/// Por que uma partição com BitLocker fica de fora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Impedimento {
    Travada,
    EmAndamento,
    /// O Windows não disse o estado, ou disse o contrário do que está no disco.
    SemEstado,
    /// Só a foto entrega o conteúdo decifrado, e só há foto de NTFS.
    SemFoto,
}

/// O setor de boot é de um volume cifrado pelo BitLocker?
pub fn no_setor(boot: &[u8]) -> bool {
    /// 4967d63b-2e29-4ad8-8399-f6a339e3d001, que identifica o BitLocker.
    const GUID: [u8; 16] = [
        0x3B, 0xD6, 0x67, 0x49, 0x29, 0x2E, 0xD8, 0x4A, 0x83, 0x99, 0xF6, 0xA3, 0x39, 0xE3, 0xD0,
        0x01,
    ];
    // O BitLocker To Go se disfarça de FAT; o que o entrega é o identificador.
    boot.get(3..11) == Some(b"-FVE-FS-") || boot.get(424..440) == Some(&GUID)
}

/// Se a partição é protegida, contanto que dê para copiar.
pub fn avaliar(
    cifrada_no_disco: bool,
    estado: Option<Estado>,
    ntfs: bool,
) -> Result<bool, Impedimento> {
    match (cifrada_no_disco, estado) {
        (_, Some(Estado::Travado)) => Err(Impedimento::Travada),
        (_, Some(Estado::EmAndamento)) => Err(Impedimento::EmAndamento),
        (false, None | Some(Estado::Decifrado | Estado::Desconhecido)) => Ok(false),
        (true, Some(Estado::Cifrado { .. })) if ntfs => Ok(true),
        (true, Some(Estado::Cifrado { .. })) => Err(Impedimento::SemFoto),
        (true, None | Some(Estado::Decifrado | Estado::Desconhecido))
        | (false, Some(Estado::Cifrado { .. })) => Err(Impedimento::SemEstado),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn codigos_do_windows() {
        for (conversao, protecao, estado) in [
            (Some(0), Some(0), Estado::Decifrado),
            (Some(1), Some(1), Estado::Cifrado { ligada: true }),
            (Some(1), Some(0), Estado::Cifrado { ligada: false }),
            (Some(2), Some(0), Estado::EmAndamento),
            (Some(3), Some(0), Estado::EmAndamento),
            (Some(4), Some(1), Estado::EmAndamento),
            (Some(5), Some(0), Estado::EmAndamento),
            (None, Some(2), Estado::Travado),
            (Some(0), Some(2), Estado::Travado),
            (None, Some(0), Estado::Desconhecido),
            (Some(0), Some(1), Estado::Desconhecido),
            (Some(6), Some(1), Estado::Desconhecido),
            (None, None, Estado::Desconhecido),
        ] {
            let e = Estado::do_windows(conversao, protecao);
            assert_eq!(e, estado, "{conversao:?} {protecao:?}");
        }
    }

    #[test]
    fn so_copia_cifrada_se_disco_e_windows_concordam() {
        let cifrado = Some(Estado::Cifrado { ligada: true });
        let suspenso = Some(Estado::Cifrado { ligada: false });
        assert_eq!(avaliar(true, cifrado, true), Ok(true));
        assert_eq!(avaliar(true, suspenso, true), Ok(true));
        assert_eq!(avaliar(true, cifrado, false), Err(Impedimento::SemFoto));
        for estado in [None, Some(Estado::Decifrado), Some(Estado::Desconhecido)] {
            assert_eq!(avaliar(true, estado, true), Err(Impedimento::SemEstado));
            assert_eq!(avaliar(false, estado, true), Ok(false));
        }
        assert_eq!(avaliar(false, cifrado, true), Err(Impedimento::SemEstado));
        for no_disco in [false, true] {
            let travada = avaliar(no_disco, Some(Estado::Travado), false);
            assert_eq!(travada, Err(Impedimento::Travada));
            let andando = avaliar(no_disco, Some(Estado::EmAndamento), true);
            assert_eq!(andando, Err(Impedimento::EmAndamento));
        }
    }

    #[test]
    fn reconhece_o_bitlocker_to_go() {
        let mut boot = [0u8; 512];
        boot[3..11].copy_from_slice(b"MSWIN4.1");
        assert!(!no_setor(&boot));
        boot[424..440].copy_from_slice(&[
            0x3B, 0xD6, 0x67, 0x49, 0x29, 0x2E, 0xD8, 0x4A, 0x83, 0x99, 0xF6, 0xA3, 0x39, 0xE3,
            0xD0, 0x01,
        ]);
        assert!(no_setor(&boot));
        assert!(!no_setor(&[0; 100]));
    }
}
