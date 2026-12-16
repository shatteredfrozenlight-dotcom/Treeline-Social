//! Wi-Fi Direct on Linux, through NetworkManager.
//!
//! Hosting a real Wi-Fi Direct group on Linux needs root access to
//! wpa_supplicant, so a Linux computer doesn't host. It **joins** groups
//! hosted by phones and Windows PCs: a Wi-Fi Direct group owner also accepts
//! ordinary Wi-Fi clients with its network name and passphrase, so
//! NetworkManager connects to it like any network. The connection is
//! temporary ("volatile"): it's never saved and doesn't connect by itself
//! later.
//!
//! Most computers have one Wi-Fi radio, so joining a group would drop the
//! normal Wi-Fi connection. This computer only offers to join while its
//! Wi-Fi isn't connected to anything. (When two devices are on the same
//! Wi-Fi they already have a fast link over the WLAN, so they don't need a
//! group.)

use std::collections::HashMap;
use std::time::{Duration, Instant};

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::Connection;
use dbus::Path;
use treeline_net::wifi_direct::{WfdCommand, WifiDirectHandle};

use crate::Notes;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const T: Duration = Duration::from_secs(10);

const DEVICE_TYPE_WIFI: u32 = 2;
const DEVICE_STATE_DISCONNECTED: u32 = 30;
const ACTIVE_ACTIVATED: u32 = 2;
const ACTIVE_DEACTIVATED: u32 = 4;
const JOIN_TIMEOUT: Duration = Duration::from_secs(30);

struct Joined {
    settings: Path<'static>,
    active: Path<'static>,
}

/// A Wi-Fi adapter, preferring one that's free (a computer with a second
/// adapter, e.g. a USB one, can join groups while staying on its Wi-Fi).
fn wifi_device(c: &Connection) -> Option<(Path<'static>, u32)> {
    let nm = c.with_proxy(NM, NM_PATH, T);
    let (devices,): (Vec<Path<'static>>,) = nm.method_call(NM, "GetDevices", ()).ok()?;
    let mut found = None;
    for d in devices {
        let p = c.with_proxy(NM, &d, T);
        if p.get::<u32>(DEVICE, "DeviceType").ok() == Some(DEVICE_TYPE_WIFI) {
            let state = p.get::<u32>(DEVICE, "State").unwrap_or(0);
            if state == DEVICE_STATE_DISCONNECTED {
                return Some((d, state));
            }
            found.get_or_insert((d, state));
        }
    }
    found
}

fn v<T: RefArg + 'static>(x: T) -> Variant<Box<dyn RefArg>> {
    Variant(Box::new(x))
}

fn settings(ssid: &str, passphrase: &str) -> HashMap<String, PropMap> {
    let mut s = HashMap::new();
    let mut con = PropMap::new();
    con.insert("id".into(), v("Treeline group".to_string()));
    con.insert("type".into(), v("802-11-wireless".to_string()));
    con.insert("autoconnect".into(), v(false));
    s.insert("connection".into(), con);
    let mut w = PropMap::new();
    w.insert("ssid".into(), v(ssid.as_bytes().to_vec()));
    w.insert("mode".into(), v("infrastructure".to_string()));
    s.insert("802-11-wireless".into(), w);
    let mut sec = PropMap::new();
    sec.insert("key-mgmt".into(), v("wpa-psk".to_string()));
    sec.insert("psk".into(), v(passphrase.to_string()));
    s.insert("802-11-wireless-security".into(), sec);
    let mut ip4 = PropMap::new();
    ip4.insert("method".into(), v("auto".to_string()));
    // Never route the internet through a phone's group.
    ip4.insert("never-default".into(), v(true));
    s.insert("ipv4".into(), ip4);
    let mut ip6 = PropMap::new();
    ip6.insert("method".into(), v("ignore".to_string()));
    s.insert("ipv6".into(), ip6);
    s
}

