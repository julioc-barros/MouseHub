//! Attack Shark X11 (VID 0x1D57, PID 0xFA55 = mouse por cabo / 0xFA60 = dongle 2.4G): relatorios de feature.
//! Extraido do app oficial (AttackShark.exe, pagina 4) por captura de `HidD_SetFeature`.
//! Validado no hardware: deteccao, canal de feature e taxa de polling. DPI e luz ainda nao decodificados.
use anyhow::{anyhow, bail, Context, Result};
use std::time::Duration;

/// Uma operacao por vez no canal de feature (a resposta de uma leitura nao pode se misturar com uma escrita).
static IO: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub const VID: u16 = 0x1D57;
pub const PIDS: [u16; 2] = [0xFA55, 0xFA60];
/// Colecao de feature (usage page 0x0B); o relatorio completo tem 262 bytes (id + dados, zero-preenchido).
pub const USAGE_PAGE_FEATURE: u16 = 0x000B;
pub const FEATURE_LEN: usize = 262;

/// Taxa de polling -> codigo do relatorio (mesmos codigos do M815).
pub fn rate_code(hz: u16) -> Option<u8> {
    match hz {
        1000 => Some(0x01),
        500 => Some(0x02),
        250 => Some(0x04),
        125 => Some(0x08),
        _ => None,
    }
}

/// Relatorio `06 09 01 <codigo> <0xFF-codigo> 00 00 00 00` (9 bytes uteis).
pub fn rate_packet(code: u8) -> Vec<u8> {
    vec![0x06, 0x09, 0x01, code, 0xFF - code, 0, 0, 0, 0]
}

/// Checksum do relatorio `04` (56 bytes): soma de `b[3..50]`, 16 bits big-endian em `b[50..52]`.
pub fn config_checksum(b: &[u8]) -> u16 {
    b[3..50].iter().fold(0u16, |a, x| a.wrapping_add(*x as u16))
}

/// Codigo de DPI de um estagio com a escala baixa: `floor(DPI / 42,5)` (verificado em 800, 1000, 1600, 1750, 3200, 6600 e 7550).
pub fn dpi_code(dpi: u16) -> Option<u8> {
    let c = (dpi as u32 * 2) / 85;
    (1..=255).contains(&c).then_some(c as u8)
}

/// DPI mostrado para um codigo da escala baixa (menor valor de passo 50 que gera esse codigo).
fn dpi_from_low(code: u8) -> u16 {
    ((code as u32 * 17).div_ceil(20) * 50) as u16
}

/// Faixa alta (acima de 10000): `floor(DPI / 85)` e, para o maximo de 22000, `floor(DPI / 170)` = 129.
fn dpi_from_high(code: u8) -> u16 {
    if code == 129 {
        22000
    } else {
        ((code as u32 * 85).div_ceil(100) * 100) as u16
    }
}

/// Valor de DPI que o mouse consegue guardar: passo de 50 ate 10000 e de 100 acima. 11000 gera o mesmo codigo do 22000
/// (129), entao vira 11100; de 21700 a 21900 so existe o 22000 (escala de 170).
pub fn snap_dpi(d: u16) -> u16 {
    let d = d.clamp(50, MAX_DPI);
    if d <= MAX_LOW_DPI {
        (d + 25) / 50 * 50
    } else if d == MAX_DPI {
        d
    } else {
        // acima de 21600 o codigo de 8 bits estoura na escala de 85: so o maximo (22000, escala de 170) existe
        let v = (d + 50) / 100 * 100;
        if v == 11000 {
            11100
        } else if v > 21600 {
            if v >= 21800 { MAX_DPI } else { 21600 }
        } else {
            v
        }
    }
}

pub const STAGES: usize = 6;
pub const MAX_LOW_DPI: u16 = 10000;
pub const MAX_DPI: u16 = 22000;

/// Um estagio de DPI: valor e cor do LED quando ele esta ativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageCfg {
    pub dpi: u16,
    pub color: [u8; 3],
}

