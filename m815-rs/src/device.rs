//! Transporte: pacotes de 17 bytes no relatorio HID vendor do mouse (USB ou dongle).
use crate::protocol::{Packet, PACKET_LEN, REPORT_ID};
use anyhow::{anyhow, bail, Context, Result};
use std::time::{Duration, Instant};

pub const VID: u16 = 0x3554;
pub const PID_MOUSE: u16 = 0xF55E;
pub const PID_DONGLE: u16 = 0xF5D5;
/// Intervalo minimo entre escritas (o software oficial espera 8 ms).
pub const WRITE_GAP: Duration = Duration::from_millis(8);

pub trait Transport {
    fn send(&mut self, p: &Packet) -> Result<()>;
    /// `Ok(None)` em caso de timeout.
    fn recv(&mut self, timeout: Duration) -> Result<Option<Packet>>;
}

pub struct HidTransport {
    dev: hidapi::HidDevice,
    last_write: Instant,
    pub path: String,
    pub pid: u16,
}

#[derive(Debug, Clone)]
pub struct Found {
    pub path: String,
    pub pid: u16,
    pub usage_page: u16,
}

/// Procura a colecao vendor (`mi_01&col05`) do mouse (cabo) ou do dongle.
pub fn find_devices(api: &hidapi::HidApi) -> Vec<Found> {
    let mut v: Vec<Found> = api
        .device_list()
        .filter(|d| d.vendor_id() == VID && (d.product_id() == PID_MOUSE || d.product_id() == PID_DONGLE))
        .map(|d| Found {
            path: d.path().to_string_lossy().into_owned(),
            pid: d.product_id(),
            usage_page: d.usage_page(),
        })
        .collect();
    let score = |f: &Found| {
        let p = f.path.to_ascii_lowercase();
        (p.contains("mi_01") && p.contains("col05")) as u8 * 2 + (f.usage_page >= 0xFF00) as u8
    };
    v.sort_by_key(|f| std::cmp::Reverse(score(f)));
    v.retain(|f| score(f) > 0);
    v
}

/// PID do primeiro mouse/dongle presente (sem abrir o dispositivo).
pub fn present() -> Option<u16> {
    let api = hidapi::HidApi::new().ok()?;
    find_devices(&api).first().map(|f| f.pid)
}

impl HidTransport {
    pub fn open_first() -> Result<Self> {
        let api = hidapi::HidApi::new().context("falha ao iniciar hidapi")?;
        let found = find_devices(&api);
        let f = found.first().ok_or_else(|| {
            anyhow!(
                "mouse nao encontrado (VID {VID:04X}, PID {PID_MOUSE:04X}/{PID_DONGLE:04X}). \
                 Ligue por cabo ou dongle 2.4G: por Bluetooth o mouse nao expoe a configuracao."
            )
        })?;
        let cpath = std::ffi::CString::new(f.path.clone())?;
        let dev = api.open_path(&cpath).with_context(|| format!("abrir {}", f.path))?;
        Ok(HidTransport { dev, last_write: Instant::now() - WRITE_GAP, path: f.path.clone(), pid: f.pid })
    }
}

impl Transport for HidTransport {
    fn send(&mut self, p: &Packet) -> Result<()> {
        let wait = WRITE_GAP.saturating_sub(self.last_write.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        let n = self.dev.write(&p.0).context("WriteFile no mouse")?;
        self.last_write = Instant::now();
        if n != PACKET_LEN {
            bail!("escrita parcial: {n} de {PACKET_LEN} bytes");
        }
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Packet>> {
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, timeout.as_millis() as i32).context("ReadFile no mouse")?;
        match n {
            0 => Ok(None),
            PACKET_LEN => Ok(Packet::parse(&buf[..n]).ok()),
            16 => {
                // alguns drivers entregam sem o report id
                let mut full = [0u8; PACKET_LEN];
                full[0] = REPORT_ID;
                full[1..].copy_from_slice(&buf[..16]);
                Ok(Packet::parse(&full).ok())
            }
            _ => Ok(None),
        }
    }
}
