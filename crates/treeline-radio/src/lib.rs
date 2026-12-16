//! # treeline-radio
//!
//! Bluetooth LE and Wi-Fi Direct for the desktop app. Like the Android
//! code, this only drives the radios: all decisions (chunking, who connects
//! to whom, who hosts a Wi-Fi Direct group) are made by `treeline-net`, so
//! every platform behaves the same.
//!
//! - **Linux:** Bluetooth through BlueZ ([`linux::ble`]). Wi-Fi Direct through
//!   NetworkManager ([`linux::wfd`]): the computer joins groups hosted by
//!   phones and Windows PCs, as a temporary network that's never saved.
//! - **Windows:** Bluetooth and Wi-Fi Direct through WinRT ([`windows`]).
//!   Windows can host groups and join them.
//!
//! [`start`] runs everything on background threads and returns at once.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use treeline_net::bluetooth::BluetoothHandle;
use treeline_net::wifi_direct::WifiDirectHandle;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(feature = "windows-radio")]
pub mod windows;

/// Short notes for the status screen, by radio ("bluetooth", "wifi_direct").
#[derive(Clone, Default)]
pub struct Notes(Arc<Mutex<BTreeMap<String, String>>>);

impl Notes {
    pub fn set(&self, radio: &str, text: &str) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if text.is_empty() {
            g.remove(radio);
        } else {
            g.insert(radio.to_string(), text.to_string());
        }
    }

    pub fn all(&self) -> BTreeMap<String, String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Starts the radios this computer has. Returns the notes they keep.
pub fn start(bt: BluetoothHandle, wfd: Option<WifiDirectHandle>) -> Notes {
    let notes = Notes::default();
    #[cfg(target_os = "linux")]
    linux::start(bt, wfd, notes.clone());
    #[cfg(all(windows, feature = "windows-radio"))]
    windows::start(bt, wfd, notes.clone());
    #[cfg(not(any(target_os = "linux", all(windows, feature = "windows-radio"))))]
    {
        let _ = (bt, wfd);
        notes.set("bluetooth", "Bluetooth isn't supported on this system yet.");
    }
    notes
}
