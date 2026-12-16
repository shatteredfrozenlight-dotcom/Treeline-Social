//! Wi-Fi Direct on Windows (WinRT).
//!
//! - **Hosting:** `WiFiDirectAdvertisementPublisher` as an autonomous group
//!   owner with "legacy" settings, so phones and Linux computers can join
//!   with the network name and passphrase that the engine sends them over
//!   Bluetooth. Incoming Wi-Fi Direct connection requests are accepted while
//!   a group is up.
//! - **Joining:** a group hosted by a phone is joined like an ordinary Wi-Fi
//!   network (`WiFiAdapter`), only while this PC's Wi-Fi isn't connected to
//!   anything else, since most PCs have one Wi-Fi radio.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use rand::Rng;
use treeline_net::wifi_direct::{WfdCommand, WifiDirectHandle};
use windows::core::{Result, HSTRING};
use windows::Devices::WiFi::{WiFiAccessStatus, WiFiAdapter, WiFiConnectionStatus, WiFiReconnectionKind};
use windows::Devices::WiFiDirect::{
    WiFiDirectAdvertisementPublisher, WiFiDirectAdvertisementPublisherStatus, WiFiDirectConnectionListener,
    WiFiDirectConnectionRequestedEventArgs, WiFiDirectDevice,
};
use windows::Foundation::TypedEventHandler;
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::HostNameType;
use windows::Security::Credentials::PasswordCredential;

use crate::Notes;

const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";

fn random_text(n: usize) -> String {
    let mut r = rand::thread_rng();
    (0..n).map(|_| ALPHABET[r.gen_range(0..ALPHABET.len())] as char).collect()
}

fn ipv4_addresses() -> HashSet<String> {
    let mut out = HashSet::new();
    if let Ok(names) = NetworkInformation::GetHostNames() {
        for i in 0..names.Size().unwrap_or(0) {
            if let Ok(h) = names.GetAt(i)
                && h.Type().ok() == Some(HostNameType::Ipv4)
                && let Ok(n) = h.CanonicalName()
            {
                out.insert(n.to_string());
            }
        }
    }
    out
}

fn is_private(ip: &str) -> bool {
    ip.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_private())
}

struct Hosting {
    publisher: WiFiDirectAdvertisementPublisher,
    _listener: WiFiDirectConnectionListener,
}

