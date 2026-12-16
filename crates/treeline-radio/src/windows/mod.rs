//! Windows: Bluetooth LE and Wi-Fi Direct through WinRT.
//!
//! - Bluetooth ([`ble`]): a GATT server (`GattServiceProvider`) that can
//!   notify each connected device separately, plus an advertisement watcher
//!   and a GATT client for connecting out. Same service as Android and Linux.
//! - Wi-Fi Direct ([`wfd`]): hosts groups with `WiFiDirectAdvertisementPublisher`
//!   (phones and Linux computers join with the name and passphrase), and
//!   joins groups hosted by phones as an ordinary Wi-Fi network when this
//!   PC's Wi-Fi isn't connected to anything else.

pub mod ble;
pub mod wfd;

use treeline_net::bluetooth::BluetoothHandle;
use treeline_net::wifi_direct::WifiDirectHandle;
use windows::core::{Result, GUID};
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

use crate::Notes;

pub const SERVICE: GUID = GUID::from_u128(0x7d1e0001_5f3a_4c8e_9b2a_1c7a3e5b9d10);
pub const RX: GUID = GUID::from_u128(0x7d1e0002_5f3a_4c8e_9b2a_1c7a3e5b9d10);
pub const TX: GUID = GUID::from_u128(0x7d1e0003_5f3a_4c8e_9b2a_1c7a3e5b9d10);

/// The service UUID as it appears in an advertisement (little-endian).
pub fn service_le_bytes() -> [u8; 16] {
    0x7d1e0001_5f3a_4c8e_9b2a_1c7a3e5b9d10u128.to_le_bytes()
}

pub fn to_buffer(bytes: &[u8]) -> Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(bytes)?;
    w.DetachBuffer()
}

pub fn from_buffer(b: &IBuffer) -> Result<Vec<u8>> {
    let r = DataReader::FromBuffer(b)?;
    let mut v = vec![0u8; b.Length()? as usize];
    r.ReadBytes(&mut v)?;
    Ok(v)
}

pub fn start(bt: BluetoothHandle, wfd: Option<WifiDirectHandle>, notes: Notes) {
    {
        let notes = notes.clone();
        std::thread::Builder::new().name("treeline-ble".into()).spawn(move || ble::run(bt, notes)).ok();
    }
    if let Some(w) = wfd {
        std::thread::Builder::new().name("treeline-wfd".into()).spawn(move || wfd::run(w, notes)).ok();
    }
}
