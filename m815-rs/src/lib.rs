//! Protocolo do Redragon M815 (USB/dongle), extraido por engenharia reversa do
//! software oficial ("Mouse Drive Beta", HIDUsb.dll). Veja PROTOCOL.md.
pub mod btdiag;
pub mod client;
pub mod device;
pub mod diff;
pub mod dpi;
pub mod flash;
pub mod keyfn;
pub mod keys;
pub mod macros;
pub mod paw3311;
pub mod pollrate;
pub mod protocol;
pub mod usage;
pub mod worker;
pub mod x11;
#[cfg(windows)]
pub mod ble;
