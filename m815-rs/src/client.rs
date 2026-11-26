//! Operacoes de alto nivel sobre o protocolo (leitura/escrita de flash, bateria, etc.).
use crate::device::Transport;
use crate::flash::{Flash, FLASH_SIZE};
use crate::protocol::{self, Battery, Cmd, Packet, DATA_LEN};
use anyhow::{bail, Result};
use std::time::{Duration, Instant};

const RETRIES: usize = 5;
const TIMEOUT: Duration = Duration::from_millis(1000);
const SLOW_TIMEOUT: Duration = Duration::from_millis(5000);

pub struct Client<T: Transport> {
    pub t: T,
}

impl<T: Transport> Client<T> {
    pub fn new(t: T) -> Self {
        Client { t }
    }

    /// Envia `req` e espera a resposta do mesmo comando (e do mesmo endereco, em leituras de flash).
    /// Notificacoes (`StatusChanged`) e respostas de outros comandos sao ignoradas.
    pub fn request(&mut self, req: Packet) -> Result<Packet> {
        let timeout = if req.cmd() == Cmd::ClearSetting as u8 { SLOW_TIMEOUT } else { TIMEOUT };
        let want_addr = req.cmd() == Cmd::ReadFlash as u8;
        for _ in 0..RETRIES {
            self.t.send(&req)?;
            let start = Instant::now();
            while let Some(left) = timeout.checked_sub(start.elapsed()) {
                match self.t.recv(left)? {
                    Some(r) if r.cmd() == req.cmd() && (!want_addr || r.addr() == req.addr()) => return Ok(r),
                    Some(_) => continue,
                    None => break,
                }
            }
        }
        bail!("sem resposta do mouse ao comando {:#04x}", req.cmd())
    }

    pub fn set_pc_driver_status(&mut self, active: bool) -> Result<()> {
        self.request(Packet::set_pc_driver_status(active)).map(|_| ())
    }

    pub fn online(&mut self) -> Result<bool> {
        Ok(protocol::is_online(self.request(Packet::simple(Cmd::DeviceOnline))?.data()))
    }

    pub fn battery(&mut self) -> Result<Battery> {
        let r = self.request(Packet::simple(Cmd::BatteryLevel))?;
        if r.status() != 0 {
            bail!("o mouse recusou o pedido de bateria (status {})", r.status());
        }
        Ok(protocol::battery(r.data()))
    }

    pub fn version(&mut self) -> Result<String> {
        Ok(protocol::version(self.request(Packet::simple(Cmd::ReadVersion))?.data()))
    }

    pub fn current_config(&mut self) -> Result<u8> {
        Ok(self.request(Packet::simple(Cmd::GetConfig))?.data()[0])
    }

    pub fn set_current_config(&mut self, id: u8) -> Result<()> {
        self.request(Packet::set_current_config(id)).map(|_| ())
    }

    pub fn clear_settings(&mut self) -> Result<()> {
        self.request(Packet::simple(Cmd::ClearSetting)).map(|_| ())
    }

    /// Le `0..end` da flash em pacotes de 10 bytes. O restante fica em 0xFF.
    pub fn read_flash(&mut self, end: usize) -> Result<Flash> {
        let mut f = Flash::blank();
        self.read_range(0, end, &mut f, |_| {})?;
        Ok(f)
    }

    /// Le `start..end` para dentro de `f`, chamando `progress(bytes_lidos)` a cada pacote.
    pub fn read_range(&mut self, start: usize, end: usize, f: &mut Flash, mut progress: impl FnMut(usize)) -> Result<()> {
        assert!(start <= end && end <= FLASH_SIZE);
        let mut addr = start;
        while addr < end {
            let len = DATA_LEN.min(end - addr);
            let r = self.request(Packet::read_flash(addr as u16, len as u8))?;
            f.0[addr..addr + len].copy_from_slice(&r.data()[..len]);
            addr += len;
            progress(addr - start);
        }
        Ok(())
    }

    /// Grava so os trechos de `new` que diferem de `old` dentro de `0..end`. Retorna quantos pacotes enviou.
    pub fn write_flash(&mut self, new: &Flash, old: &Flash, end: usize) -> Result<usize> {
        let chunks = new.diff_chunks_upto(old, end);
        for (addr, data) in &chunks {
            self.request(Packet::write_flash(*addr, data))?;
        }
        Ok(chunks.len())
    }

    pub fn set_long_range(&mut self, on: bool) -> Result<()> {
        self.request(Packet::new(22, 0, 1, &[on as u8])).map(|_| ())
    }

    pub fn enter_dongle_pair(&mut self) -> Result<()> {
        self.request(Packet::new(Cmd::DonglePair as u8, 0, 1, &[])).map(|_| ())
    }

    pub fn dongle_pair_status(&mut self) -> Result<Packet> {
        // o HIDUsb.dll liga o bit 0x80 no campo de tamanho (que fica 0x80) neste comando
        self.request(Packet::new(Cmd::GetPairState as u8, 0, 0x80, &[]))
    }
}

impl Transport for Box<dyn Transport + Send> {
    fn send(&mut self, p: &Packet) -> Result<()> {
        (**self).send(p)
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Packet>> {
        (**self).recv(timeout)
    }
}

/// Mouse simulado em memoria: usado nos testes e no modo demonstracao da interface.
pub mod sim {
    use super::*;
    use std::collections::VecDeque;

