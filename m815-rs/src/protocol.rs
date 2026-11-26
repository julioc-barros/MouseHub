//! Pacotes de 17 bytes trocados no relatorio HID vendor (VID 0x3554, PID 0xF55E/0xF5D5,
//! mi_01 col05): `[0x08, cmd, status, addr_hi, addr_lo, len, dados[10], checksum]`.
use thiserror::Error;

pub const REPORT_ID: u8 = 0x08;
pub const PACKET_LEN: usize = 17;
pub const DATA_LEN: usize = 10;

/// `0x55 - soma(bytes)` (modulo 256). No pacote, cobre os bytes 0..16.
pub fn checksum(bytes: &[u8]) -> u8 {
    0x55u8.wrapping_sub(bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)))
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Encryption = 1,
    PcDriverStatus = 2,
    DeviceOnline = 3,
    BatteryLevel = 4,
    DonglePair = 5,
    GetPairState = 6,
    WriteFlash = 7,
    ReadFlash = 8,
    ClearSetting = 9,
    StatusChanged = 10,
    SetVidPid = 11,
    SetDescriptorString = 12,
    EnterUsbUpdate = 13,
    GetConfig = 14,
    SetConfig = 15,
    ReadCidMid = 16,
    EnterMtk = 17,
    ReadVersion = 18,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PacketError {
    #[error("pacote com {0} bytes, esperado 17")]
    Length(usize),
    #[error("report id {0:#04x}, esperado 0x08")]
    ReportId(u8),
    #[error("checksum invalido (recebido {got:#04x}, calculado {want:#04x})")]
    Checksum { got: u8, want: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet(pub [u8; PACKET_LEN]);

impl Packet {
    pub fn new(cmd: u8, addr: u16, len: u8, data: &[u8]) -> Self {
        assert!(data.len() <= DATA_LEN);
        let mut b = [0u8; PACKET_LEN];
        b[0] = REPORT_ID;
        b[1] = cmd;
        b[3] = (addr >> 8) as u8;
        b[4] = addr as u8;
        b[5] = len;
        b[6..6 + data.len()].copy_from_slice(data);
        b[16] = checksum(&b[..16]);
        Packet(b)
    }

    /// Comando sem argumentos (online, bateria, versao, config atual, ...). O HIDUsb.dll envia `len = 0`
    /// nesses comandos (confirmado no hardware: com `len = 1` a bateria responde com status de erro).
    pub fn simple(cmd: Cmd) -> Self {
        Self::new(cmd as u8, 0, 0, &[])
    }
    pub fn read_flash(addr: u16, len: u8) -> Self {
        assert!(len as usize <= DATA_LEN);
        Self::new(Cmd::ReadFlash as u8, addr, len, &[])
    }
    pub fn write_flash(addr: u16, data: &[u8]) -> Self {
        Self::new(Cmd::WriteFlash as u8, addr, data.len() as u8, data)
    }
    pub fn set_pc_driver_status(active: bool) -> Self {
        Self::new(Cmd::PcDriverStatus as u8, 0, 1, &[active as u8])
    }
    pub fn set_current_config(id: u8) -> Self {
        Self::new(Cmd::SetConfig as u8, 0, 1, &[id])
    }

    pub fn parse(raw: &[u8]) -> Result<Self, PacketError> {
        let b: [u8; PACKET_LEN] = raw.try_into().map_err(|_| PacketError::Length(raw.len()))?;
        if b[0] != REPORT_ID {
            return Err(PacketError::ReportId(b[0]));
        }
        let want = checksum(&b[..16]);
        if b[16] != want {
            return Err(PacketError::Checksum { got: b[16], want });
        }
        Ok(Packet(b))
    }

    pub fn cmd(&self) -> u8 { self.0[1] }
    pub fn status(&self) -> u8 { self.0[2] }
    pub fn addr(&self) -> u16 { u16::from_be_bytes([self.0[3], self.0[4]]) }
    pub fn len(&self) -> u8 { self.0[5] }
    /// Os 10 bytes de payload (a partir do byte 6).
    pub fn data(&self) -> &[u8] { &self.0[6..16] }
}

/// Respostas decodificadas a partir do payload (bytes 6..16).
pub fn is_online(data: &[u8]) -> bool { data[0] != 0 }

#[derive(Debug, PartialEq, Eq)]
pub struct Battery { pub level: u8, pub charging: bool, pub millivolts: u16 }
pub fn battery(data: &[u8]) -> Battery {
    Battery { level: data[0], charging: data[1] != 0, millivolts: u16::from_be_bytes([data[2], data[3]]) }
}

/// Firmware no formato major.minor (hex), ex.: 0x0123 -> "1.23".
pub fn version(data: &[u8]) -> String {
    let v = u16::from_be_bytes([data[0], data[1]]);
    format!("{:x}.{:02x}", v >> 8, v & 0xFF)
}

/// Notificacao `StatusChanged`: bit0 DPI, 1 taxa, 2 config, 3 LED do DPI, 4 LED logo, 5 barra, 6 bateria.
#[derive(Debug, PartialEq, Eq, Default)]
pub struct StatusChanged {
    pub dpi: bool, pub report_rate: bool, pub config: bool,
    pub dpi_led: bool, pub logo_led: bool, pub led_bar: bool, pub battery: bool,
}
pub fn status_changed(data: &[u8]) -> StatusChanged {
    let b = data[0];
    let f = |i: u8| (b >> i) & 1 != 0;
    StatusChanged { dpi: f(0), report_rate: f(1), config: f(2), dpi_led: f(3), logo_led: f(4), led_bar: f(5), battery: f(6) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_matches_hidusb() {
        // ReadOnLine do HIDUsb.dll: [08 03 00 00 00 00 ...] -> 0x55 - (8+3) = 0x4A
        assert_eq!(Packet::simple(Cmd::DeviceOnline).0[16], 0x4A);
        // pedido de bateria real capturado no hardware (len=1) tinha checksum 0x48; com len=0 e 0x49
        assert_eq!(Packet::simple(Cmd::BatteryLevel).0[16], 0x49);
    }

    #[test]
    fn read_flash_layout() {
        let p = Packet::read_flash(0x0123, 10);
        assert_eq!(&p.0[..6], &[0x08, 0x08, 0x00, 0x01, 0x23, 0x0A]);
        assert_eq!(Packet::parse(&p.0).unwrap(), p);
        assert_eq!(p.addr(), 0x0123);
    }

    #[test]
    fn write_flash_layout() {
        let p = Packet::write_flash(0x00A9, &[8, 0x4D]);
        assert_eq!(&p.0[..8], &[0x08, 0x07, 0x00, 0x00, 0xA9, 0x02, 8, 0x4D]);
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut p = Packet::simple(Cmd::ReadVersion).0;
        p[16] ^= 1;
        assert!(matches!(Packet::parse(&p), Err(PacketError::Checksum { .. })));
        assert_eq!(Packet::parse(&p[..10]), Err(PacketError::Length(10)));
    }

    #[test]
    fn decodes_responses() {
        assert_eq!(battery(&[65, 1, 0x0F, 0xA0, 0, 0, 0, 0, 0, 0]), Battery { level: 65, charging: true, millivolts: 4000 });
        assert_eq!(version(&[0x01, 0x23, 0, 0, 0, 0, 0, 0, 0, 0]), "1.23");
        assert!(status_changed(&[0b0100_0001, 0, 0, 0, 0, 0, 0, 0, 0, 0]).battery);
    }
}