fn host(wfd: &WifiDirectHandle) -> Result<Option<Hosting>> {
    let before = ipv4_addresses();
    let publisher = WiFiDirectAdvertisementPublisher::new()?;
    let adv = publisher.Advertisement()?;
    adv.SetIsAutonomousGroupOwnerEnabled(true)?;
    let legacy = adv.LegacySettings()?;
    legacy.SetIsEnabled(true)?;
    let ssid = format!("DIRECT-tl{}", random_text(6));
    let passphrase = random_text(20);
    legacy.SetSsid(&HSTRING::from(ssid.as_str()))?;
    let cred = PasswordCredential::new()?;
    cred.SetPassword(&HSTRING::from(passphrase.as_str()))?;
    legacy.SetPassphrase(&cred)?;

    // Accept Wi-Fi Direct connection requests while the group is up.
    let listener = WiFiDirectConnectionListener::new()?;
    listener.ConnectionRequested(&TypedEventHandler::<WiFiDirectConnectionListener, WiFiDirectConnectionRequestedEventArgs>::new(
        |_, args| {
            let req = args.ok()?.GetConnectionRequest()?;
            let id = req.DeviceInformation()?.Id()?;
            // Opening the device accepts the request; it stays connected
            // as part of the group after this object is dropped.
            let _ = WiFiDirectDevice::FromIdAsync(&id).and_then(|op| op.join());
            Ok(())
        },
    ))?;

    publisher.Start()?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        match publisher.Status()? {
            WiFiDirectAdvertisementPublisherStatus::Started => {
                // Our address in the group: the private IPv4 address that
                // appeared when it started (192.168.137.1 on most PCs).
                let now = ipv4_addresses();
                let ip = now
                    .difference(&before)
                    .find(|a| is_private(a))
                    .cloned()
                    .or_else(|| now.iter().find(|a| a.starts_with("192.168.137.")).cloned());
                if let Some(ip) = ip {
                    wfd.hosting_ready(&ssid, &passphrase, &ip);
                    return Ok(Some(Hosting { publisher, _listener: listener }));
                }
            }
            WiFiDirectAdvertisementPublisherStatus::Aborted | WiFiDirectAdvertisementPublisherStatus::Stopped => break,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    let _ = publisher.Stop();
    Ok(None)
}

fn adapter() -> Option<WiFiAdapter> {
    if WiFiAdapter::RequestAccessAsync().ok()?.join().ok()? != WiFiAccessStatus::Allowed {
        return None;
    }
    let all = WiFiAdapter::FindAllAdaptersAsync().ok()?.join().ok()?;
    if all.Size().ok()? == 0 {
        return None;
    }
    all.GetAt(0).ok()
}

/// True if the Wi-Fi radio isn't connected to any network.
fn wifi_free(a: &WiFiAdapter) -> bool {
    match a.NetworkAdapter().and_then(|n| n.GetConnectedProfileAsync()).and_then(|op| op.join()) {
        Ok(p) => p.ProfileName().map(|n| n.is_empty()).unwrap_or(true),
        Err(_) => true,
    }
}

fn join(a: &WiFiAdapter, ssid: &str, passphrase: &str) -> Result<bool> {
    a.ScanAsync()?.join()?;
    let nets = a.NetworkReport()?.AvailableNetworks()?;
    for i in 0..nets.Size()? {
        let n = nets.GetAt(i)?;
        if n.Ssid()? != ssid {
            continue;
        }
        let cred = PasswordCredential::new()?;
        cred.SetPassword(&HSTRING::from(passphrase))?;
        let r = a.ConnectWithPasswordCredentialAsync(&n, WiFiReconnectionKind::Manual, &cred)?.join()?;
        return Ok(r.ConnectionStatus()? == WiFiConnectionStatus::Success);
    }
    Ok(false)
}

pub fn run(wfd: WifiDirectHandle, notes: Notes) {
    let mut hosting: Option<Hosting> = None;
    let mut joined = false;
    let mut wifi = adapter();
    let mut last_caps = Instant::now() - Duration::from_secs(60);
    loop {
        if last_caps.elapsed() > Duration::from_secs(5) {
            last_caps = Instant::now();
            if wifi.is_none() {
                wifi = adapter();
            }
            let can_join = joined || wifi.as_ref().is_some_and(wifi_free);
            // Hosting works whenever the PC supports Wi-Fi Direct; we find
            // out for sure when the publisher starts.
            wfd.set_caps(true, can_join);
            notes.set("wifi_direct", "");
            if let Some(h) = &hosting
                && h.publisher.Status().ok() != Some(WiFiDirectAdvertisementPublisherStatus::Started)
            {
                hosting = None;
                wfd.hosting_stopped();
            }
        }
        for cmd in wfd.take_commands(Duration::from_secs(1)) {
            match cmd {
                WfdCommand::StartHosting => match host(&wfd) {
                    Ok(Some(h)) => hosting = Some(h),
                    other => {
                        if let Err(e) = other {
                            notes.set("wifi_direct", &format!("Wi-Fi Direct couldn't host a group: {}", e.message()));
                        } else {
                            notes.set("wifi_direct", "This PC couldn't start a Wi-Fi Direct group.");
                        }
                        wfd.hosting_stopped();
                    }
                },
                WfdCommand::StopHosting => {
                    if let Some(h) = hosting.take() {
                        let _ = h.publisher.Stop();
                    }
                }
                WfdCommand::Join { ssid, passphrase } => {
                    let ok = wifi.as_ref().is_some_and(|a| join(a, &ssid, &passphrase).unwrap_or(false));
                    joined = ok;
                    wfd.joined(ok);
                }
                WfdCommand::Leave => {
                    if joined {
                        if let Some(a) = &wifi {
                            let _ = a.Disconnect();
                        }
                        joined = false;
                    }
                }
            }
        }
    }
}
