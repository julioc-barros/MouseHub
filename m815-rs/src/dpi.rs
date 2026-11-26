//! Codificacao de DPI do sensor PAW3311 (tabela "discreta" do software oficial).
//! Faixa 1: 50..=10000 (passo 50), `DPIex = 0`. Faixa 2: 10100..=12000 (passo 100):
//! grava-se o codigo de `dpi/2` e `DPIex = 0x22`.
use crate::paw3311::PAW3311_DPI_CODES;

pub const DPI_EX_DOUBLE: u8 = 0x22;
pub const MAX_DPI: u32 = 12000;

/// Retorna `(codigo, dpi_ex)` para gravar em xDPI/yDPI e DPIex.
pub fn encode(dpi: u32) -> Option<(u8, u8)> {
    let (base, ex) = if dpi > 10000 {
        if dpi > MAX_DPI || dpi % 100 != 0 {
            return None;
        }
        (dpi / 2, DPI_EX_DOUBLE)
    } else {
        (dpi, 0)
    };
    if base < 50 || base % 50 != 0 {
        return None;
    }
    Some((PAW3311_DPI_CODES[(base / 50 - 1) as usize], ex))
}

pub fn decode(code: u8, dpi_ex: u8) -> Option<u32> {
    let i = PAW3311_DPI_CODES.iter().position(|c| *c == code)? as u32;
    let base = (i + 1) * 50;
    Some(if dpi_ex & 0x22 != 0 { base * 2 } else { base })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codes_from_header() {
        assert_eq!(encode(50), Some((0x01, 0)));
        assert_eq!(encode(10000), Some((0xEB, 0)));
        assert_eq!(decode(0xEB, 0), Some(10000));
    }

    #[test]
    fn high_range_uses_double() {
        let (code, ex) = encode(12000).unwrap();
        assert_eq!(ex, 0x22);
        assert_eq!(decode(code, ex), Some(12000));
        assert_eq!(encode(10100).map(|(_, e)| e), Some(0x22));
    }

    #[test]
    fn roundtrip_all_and_reject_invalid() {
        for d in (50..=10000).step_by(50) {
            let (c, e) = encode(d).unwrap();
            assert_eq!(decode(c, e), Some(d));
        }
        assert_eq!(encode(75), None);
        assert_eq!(encode(12100), None);
        assert_eq!(encode(10050), None);
    }
}