    pub struct SimMouse {
        pub flash: Flash,
        pub battery: Battery,
        pub config: u8,
        pub driver_active: bool,
        pub writes: Vec<(u16, Vec<u8>)>,
        out: VecDeque<Packet>,
        /// descarta as N proximas respostas (simula perda de pacote)
        pub drop_next: usize,
    }

    impl SimMouse {
        pub fn new() -> Self {
            SimMouse {
                flash: Flash::blank(),
                battery: Battery { level: 80, charging: false, millivolts: 4000 },
                config: 1,
                driver_active: false,
                writes: vec![],
                out: VecDeque::new(),
                drop_next: 0,
            }
        }
    }

    impl Default for SimMouse {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Transport for SimMouse {
        fn send(&mut self, p: &Packet) -> Result<()> {
            let mut data = [0u8; DATA_LEN];
            let cmd = p.cmd();
            match cmd {
                x if x == Cmd::ReadFlash as u8 => {
                    let a = p.addr() as usize;
                    let n = p.len() as usize;
                    data[..n].copy_from_slice(&self.flash.0[a..a + n]);
                }
                x if x == Cmd::WriteFlash as u8 => {
                    let a = p.addr() as usize;
                    let n = p.len() as usize;
                    self.flash.0[a..a + n].copy_from_slice(&p.data()[..n]);
                    self.writes.push((p.addr(), p.data()[..n].to_vec()));
                }
                x if x == Cmd::DeviceOnline as u8 => data[0] = 1,
                x if x == Cmd::BatteryLevel as u8 => {
                    data[0] = self.battery.level;
                    data[1] = self.battery.charging as u8;
                    data[2..4].copy_from_slice(&self.battery.millivolts.to_be_bytes());
                }
                x if x == Cmd::ReadVersion as u8 => data[..2].copy_from_slice(&0x0123u16.to_be_bytes()),
                x if x == Cmd::PcDriverStatus as u8 => self.driver_active = p.data()[0] != 0,
                x if x == Cmd::SetConfig as u8 => self.config = p.data()[0],
                x if x == Cmd::GetConfig as u8 => data[0] = self.config,
                x if x == Cmd::ClearSetting as u8 => self.flash = Flash::blank(),
                _ => {}
            }
            if self.drop_next > 0 {
                self.drop_next -= 1;
                return Ok(());
            }
            // notificacao espuria antes da resposta: o cliente tem que ignora-la
            self.out.push_back(Packet::new(Cmd::StatusChanged as u8, 0, 1, &[1]));
            let mut r = Packet::new(cmd, p.addr(), p.len(), &data);
            r.0[2] = 0;
            r.0[16] = protocol::checksum(&r.0[..16]);
            self.out.push_back(r);
            Ok(())
        }

        fn recv(&mut self, _timeout: Duration) -> Result<Option<Packet>> {
            Ok(self.out.pop_front())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sim::SimMouse;
    use super::*;
    use crate::dpi;
    use crate::flash::{DpiStage, Field};

    #[test]
    fn read_status_commands_skip_notifications() {
        let mut c = Client::new(SimMouse::new());
        assert!(c.online().unwrap());
        assert_eq!(c.battery().unwrap(), Battery { level: 80, charging: false, millivolts: 4000 });
        assert_eq!(c.version().unwrap(), "1.23");
        c.set_pc_driver_status(true).unwrap();
        assert!(c.t.driver_active);
        c.set_current_config(3).unwrap();
        assert_eq!(c.current_config().unwrap(), 3);
    }

    #[test]
    fn flash_roundtrip_writes_only_changes() {
        let mut c = Client::new(SimMouse::new());
        let old = c.read_flash(0x300).unwrap();
        assert_eq!(old.0[..0x300], c.t.flash.0[..0x300]);

        let mut new = old.clone();
        let (code, ex) = dpi::encode(1600).unwrap();
        new.set_dpi_stage(1, DpiStage { x: code, y: code, ex, rgb: [0, 255, 0] });
        new.set(Field::ReportRate, 2);
        let sent = c.write_flash(&new, &old, 0x300).unwrap();
        assert_eq!(sent, c.t.writes.len());
        assert!(sent >= 2 && sent <= 6, "enviou {sent} pacotes");
        assert!(c.t.writes.iter().all(|(a, d)| (*a as usize) < 0x300 && d.len() <= 10));

        let back = c.read_flash(0x300).unwrap();
        assert_eq!(back, new);
        assert_eq!(back.get(Field::ReportRate), 2);
        let s = back.dpi_stage(1);
        assert_eq!(dpi::decode(s.x, s.ex), Some(1600));
    }

    #[test]
    fn retries_after_lost_packet() {
        let mut c = Client::new(SimMouse::new());
        c.t.drop_next = 2;
        assert!(c.online().unwrap());
    }

    #[test]
    fn gives_up_without_answer() {
        let mut c = Client::new(SimMouse::new());
        c.t.drop_next = 100;
        assert!(c.online().is_err());
    }

    #[test]
    fn clear_settings_resets_flash() {
        let mut c = Client::new(SimMouse::new());
        c.t.flash.0[0] = 0;
        c.clear_settings().unwrap();
        assert_eq!(c.t.flash, Flash::blank());
    }
}
