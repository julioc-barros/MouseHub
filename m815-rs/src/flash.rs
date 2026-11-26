//! Mapa da flash de 6912 bytes (0x1B00) do mouse. Cada valor e gravado como par
//! `[valor, 0x55 - valor]`; blocos maiores terminam com um checksum `0x55 - soma`.
//! Se o checksum nao confere, o software oficial usa o valor padrao.
use crate::protocol::{checksum, DATA_LEN};

pub const FLASH_SIZE: usize = 0x1B00;
/// Estagios de DPI que o M815 expoe (`DPIMaxGrade=5` no Config.ini do software oficial); a flash guarda 8.
pub const DPI_MAX_STAGES: u8 = 5;

/// `SensorPowerSaving` guarda o modo do sensor: 0 = LP (baixo consumo), 1 = HP (alto desempenho), 0x10 = cabo.
pub const SENSOR_MODE_LP: u8 = 0;
pub const SENSOR_MODE_HP: u8 = 1;
pub const SENSOR_MODE_CORDED: u8 = 0x10;

const OFF_DPI: usize = 0x0C; // 8 x [x, y, ex, chk]
const OFF_DPI_COLOR: usize = 0x2C; // 8 x [r, g, b, chk]
const OFF_DPI_LED: usize = 0x4C; // 4 pares: modo, brilho, velocidade, ativo
const OFF_KEYS: usize = 0x60; // 16 x [type, p1, p2, chk]
const OFF_LED_BAR: usize = 0xA0; // [modo, r, g, b, vel, brilho, chk] + par ativo
pub const OFF_SHORTCUTS: usize = 0x100; // 16 x 0x20
pub const OFF_MACROS: usize = 0x300; // 16 x 0x180

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flash(pub Vec<u8>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpiStage {
    pub x: u8,
    pub y: u8,
    pub ex: u8,
    pub rgb: [u8; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpiLed {
    pub mode: u8,
    pub brightness: u8,
    pub breath_speed: u8,
    pub enable: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedBar {
    pub mode: u8,
    pub rgb: [u8; 3],
    pub speed: u8,
    pub brightness: u8,
    pub enable: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyFn {
    pub kind: u8,
    pub p1: u8,
    pub p2: u8,
}

/// Campos de `MouseConfig`, cada um um par `[valor, chk]` na flash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ReportRate,
    MaxDpi,
    CurrentDpi,
    XSpindown,
    YSpindown,
    SilenceHeight,
    KeyDebounce,
    MotionSync,
    AllLedOffTime,
    LinearCorrection,
    Ripple,
    MoveOffLed,
    SensorCustomSleep,
    SensorSleepTime,
    SensorPowerSaving,
}

impl Field {
    pub const fn offset(self) -> usize {
        match self {
            Field::ReportRate => 0x00,
            Field::MaxDpi => 0x02,
            Field::CurrentDpi => 0x04,
            Field::XSpindown => 0x06,
            Field::YSpindown => 0x08,
            Field::SilenceHeight => 0x0A,
            Field::KeyDebounce => 0xA9,
            Field::MotionSync => 0xAB,
            Field::AllLedOffTime => 0xAD,
            Field::LinearCorrection => 0xAF,
            Field::Ripple => 0xB1,
            Field::MoveOffLed => 0xB3,
            Field::SensorCustomSleep => 0xB5,
            Field::SensorSleepTime => 0xB7,
            Field::SensorPowerSaving => 0xB9,
        }
    }

    pub const fn default(self) -> u8 {
        match self {
            Field::ReportRate => 1,
            Field::MaxDpi => 6,
            Field::CurrentDpi => 2,
            Field::KeyDebounce => 8,
            Field::MotionSync => 1,
            Field::AllLedOffTime => 6,
            Field::SensorSleepTime => 6,
            _ => 0,
        }
    }

    const fn is_flag(self) -> bool {
        matches!(
            self,
            Field::MotionSync
                | Field::LinearCorrection
                | Field::Ripple
                | Field::MoveOffLed
                | Field::SensorCustomSleep
        )
    }
}

/// Valores de taxa de polling (REPORT_RATE) em Hz.
pub fn report_rate_hz(v: u8) -> Option<u32> {
    Some(match v {
        1 => 1000,
        2 => 500,
        4 => 250,
        8 => 125,
        0x10 => 2000,
        0x20 => 4000,
        _ => return None,
    })
}

impl Flash {
    pub fn blank() -> Self {
        Flash(vec![0xFF; FLASH_SIZE])
    }

    pub fn from_bytes(b: Vec<u8>) -> Option<Self> {
        (b.len() == FLASH_SIZE).then_some(Flash(b))
    }

    fn pair(&self, off: usize, def: u8) -> u8 {
        if self.0[off + 1] == checksum(&self.0[off..off + 1]) {
            self.0[off]
        } else {
            def
        }
    }

    fn set_pair(&mut self, off: usize, v: u8) {
        self.0[off] = v;
        self.0[off + 1] = checksum(&[v]);
    }

    fn block<const N: usize>(&self, off: usize) -> Option<[u8; N]> {
        (self.0[off + N] == checksum(&self.0[off..off + N]))
            .then(|| self.0[off..off + N].try_into().unwrap())
    }

    fn set_block(&mut self, off: usize, v: &[u8]) {
        self.0[off..off + v.len()].copy_from_slice(v);
        self.0[off + v.len()] = checksum(v);
    }

    pub fn get(&self, f: Field) -> u8 {
        let v = self.pair(f.offset(), f.default());
        match f {
            Field::CurrentDpi if v >= self.get(Field::MaxDpi) => Field::CurrentDpi.default(),
            _ if f.is_flag() => (v > 0) as u8,
            _ => v,
        }
    }

    pub fn set(&mut self, f: Field, v: u8) {
        self.set_pair(f.offset(), v)
    }

    pub fn dpi_stage(&self, i: usize) -> DpiStage {
        let d = self.block::<3>(OFF_DPI + 4 * i).unwrap_or([0xFF, 0xFF, 0]);
        let c = self.block::<3>(OFF_DPI_COLOR + 4 * i).unwrap_or([0xFF; 3]);
        DpiStage { x: d[0], y: d[1], ex: d[2], rgb: c }
    }

    pub fn set_dpi_stage(&mut self, i: usize, s: DpiStage) {
        self.set_block(OFF_DPI + 4 * i, &[s.x, s.y, s.ex]);
        self.set_block(OFF_DPI_COLOR + 4 * i, &s.rgb);
    }

    pub fn dpi_led(&self) -> DpiLed {
        let g = |k: usize, d| self.pair(OFF_DPI_LED + 2 * k, d);
        DpiLed { mode: g(0, 2), brightness: g(1, 0x80), breath_speed: g(2, 3), enable: g(3, 1) }
    }

    pub fn set_dpi_led(&mut self, l: DpiLed) {
        for (k, v) in [l.mode, l.brightness, l.breath_speed, l.enable].into_iter().enumerate() {
            self.set_pair(OFF_DPI_LED + 2 * k, v);
        }
    }

    pub fn led_bar(&self) -> LedBar {
        let b = self.block::<6>(OFF_LED_BAR).unwrap_or([1, 0xFF, 0xFF, 0xFF, 8, 9]);
        LedBar {
            mode: b[0],
            rgb: [b[1], b[2], b[3]],
            speed: b[4],
            brightness: b[5],
            enable: self.pair(OFF_LED_BAR + 7, 1),
        }
    }

    pub fn set_led_bar(&mut self, l: LedBar) {
        self.set_block(OFF_LED_BAR, &[l.mode, l.rgb[0], l.rgb[1], l.rgb[2], l.speed, l.brightness]);
        self.set_pair(OFF_LED_BAR + 7, l.enable);
    }

    pub fn key(&self, i: usize) -> KeyFn {
        let k = self.block::<3>(OFF_KEYS + 4 * i).unwrap_or([0; 3]);
        KeyFn { kind: k[0], p1: k[1], p2: k[2] }
    }

    pub fn set_key(&mut self, i: usize, k: KeyFn) {
        self.set_block(OFF_KEYS + 4 * i, &[k.kind, k.p1, k.p2])
    }

    /// Trechos alterados em relacao a `old`, em pacotes de ate 10 bytes `(endereco, dados)`,
    /// como o `CS_ProtocolDataCompareUpdate` do software oficial.
    pub fn diff_chunks(&self, old: &Flash) -> Vec<(u16, Vec<u8>)> {
        self.diff_chunks_upto(old, FLASH_SIZE)
    }

    /// Igual a `diff_chunks`, mas so olha `0..limit` (para quando so essa parte foi lida do mouse).
    pub fn diff_chunks_upto(&self, old: &Flash, limit: usize) -> Vec<(u16, Vec<u8>)> {
        let limit = limit.min(FLASH_SIZE);
        let mut out = Vec::new();
        let mut i = 0;
        while i < limit {
            if self.0[i] == old.0[i] {
                i += 1;
                continue;
            }
            let end = (i + DATA_LEN).min(limit);
            out.push((i as u16, self.0[i..end].to_vec()));
            i = end;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_flash_yields_defaults() {
        for f in [Flash::blank(), Flash(vec![0; FLASH_SIZE])] {
            assert_eq!(f.get(Field::ReportRate), 1);
            assert_eq!(f.get(Field::KeyDebounce), 8);
            assert_eq!(f.get(Field::MotionSync), 1);
            assert_eq!(f.dpi_led(), DpiLed { mode: 2, brightness: 0x80, breath_speed: 3, enable: 1 });
            assert_eq!(f.led_bar().speed, 8);
        }
    }

    #[test]
    fn pairs_use_0x55_checksum() {
        let mut f = Flash::blank();
        f.set(Field::KeyDebounce, 12);
        assert_eq!(&f.0[0xA9..0xAB], &[12, 0x55 - 12]);
        assert_eq!(f.get(Field::KeyDebounce), 12);
        f.0[0xAA] ^= 1; // corrompe: volta ao padrao
        assert_eq!(f.get(Field::KeyDebounce), 8);
    }

    #[test]
    fn current_dpi_must_be_below_max() {
        let mut f = Flash::blank();
        f.set(Field::MaxDpi, 4);
        f.set(Field::CurrentDpi, 5);
        assert_eq!(f.get(Field::CurrentDpi), 2);
        f.set(Field::CurrentDpi, 3);
        assert_eq!(f.get(Field::CurrentDpi), 3);
    }

    #[test]
    fn blocks_roundtrip() {
        let mut f = Flash::blank();
        let s = DpiStage { x: 0x12, y: 0x12, ex: 0, rgb: [255, 128, 0] };
        f.set_dpi_stage(3, s);
        assert_eq!(f.dpi_stage(3), s);
        assert_eq!(f.0[0x0C + 12 + 3], 0x55 - (0x12u8 + 0x12));
        let b = LedBar { mode: 4, rgb: [1, 2, 3], speed: 5, brightness: 6, enable: 0 };
        f.set_led_bar(b);
        assert_eq!(f.led_bar(), b);
        let k = KeyFn { kind: 6, p1: 2, p2: 1 };
        f.set_key(15, k);
        assert_eq!(f.key(15), k);
    }

    #[test]
    fn sensor_mode_is_not_a_flag() {
        let mut f = Flash::blank();
        f.set(Field::SensorPowerSaving, SENSOR_MODE_CORDED);
        assert_eq!(f.get(Field::SensorPowerSaving), 0x10);
        f.set(Field::Ripple, 7);
        assert_eq!(f.get(Field::Ripple), 1); // flags continuam normalizadas
    }

    #[test]
    fn diff_chunks_cover_only_changes() {
        let a = Flash::blank();
        let mut b = a.clone();
        b.set(Field::ReportRate, 2);
        let d = b.diff_chunks(&a);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].0, 0);
        assert!(d[0].1.len() <= 10);
    }
}