/// Parte do bloco `04` ja decodificada (o resto, inclusive o byte 24 que ainda nao se sabe o que e, e preservado ao gravar).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// quantos estagios o botao de DPI percorre: mascara do byte 5 (`(1 << n) - 1`)
    pub stage_count: u8,
    /// "correcao de linha" (byte 3)
    pub line_correction: bool,
    pub stages: [StageCfg; STAGES],
}

/// Interpreta o bloco `04` (56 bytes). Estagio 1 em faixa alta tambem usa o bit 0 do byte 16 (hipotese que bateu com a captura de 12000).
pub fn parse_config(b: &[u8]) -> Config {
    let mut stages = [StageCfg { dpi: 0, color: [0; 3] }; STAGES];
    for (i, st) in stages.iter_mut().enumerate() {
        let high = (b[6] >> i) & 1 == 1 || (i == 0 && b[16] & 1 == 1);
        let code = b[8 + i];
        st.dpi = if high { dpi_from_high(code) } else { dpi_from_low(code) };
        st.color = [b[25 + 3 * i], b[26 + 3 * i], b[27 + 3 * i]];
    }
    Config { stage_count: (b[5].trailing_ones() as u8).clamp(1, STAGES as u8), line_correction: b[3] == 1, stages }
}

/// Monta o bloco `04` a gravar: parte do bloco lido e altera so o que mudou (DPI/cor dos estagios, quantidade, correcao de linha).
pub fn build_config(raw: &[u8], c: &Config) -> Vec<u8> {
    let old = parse_config(raw);
    let mut b = raw.to_vec();
    b[3] = c.line_correction as u8;
    if c.stage_count != old.stage_count {
        b[5] = ((1u16 << c.stage_count.clamp(1, STAGES as u8)) - 1) as u8;
    }
    for i in 0..STAGES {
        if c.stages[i].dpi != old.stages[i].dpi {
            let dpi = snap_dpi(c.stages[i].dpi);
            if dpi <= MAX_LOW_DPI {
                b[8 + i] = dpi_code(dpi).unwrap_or(1);
                b[6] &= !(1 << i);
                b[7] &= !(1 << i);
                if i == 0 {
                    b[16] &= !1;
                }
            } else {
                b[8 + i] = if dpi == MAX_DPI { 129 } else { (dpi / 85).min(255) as u8 };
                // estagios 2..6: bit no byte 6 e 7; estagio 1: bit 0 do byte 16 (como o app oficial gravou 12000)
                if i == 0 {
                    b[6] &= !1;
                    b[7] &= !1;
                    b[16] |= 1;
                } else {
                    b[6] |= 1 << i;
                    b[7] |= 1 << i;
                }
            }
        }
        b[25 + 3 * i..28 + 3 * i].copy_from_slice(&c.stages[i].color);
    }
    let sum = config_checksum(&b);
    b[50] = (sum >> 8) as u8;
    b[51] = sum as u8;
    b
}

/// Relatorio `05` com o estagio ativo trocado: o byte 3 e `estagio << 4` (0 = estagio 1); recalcula o checksum.
pub fn light_with_stage(raw: &[u8], stage: u8) -> Vec<u8> {
    let mut v = raw.to_vec();
    v[3] = (v[3] & 0x0F) | (stage.min(STAGES as u8 - 1) << 4);
    v[12] = v[..12].iter().fold(0u8, |a, x| a.wrapping_add(*x)).wrapping_sub(0x16);
    v
}

/// Relatorio 05 (luz): `05 0f 01 10 02 a8 R G B 01 04 01 <checksum>`; checksum = (soma(b[0..12]) - 0x16) & 0xFF.
pub fn light_packet(r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut v = vec![0x05, 0x0f, 0x01, 0x10, 0x02, 0xa8, r, g, b, 0x01, 0x04, 0x01, 0, 0, 0];
    let sum = v[..12].iter().fold(0u8, |a, x| a.wrapping_add(*x));
    v[12] = sum.wrapping_sub(0x16);
    v
}

/// Preenche o relatorio de feature de 262 bytes que o Windows exige.
pub fn pad(report: &[u8]) -> Vec<u8> {
    let mut v = report.to_vec();
    v.resize(FEATURE_LEN, 0);
    v
}

