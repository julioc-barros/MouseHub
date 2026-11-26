//! Bateria por Bluetooth LE (servico Battery 0x180F, caracteristica 0x2A19).
//! E a unica coisa que o mouse expoe por BT: a configuracao exige cabo ou dongle.
use anyhow::{anyhow, bail, Result};
use windows::core::{Interface, GUID};
use windows::Foundation::IClosable;
use windows::Devices::Bluetooth::GenericAttributeProfile::{GattCommunicationStatus, GattServiceUuids};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Storage::Streams::DataReader;

/// Fecha o objeto WinRT (IClosable) ao sair do escopo. Sem isso, BluetoothLEDevice e GattDeviceService mantem a conexao GATT e
/// recursos presos no servico Bluetooth do Windows (no MediaTek MT7921 o mtkbtsvc chegou a 1,4 milhao de handles em 4 dias).
struct Fechar<T: Interface>(T);

impl<T: Interface> Drop for Fechar<T> {
    fn drop(&mut self) {
        if let Ok(c) = self.0.cast::<IClosable>() {
            let _ = c.Close();
        }
    }
}

const BATTERY_LEVEL: GUID = GUID::from_u128(0x00002A19_0000_1000_8000_00805F9B34FB);

#[derive(Debug, Clone)]
pub struct BleDevice {
    pub name: String,
    pub address: u64,
    pub connected: bool,
}

/// Dispositivos BLE pareados cujo nome contem `name_hint` (sem diferenciar maiusculas).
pub fn find(name_hint: &str) -> Result<Vec<BleDevice>> {
    let selector = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?;
    let infos = DeviceInformation::FindAllAsyncAqsFilter(&selector)?.get()?;
    let hint = name_hint.to_lowercase();
    let mut out = Vec::new();
    for info in infos {
        let name = info.Name()?.to_string();
        if !name.to_lowercase().contains(&hint) {
            continue;
        }
        let dev = BluetoothLEDevice::FromIdAsync(&info.Id()?)?.get()?;
        let _fecha = Fechar(dev.clone());
        out.push(BleDevice {
            name,
            address: dev.BluetoothAddress()?,
            connected: dev.ConnectionStatus()? == BluetoothConnectionStatus::Connected,
        });
    }
    Ok(out)
}

/// Nivel da bateria em %. O mouse precisa estar conectado (acorde-o movendo ou clicando).
pub fn read_battery(address: u64) -> Result<u8> {
    let dev = BluetoothLEDevice::FromBluetoothAddressAsync(address)?.get()?;
    let _fecha_dev = Fechar(dev.clone());
    let services = dev.GetGattServicesForUuidWithCacheModeAsync(GattServiceUuids::Battery()?, BluetoothCacheMode::Uncached)?.get()?;
    if services.Status()? != GattCommunicationStatus::Success {
        bail!("servico Battery inacessivel (status {:?}); o mouse esta conectado?", services.Status()?);
    }
    let svc = services.Services()?.into_iter().next().ok_or_else(|| anyhow!("mouse sem servico Battery"))?;
    let _fecha_svc = Fechar(svc.clone());
    let chars = svc.GetCharacteristicsForUuidWithCacheModeAsync(BATTERY_LEVEL, BluetoothCacheMode::Uncached)?.get()?;
    let ch = chars.Characteristics()?.into_iter().next().ok_or_else(|| anyhow!("sem caracteristica Battery Level"))?;
    let r = ch.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
    if r.Status()? != GattCommunicationStatus::Success {
        bail!("leitura da bateria falhou (status {:?})", r.Status()?);
    }
    Ok(DataReader::FromBuffer(&r.Value()?)?.ReadByte()?)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConnInfo {
    pub interval_ms: f64,
    pub latency: u16,
    pub timeout_ms: u32,
}

pub fn open(address: u64) -> Result<BluetoothLEDevice> {
    Ok(BluetoothLEDevice::FromBluetoothAddressAsync(address)?.get()?)
}

pub fn is_connected(dev: &BluetoothLEDevice) -> bool {
    dev.ConnectionStatus().map(|s| s == BluetoothConnectionStatus::Connected).unwrap_or(false)
}

/// Parametros da conexao BLE agora (intervalo em ms, latencia de escravo em eventos, timeout em ms). Precisa do Windows 11 22H2+.
pub fn conn_info(dev: &BluetoothLEDevice) -> Option<ConnInfo> {
    let p = dev.GetConnectionParameters().ok()?;
    Some(ConnInfo {
        interval_ms: p.ConnectionInterval().ok()? as f64 * 1.25,
        latency: p.ConnectionLatency().ok()?,
        timeout_ms: p.LinkTimeout().ok()? as u32 * 10,
    })
}

pub fn parse_address(s: &str) -> Result<u64> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12 {
        bail!("endereco Bluetooth invalido: {s} (esperado 12 digitos hex)");
    }
    Ok(u64::from_str_radix(&hex, 16)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        assert_eq!(parse_address("D3:E5:45:64:22:7F").unwrap(), 0xD3E54564227F);
        assert_eq!(parse_address("c99c1581217c").unwrap(), 0xC99C1581217C);
        assert!(parse_address("123").is_err());
    }
}
