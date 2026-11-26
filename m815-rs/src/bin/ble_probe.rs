use windows::Devices::Bluetooth::GenericAttributeProfile::*;
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothLEDevice};

fn main() -> anyhow::Result<()> {
    let addr = u64::from_str_radix(&std::env::args().nth(1).unwrap_or("C99C1581217C".into()), 16)?;
    let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)?.get()?;
    println!("name={} status={:?}", dev.Name()?, dev.ConnectionStatus()?);
    let r = dev.GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
    println!("services status={:?}", r.Status()?);
    for s in r.Services()? {
        println!("SERVICE {:?}", s.Uuid()?);
        let c = s.GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
        println!("  chars status={:?}", c.Status()?);
        for ch in c.Characteristics()? {
            println!("  CHAR {:?} props={:?}", ch.Uuid()?, ch.CharacteristicProperties()?);
        }
    }
    Ok(())
}
