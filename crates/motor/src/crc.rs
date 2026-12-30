//! Os dois CRCs usados pelos formatos: CRC-32 (GPT) e CRC-32C (VHDX).

const fn tabela(polinomio: u32) -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                polinomio ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static IEEE: [u32; 256] = tabela(0xEDB8_8320);
static CASTAGNOLI: [u32; 256] = tabela(0x82F6_3B78);

fn calcular(tabela: &[u32; 256], dados: &[u8]) -> u32 {
    !dados.iter().fold(!0u32, |c, b| {
        tabela[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

/// CRC-32 da especificação UEFI (tabela GPT).
pub fn crc32(dados: &[u8]) -> u32 {
    calcular(&IEEE, dados)
}

/// CRC-32C (Castagnoli) da especificação \[MS-VHDX\].
pub fn crc32c(dados: &[u8]) -> u32 {
    calcular(&CASTAGNOLI, dados)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn valores_de_referencia() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    }
}