/// Bateria informada pelo mouse nas notificacoes `03 55 40 <estado> <percentual>` (canal de entrada, ~a cada 2 s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    /// byte de estado cru (2 com o cabo ligado); significado ainda nao confirmado
    pub state: u8,
}

pub fn parse_notification(b: &[u8]) -> Option<Battery> {
    (b.len() >= 5 && b[0] == 0x03 && b[1] == 0x55 && b[2] == 0x40 && b[4] <= 100).then(|| Battery { state: b[3], percent: b[4] })
}

/// Escuta o canal de entrada (usage page 0x0A) para sempre e manda cada leitura de bateria; reabre se o mouse sumir.
pub fn watch_battery(tx: std::sync::mpsc::Sender<Battery>, repaint: impl Fn()) {
    loop {
        if let Ok(api) = hidapi::HidApi::new() {
            let found = find_devices(&api).into_iter().find(|f| f.usage_page == 0x000A);
            if let Some(dev) = found.and_then(|f| std::ffi::CString::new(f.path).ok()).and_then(|p| api.open_path(&p).ok()) {
                let mut buf = [0u8; 16];
                loop {
                    match dev.read_timeout(&mut buf, 500) {
                        Ok(n) if n > 0 => {
                            if let Some(b) = parse_notification(&buf[..n]) {
                                if tx.send(b).is_err() {
                                    return;
                                }
                                repaint();
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Um mouse presente no sistema, com a conexao que ele esta usando (cabo ou dongle) e quantas colecoes HID ele expoe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub model: &'static str,
    pub link: &'static str,
    pub vid: u16,
    pub pid: u16,
    pub collections: usize,
    /// `true` quando a colecao de configuracao existe (M815: usage page vendor; X11: 0x0B)
    pub configurable: bool,
}

/// Varre todos os mouses suportados (Redragon M815 e Attack Shark X11), separando por modelo e por conexao.
pub fn scan(api: &hidapi::HidApi) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for d in api.device_list() {
        let (model, link) = match (d.vendor_id(), d.product_id()) {
            (0x3554, 0xF55E) => ("Redragon M815", "cabo USB"),
            (0x3554, 0xF5D5) => ("Redragon M815", "dongle 2.4G"),
            (VID, 0xFA55) => ("Attack Shark X11", "cabo USB"),
            (VID, 0xFA60) => ("Attack Shark X11", "dongle 2.4G"),
            _ => continue,
        };
        let cfg = if d.vendor_id() == VID { d.usage_page() == USAGE_PAGE_FEATURE } else { d.usage_page() >= 0xFF00 };
        match rows.iter_mut().find(|r| r.vid == d.vendor_id() && r.pid == d.product_id()) {
            Some(r) => {
                r.collections += 1;
                r.configurable |= cfg;
            }
            None => rows.push(Row { model, link, vid: d.vendor_id(), pid: d.product_id(), collections: 1, configurable: cfg }),
        }
    }
    rows.sort_by(|a, b| (a.model, a.pid).cmp(&(b.model, b.pid)));
    rows
}

#[derive(Debug, Clone)]
pub struct Found {
    pub path: String,
    pub pid: u16,
    pub usage_page: u16,
}

pub fn find_devices(api: &hidapi::HidApi) -> Vec<Found> {
    api.device_list()
        .filter(|d| d.vendor_id() == VID && PIDS.contains(&d.product_id()))
        .map(|d| Found { path: d.path().to_string_lossy().into_owned(), pid: d.product_id(), usage_page: d.usage_page() })
        .collect()
}

pub struct X11 {
    dev: hidapi::HidDevice,
    pub pid: u16,
}

impl X11 {
    pub fn open() -> Result<Self> {
        let api = hidapi::HidApi::new().context("falha ao iniciar hidapi")?;
        let f = find_devices(&api)
            .into_iter()
            .find(|f| f.usage_page == USAGE_PAGE_FEATURE)
            .ok_or_else(|| anyhow!("Attack Shark X11 nao encontrado (VID {VID:04X}, PID FA55/FA60)"))?;
        let cpath = std::ffi::CString::new(f.path.clone())?;
        let dev = api.open_path(&cpath).with_context(|| format!("abrir {}", f.path))?;
        Ok(X11 { dev, pid: f.pid })
    }

    pub fn send(&self, report: &[u8]) -> Result<()> {
        let buf = pad(report);
        // o primeiro envio apos um tempo parado costuma falhar (receptor/mouse dormindo): tenta de novo
        let mut last = None;
        for _ in 0..8 {
            match self.dev.send_feature_report(&buf) {
                Ok(()) => return Ok(()),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        Err(last.map(anyhow::Error::from).unwrap_or_else(|| anyhow!("falha desconhecida")))
            .context("SetFeature no X11 (mexa o mouse para acorda-lo e tente de novo)")
    }

    /// Le um relatorio do mouse (mesma sequencia do app oficial): pedido `a0 <id> <tamanho> 00 01 ...`, leitura do status `a0 01`
    /// e leitura do relatorio. A resposta chega com atraso, entao valida id e tamanho e repete se vier a anterior.
    pub fn read_report(&self, id: u8, len: usize) -> Result<Vec<u8>> {
        for _ in 0..6 {
            self.send(&[0xA0, id, len as u8, 0, 1, 0, 0, 0])?;
            std::thread::sleep(Duration::from_millis(70));
            for _ in 0..4 {
                let mut st = [0u8; 8];
                st[0] = 0xA0;
                let _ = self.dev.get_feature_report(&mut st);
                let mut buf = vec![0u8; len];
                buf[0] = id;
                if self.dev.get_feature_report(&mut buf).is_ok() && buf[0] == id && buf[1] as usize == len {
                    return Ok(buf);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        bail!("o X11 nao respondeu ao pedido do relatorio {id:02X} (mova o mouse para acorda-lo)")
    }

    /// Estado atual do mouse: polling, luz e bloco de configuracao.
    pub fn read_state(&self) -> Result<State> {
        let _g = IO.lock().unwrap_or_else(|e| e.into_inner());
        let rate = self.read_report(0x06, 9)?;
        let light = self.read_report(0x05, 15)?;
        let cfg = self.read_report(0x04, 56)?;
        Ok(State::parse(&rate, &light, &cfg))
    }

    /// Grava so o que mudou em relacao ao estado lido: polling, bloco de DPI/cores e estagio ativo.
    pub fn apply(&self, old: &State, polling: Option<u16>, cfg: &Config, current: u8) -> Result<()> {
        let _g = IO.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hz) = polling {
            if old.polling_hz != Some(hz) {
                let code = rate_code(hz).ok_or_else(|| anyhow!("taxa {hz} Hz nao suportada (125/250/500/1000)"))?;
                self.send(&rate_packet(code))?;
                std::thread::sleep(Duration::from_millis(120));
            }
        }
        if *cfg != old.config {
            self.send(&build_config(&old.raw_cfg, cfg))?;
            std::thread::sleep(Duration::from_millis(120));
        }
        if current != old.current_stage {
            self.send(&light_with_stage(&old.raw_light, current))?;
        }
        Ok(())
    }

    /// DPI de um estagio (1 a 6), lendo antes o bloco atual para preservar o resto.
    pub fn set_stage_dpi(&self, stage: usize, dpi: u16) -> Result<()> {
        let old = self.read_state()?;
        let mut c = old.config.clone();
        c.stages[stage - 1].dpi = dpi;
        self.apply(&old, None, &c, old.current_stage)
    }


    pub fn set_polling(&self, hz: u16) -> Result<()> {
        let code = rate_code(hz).ok_or_else(|| anyhow!("taxa {hz} Hz nao suportada (125/250/500/1000)"))?;
        self.send(&rate_packet(code))
    }
}

/// Estado lido do mouse (so o que ja foi decodificado + os bytes crus).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub polling_hz: Option<u16>,
    pub rgb: [u8; 3],
    pub light_mode: u8,
    /// byte 5 do bloco 04: mascara dos estagios de DPI ativos (0x3F = 6 estagios)
    pub stage_mask: u8,
    /// bytes 8..14 do bloco 04: codigo de DPI de cada estagio
    pub stage_codes: [u8; 6],
    pub config: Config,
    /// estagio ativo (byte 3 do relatorio 05, nibble alto)
    pub current_stage: u8,
    pub raw_rate: Vec<u8>,
    pub raw_light: Vec<u8>,
    pub raw_cfg: Vec<u8>,
}

impl State {
    pub fn parse(rate: &[u8], light: &[u8], cfg: &[u8]) -> State {
        let polling_hz = match rate.get(3) {
            Some(1) => Some(1000),
            Some(2) => Some(500),
            Some(4) => Some(250),
            Some(8) => Some(125),
            _ => None,
        };
        let mut stage_codes = [0u8; 6];
        stage_codes.copy_from_slice(&cfg[8..14]);
        State {
            polling_hz,
            rgb: [light[6], light[7], light[8]],
            light_mode: light[3],
            stage_mask: cfg[5],
            stage_codes,
            config: parse_config(cfg),
            current_stage: light[3] >> 4,
            raw_rate: rate.to_vec(),
            raw_light: light.to_vec(),
            raw_cfg: cfg.to_vec(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_packets_match_official_app() {
        // capturados de HidD_SetFeature no app oficial
        assert_eq!(rate_packet(0x02), hex("06090102fd00000000"));
        assert_eq!(rate_packet(0x01), hex("06090101fe00000000"));
        assert_eq!(rate_packet(0x08), hex("06090108f700000000"));
    }

    #[test]
    fn rate_codes() {
        assert_eq!(rate_code(1000), Some(1));
        assert_eq!(rate_code(500), Some(2));
        assert_eq!(rate_code(125), Some(8));
        assert_eq!(rate_code(2000), None);
    }

    #[test]
    fn config_checksum_matches_captured_packets() {
        let a = hex("04380100003f2020129bb11d29810101000000000001000004ff000000ff000000ffffff0000ffffff00ffff4000ffffff020fe000000000");
        assert_eq!(config_checksum(&a), u16::from_be_bytes([a[50], a[51]]));
        let b = hex("04380101003f2020e09bb1e029810101000000000001000002ff000000ff000000ffffff0000ffffff00ffff4000ffffff02117000000000");
        assert_eq!(config_checksum(&b), u16::from_be_bytes([b[50], b[51]]));
    }

    const ORIGINAL: &str = "04380101003f2020179bb1e029810101000000000001000001ff000000ff000000ffffff0000ffffff00ffff4000ffffff0210a600000000";

    #[test]
    fn dpi_codes_match_the_mouse() {
        // pares DPI -> codigo lidos do mouse (escolhidos no app oficial)
        for (dpi, code) in [(800, 18), (1000, 23), (1600, 37), (1750, 41), (3200, 75), (6600, 155), (7550, 177)] {
            assert_eq!(dpi_code(dpi), Some(code), "{dpi}");
            assert_eq!(dpi_from_low(code), dpi, "{dpi}");
        }
    }

    #[test]
    fn parses_the_original_config() {
        let c = parse_config(&hex(ORIGINAL));
        let dpis: Vec<u16> = c.stages.iter().map(|s| s.dpi).collect();
        assert_eq!(dpis, vec![1000, 6600, 7550, 9550, 1750, 22000]);
        assert_eq!(c.stages[1].color, [0, 255, 0]);
        assert!(c.line_correction);
    }

    #[test]
    fn rebuilding_an_unchanged_config_is_identical() {
        let raw = hex(ORIGINAL);
        assert_eq!(build_config(&raw, &parse_config(&raw)), raw);
    }

    #[test]
    fn stage1_edits_match_official_app_packets() {
        let raw = hex(ORIGINAL);
        for (dpi, official) in [
            (800, "04380101003f20201 29bb1e029810101000000000001000001ff000000ff000000ffffff0000ffffff00ffff4000ffffff0210a100000000"),
            (1600, "04380101003f2020259bb1e029810101000000000001000001ff000000ff000000ffffff0000ffffff00ffff4000ffffff0210b400000000"),
            (3200, "04380101003f20204b9bb1e029810101000000000001000001ff000000ff000000ffffff0000ffffff00ffff4000ffffff0210da00000000"),
        ] {
            let mut c = parse_config(&raw);
            c.stages[0].dpi = dpi;
            assert_eq!(build_config(&raw, &c), hex(&official.replace(' ', "")), "{dpi}");
        }
    }

    #[test]
    fn high_range_matches_the_mouse_snapshot() {
        // seis estagios 12000..22000 gravados pelo app oficial e lidos de volta
        let mut b = hex(ORIGINAL);
        b[6] = 0x3e;
        b[7] = 0x3e;
        b[8..14].copy_from_slice(&[0x8d, 0xa4, 0xbc, 0xd3, 0xeb, 0x81]);
        b[16] = 1;
        let c = parse_config(&b);
        let dpis: Vec<u16> = c.stages.iter().map(|s| s.dpi).collect();
        assert_eq!(dpis, vec![12000, 14000, 16000, 18000, 20000, 22000]);
    }

    #[test]
    fn building_the_high_range_reproduces_the_mouse_snapshot() {
        let raw = hex(ORIGINAL);
        let mut c = parse_config(&raw);
        for (i, d) in [12000u16, 14000, 16000, 18000, 20000, 22000].into_iter().enumerate() {
            c.stages[i].dpi = d;
        }
        let b = build_config(&raw, &c);
        // bytes 3..24 lidos do mouse depois que o app oficial gravou 12000..22000
        assert_eq!(&b[3..24], &hex("01003f3e3e8da4bcd3eb8101010100000000010000")[..]);
        assert_eq!(parse_config(&b).stages.map(|s| s.dpi), [12000, 14000, 16000, 18000, 20000, 22000]);
        // DPI "redondo" volta igual depois de gravar e ler (evita a tela ficar "alterada" sem motivo)
        for d in (50..=10000).step_by(50) {
            let mut c = parse_config(&raw);
            c.stages[2].dpi = d;
            assert_eq!(parse_config(&build_config(&raw, &c)).stages[2].dpi, d, "{d}");
        }
        for d in (10100..=21600).step_by(100).filter(|d| *d != 11000) {
            let mut c = parse_config(&raw);
            c.stages[3].dpi = d;
            assert_eq!(parse_config(&build_config(&raw, &c)).stages[3].dpi, d, "{d}");
        }
    }

    #[test]
    fn battery_notification() {
        assert_eq!(parse_notification(&hex("0355400264")), Some(Battery { state: 2, percent: 100 }));
        assert_eq!(parse_notification(&hex("0355500006")), None);
        assert_eq!(parse_notification(&hex("03554002ff")), None);
    }

    #[test]
    fn stage_count_is_the_mask_in_byte_5() {
        let raw = hex(ORIGINAL);
        let mut c = parse_config(&raw);
        assert_eq!(c.stage_count, 6);
        c.stage_count = 4;
        let b = build_config(&raw, &c);
        assert_eq!(b[5], 0x0f);
        assert_eq!(config_checksum(&b), u16::from_be_bytes([b[50], b[51]]));
        assert_eq!(parse_config(&b).stage_count, 4);
    }

    #[test]
    fn stage_color_and_current_stage() {
        let raw = hex(ORIGINAL);
        let mut c = parse_config(&raw);
        c.stages[2].color = [1, 2, 3];
        let b = build_config(&raw, &c);
        assert_eq!(&b[31..34], &[1, 2, 3]);
        assert_eq!(config_checksum(&b), u16::from_be_bytes([b[50], b[51]]));
        // os pacotes oficiais de "modo 0x10..0x50" sao o estagio ativo
        let l = hex("050f011002a8ff0000010401be0000");
        assert_eq!(light_with_stage(&l, 2)[3], 0x20);
        assert_eq!(light_with_stage(&hex("050f013002a8ff0000010401be0000"), 1), hex("050f011002a8ff0000010401be0000"));
        assert_eq!(light_packet(0, 0x7a, 0), hex("050f011002a8007a00010401390000"));
    }

    #[test]
    fn pad_is_262() {
        assert_eq!(pad(&rate_packet(1)).len(), FEATURE_LEN);
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