fn join(c: &Connection, device: &Path<'static>, ssid: &str, passphrase: &str) -> Result<Joined, String> {
    let nm = c.with_proxy(NM, NM_PATH, T);
    let root = Path::from("/");
    // NetworkManager 1.16+: a volatile connection, never written to disk.
    let mut opts = PropMap::new();
    opts.insert("persist".into(), v("volatile".to_string()));
    let r: Result<(Path<'static>, Path<'static>, PropMap), _> =
        nm.method_call(NM, "AddAndActivateConnection2", (settings(ssid, passphrase), device.clone(), root.clone(), opts));
    let (settings_path, active) = match r {
        Ok((s, a, _)) => (s, a),
        Err(_) => {
            let (s, a): (Path<'static>, Path<'static>) = nm
                .method_call(NM, "AddAndActivateConnection", (settings(ssid, passphrase), device.clone(), root))
                .map_err(|e| e.message().unwrap_or("NetworkManager refused").to_string())?;
            (s, a)
        }
    };
    let joined = Joined { settings: settings_path, active };
    let start = Instant::now();
    while start.elapsed() < JOIN_TIMEOUT {
        let st = c.with_proxy(NM, &joined.active, T).get::<u32>(ACTIVE, "State").unwrap_or(ACTIVE_DEACTIVATED);
        if st == ACTIVE_ACTIVATED {
            return Ok(joined);
        }
        if st == ACTIVE_DEACTIVATED {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    forget(c, &joined);
    Err("couldn't join the group".into())
}

/// Disconnects and deletes the temporary connection.
fn forget(c: &Connection, j: &Joined) {
    let nm = c.with_proxy(NM, NM_PATH, T);
    let _: Result<(), _> = nm.method_call(NM, "DeactivateConnection", (j.active.clone(),));
    let s = c.with_proxy(NM, &j.settings, T);
    let _: Result<(), _> = s.method_call("org.freedesktop.NetworkManager.Settings.Connection", "Delete", ());
}

pub fn run(wfd: WifiDirectHandle, notes: Notes) {
    let c = loop {
        match Connection::new_system() {
            Ok(c) => break c,
            Err(_) => {
                wfd.set_caps(false, false);
                notes.set("wifi_direct", "Wi-Fi Direct needs NetworkManager.");
                std::thread::sleep(Duration::from_secs(30));
            }
        }
    };
    let mut joined: Option<Joined> = None;
    let mut last_caps = Instant::now() - Duration::from_secs(60);
    loop {
        // What we can do, every few seconds.
        if last_caps.elapsed() > Duration::from_secs(5) {
            last_caps = Instant::now();
            match wifi_device(&c) {
                None => {
                    wfd.set_caps(false, false);
                    notes.set("wifi_direct", "No Wi-Fi adapter (or NetworkManager isn't running).");
                }
                Some((_, state)) => {
                    let free = state == DEVICE_STATE_DISCONNECTED;
                    wfd.set_caps(false, free || joined.is_some());
                    notes.set(
                        "wifi_direct",
                        if joined.is_some() || free {
                            ""
                        } else {
                            "Wi-Fi Direct: this computer joins a phone's group only when its Wi-Fi is free (or it has a second Wi-Fi adapter). On the same Wi-Fi as the phone, WLAN is used instead."
                        },
                    );
                }
            }
            // Noticed the group going away.
            if let Some(j) = &joined {
                let st = c.with_proxy(NM, &j.active, T).get::<u32>(ACTIVE, "State").unwrap_or(ACTIVE_DEACTIVATED);
                if st != ACTIVE_ACTIVATED {
                    forget(&c, j);
                    joined = None;
                    wfd.left();
                }
            }
        }
        for cmd in wfd.take_commands(Duration::from_secs(1)) {
            match cmd {
                WfdCommand::Join { ssid, passphrase } => {
                    if let Some(j) = joined.take() {
                        forget(&c, &j);
                    }
                    let ok = match wifi_device(&c) {
                        Some((dev, _)) => match join(&c, &dev, &ssid, &passphrase) {
                            Ok(j) => {
                                joined = Some(j);
                                true
                            }
                            Err(e) => {
                                notes.set("wifi_direct", &format!("Wi-Fi Direct: {e}"));
                                false
                            }
                        },
                        None => false,
                    };
                    wfd.joined(ok);
                }
                WfdCommand::Leave => {
                    if let Some(j) = joined.take() {
                        forget(&c, &j);
                    }
                }
                // Linux doesn't host (see the module docs); say so straight away.
                WfdCommand::StartHosting => wfd.hosting_stopped(),
                WfdCommand::StopHosting => {}
            }
        }
    }
}
