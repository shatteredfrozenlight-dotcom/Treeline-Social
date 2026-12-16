//! Linux: BlueZ for Bluetooth LE, NetworkManager for Wi-Fi Direct.

pub mod ble;
pub mod wfd;

use treeline_net::bluetooth::BluetoothHandle;
use treeline_net::wifi_direct::WifiDirectHandle;

use crate::Notes;

/// A firewall that blocks Treeline's discovery, and how to open it.
/// Checked without root: ufw's config file, and whether firewalld runs.
pub fn firewall_note() -> Option<String> {
    let ufw_on = std::fs::read_to_string("/etc/ufw/ufw.conf")
        .map(|c| c.lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes")))
        .unwrap_or(false);
    if ufw_on {
        return Some(
            "The firewall (ufw) is on and blocks other devices from finding this computer. To let Treeline through, run: \
             sudo ufw allow 47653:47655/tcp && sudo ufw allow 47653:47655/udp"
                .into(),
        );
    }
    let firewalld = std::fs::read_dir("/proc").ok().is_some_and(|entries| {
        entries.flatten().any(|e| {
            std::fs::read_to_string(e.path().join("comm")).map(|c| c.trim() == "firewalld").unwrap_or(false)
        })
    });
    if firewalld {
        return Some(
            "The firewall (firewalld) is on and blocks other devices from finding this computer. To let Treeline through, run: \
             sudo firewall-cmd --permanent --add-port=47653-47655/tcp --add-port=47653-47655/udp && sudo firewall-cmd --reload"
                .into(),
        );
    }
    None
}

pub fn start(bt: BluetoothHandle, wfd: Option<WifiDirectHandle>, notes: Notes) {
    // Check now and every minute (the user may open the ports while we run).
    {
        let notes = notes.clone();
        std::thread::Builder::new()
            .name("treeline-firewall".into())
            .spawn(move || loop {
                notes.set("firewall", firewall_note().as_deref().unwrap_or(""));
                std::thread::sleep(std::time::Duration::from_secs(60));
            })
            .ok();
    }
    {
        let notes = notes.clone();
        std::thread::Builder::new()
            .name("treeline-ble".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => return notes.set("bluetooth", &format!("Bluetooth couldn't start: {e}")),
                };
                rt.block_on(ble::run(bt, notes));
            })
            .ok();
    }
    if let Some(w) = wfd {
        std::thread::Builder::new().name("treeline-wfd".into()).spawn(move || wfd::run(w, notes)).ok();
    }
}
