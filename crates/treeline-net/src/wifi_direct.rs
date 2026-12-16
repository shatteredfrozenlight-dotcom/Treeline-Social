//! Wi-Fi Direct: a fast link between devices that aren't on the same Wi-Fi.
//!
//! Bluetooth finds nearby Treeline devices and carries posts and messages,
//! but it's too slow for photos, voice and video. When two devices meet over
//! Bluetooth and have no fast route to each other, they agree (over that
//! Bluetooth link) to set up a Wi-Fi Direct group:
//!
//! 1. Each side says what it can do: host a group, join one, or both.
//! 2. One side hosts. If both can, the one with the higher session id does.
//!    A device that's already hosting just invites more people in.
//! 3. The host's radio code starts a group and reports its network name,
//!    passphrase and address. That goes to the other side over Bluetooth.
//! 4. The other side's radio code joins the group, and the two connect over
//!    TCP. From then on the link manager sees a Wi-Fi Direct route and uses
//!    it for everything; Bluetooth stays as the fallback.
//!
//! Groups close by themselves when nobody has used them for a few minutes.
//!
//! The radio work needs each platform's own API (`WifiP2pManager` on
//! Android, the WinRT Wi-Fi Direct API on Windows, NetworkManager on Linux).
//! That code talks to this module through a [`WifiDirectHandle`]: it reads
//! [`WfdCommand`]s and reports back what happened. All decisions are made
//! here, so every platform behaves the same.
//!
//! The group passphrase travels over Bluetooth in the clear. Someone nearby
//! who captured it could join the group, and would be one more mesh
//! neighbour: posts are signed and private messages are end-to-end
//! encrypted, so they'd learn nothing new.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::lan::{LanConfig, LanHandle, LanTransport};
use crate::link::{NeighborId, TransportKind};

/// TCP port for Wi-Fi Direct links (another free port is used if it's taken).
pub const WFD_PORT: u16 = 47_655;
/// Give up on starting a group after this long.
const HOST_TIMEOUT_SECS: u64 = 30;
/// Give up on joining a group after this long.
const JOIN_TIMEOUT_SECS: u64 = 45;
/// Close a group nobody has been connected to for this long.
const HOST_IDLE_SECS: u64 = 180;
/// Leave a group whose host has gone for this long.
const JOIN_IDLE_SECS: u64 = 30;
/// Don't try the same group again for this long after joining it failed.
const RETRY_SECS: u64 = 120;
/// How often to look again at Bluetooth neighbours without a fast route.
const RECHECK_SECS: u64 = 30;

/// What neighbours say to each other (over Bluetooth) to set up a group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WfdMsg {
    /// What this device can do right now.
    Caps { host: bool, join: bool },
    /// "Join my group."
    Offer {
        ssid: String,
        passphrase: String,
        addr: String,
    },
}

/// What the platform's radio code should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WfdCommand {
    /// Start a group as its owner, then call [`WifiDirectHandle::hosting_ready`].
    StartHosting,
    StopHosting,
    /// Join this group, then call [`WifiDirectHandle::joined`].
    Join {
        ssid: String,
        passphrase: String,
    },
    Leave,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Note {
    HostReady {
        ssid: String,
        passphrase: String,
        ip: IpAddr,
    },
    HostGone,
    Joined(bool),
    Left,
}

#[derive(Default)]
struct Ctl {
    caps: (bool, bool),
    commands: Vec<WfdCommand>,
    notes: Vec<Note>,
    status: String,
}

struct Shared {
    ctl: Mutex<Ctl>,
    ready: Condvar,
}

/// What the platform's Wi-Fi Direct code holds.
#[derive(Clone)]
pub struct WifiDirectHandle {
    shared: Arc<Shared>,
}

impl WifiDirectHandle {
    /// What the radio can do now. `join` should be false if joining a group
    /// would cut the device off its current Wi-Fi network.
    pub fn set_caps(&self, host: bool, join: bool) {
        self.shared.ctl.lock().unwrap().caps = (host, join);
    }

    /// Whether the radio can host or join at all right now.
    pub fn usable(&self) -> bool {
        let (h, j) = self.shared.ctl.lock().unwrap().caps;
        h || j
    }

    /// Commands since the last call, waiting up to `wait` for one.
    pub fn take_commands(&self, wait: Duration) -> Vec<WfdCommand> {
        let mut g = self.shared.ctl.lock().unwrap();
        if g.commands.is_empty() && !wait.is_zero() {
            g = self.shared.ready.wait_timeout(g, wait).unwrap().0;
        }
        std::mem::take(&mut g.commands)
    }

    /// The group is up. `ip` is this device's address in it.
    pub fn hosting_ready(&self, ssid: &str, passphrase: &str, ip: &str) {
        let Ok(ip) = ip.parse() else {
            return self.hosting_stopped();
        };
        self.note(Note::HostReady {
            ssid: ssid.into(),
            passphrase: passphrase.into(),
            ip,
        });
    }

    /// The group couldn't start, or has closed.
    pub fn hosting_stopped(&self) {
        self.note(Note::HostGone);
    }

    /// Joining finished (or failed).
    pub fn joined(&self, ok: bool) {
        self.note(Note::Joined(ok));
    }

    /// The device left the group (or was dropped from it).
    pub fn left(&self) {
        self.note(Note::Left);
    }

    /// A line for the UI: "hosting a group", "joined a group", "".
    pub fn status(&self) -> String {
        self.shared.ctl.lock().unwrap().status.clone()
    }

    fn note(&self, n: Note) {
        self.shared.ctl.lock().unwrap().notes.push(n);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    Idle,
    StartingHost {
        since: u64,
    },
    Hosting {
        ssid: String,
        passphrase: String,
        addr: SocketAddr,
        idle_since: Option<u64>,
    },
    Joining {
        ssid: String,
        addr: SocketAddr,
        since: u64,
    },
    Joined {
        ssid: String,
        addr: SocketAddr,
        idle_since: Option<u64>,
    },
}

#[derive(Default)]
struct PeerInfo {
    caps: Option<(bool, bool)>,
    told_caps: bool,
}

/// The service's side: makes every decision.
pub struct WifiDirect {
    shared: Arc<Shared>,
    lan: LanHandle,
    port: u16,
    role: Role,
    peers: HashMap<NeighborId, PeerInfo>,
    waiting: HashSet<NeighborId>,
    failed: HashMap<String, u64>,
    last_check: u64,
}

/// Starts the TCP side of Wi-Fi Direct. Add the transport to the service
/// with [`crate::service::Service::add_transport`], then hand the
/// [`WifiDirect`] to [`crate::service::Service::enable_wifi_direct`] and the
/// handle to the platform's radio code.
pub fn start() -> io::Result<(LanTransport, WifiDirect, WifiDirectHandle)> {
    let cfg = |port| LanConfig {
        listen_port: port,
        discovery: false,
        kind: TransportKind::WifiDirect,
        ..LanConfig::default()
    };
    let t = LanTransport::start(cfg(WFD_PORT)).or_else(|_| LanTransport::start(cfg(0)))?;
    let shared = Arc::new(Shared {
        ctl: Mutex::new(Ctl::default()),
        ready: Condvar::new(),
    });
    let wfd = WifiDirect {
        shared: shared.clone(),
        lan: t.handle(),
        port: t.local_port(),
        role: Role::Idle,
        peers: HashMap::new(),
        waiting: HashSet::new(),
        failed: HashMap::new(),
        last_check: 0,
    };
    Ok((t, wfd, WifiDirectHandle { shared }))
}

fn valid_offer(ssid: &str, passphrase: &str, addr: &str) -> Option<SocketAddr> {
    if !ssid.starts_with("DIRECT-") || ssid.len() > 32 || !(8..=63).contains(&passphrase.len()) {
        return None;
    }
    let a: SocketAddr = addr.parse().ok()?;
    // Groups use private addresses; anything else is someone being clever.
    let private = match a.ip() {
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.is_loopback(),
        IpAddr::V6(v) => (v.segments()[0] & 0xffc0) == 0xfe80,
    };
    (private && a.port() != 0).then_some(a)
}

/// What a step of the coordinator wants sent.
pub type Outbox = Vec<(NeighborId, WfdMsg)>;

impl WifiDirect {
    fn caps(&self) -> (bool, bool) {
        self.shared.ctl.lock().unwrap().caps
    }

    fn command(&self, c: WfdCommand) {
        self.shared.ctl.lock().unwrap().commands.push(c);
        self.shared.ready.notify_all();
    }

    fn set_status(&self) {
        let s = match &self.role {
            Role::Idle => "",
            Role::StartingHost { .. } => "starting a group",
            Role::Hosting { .. } => "hosting a group",
            Role::Joining { .. } => "joining a group",
            Role::Joined { .. } => "in a group",
        };
        self.shared.ctl.lock().unwrap().status = s.into();
    }

    fn offer(&self) -> Option<WfdMsg> {
        match &self.role {
            Role::Hosting {
                ssid,
                passphrase,
                addr,
                ..
            } => Some(WfdMsg::Offer {
                ssid: ssid.clone(),
                passphrase: passphrase.clone(),
                addr: addr.to_string(),
            }),
            _ => None,
        }
    }

    /// A neighbour came up over Bluetooth with no fast route: tell it what we can do.
    pub fn neighbor_up(&mut self, n: NeighborId) -> Outbox {
        let (host, join) = self.caps();
        let p = self.peers.entry(n).or_default();
        if !host && !join {
            return vec![];
        }
        p.told_caps = true;
        vec![(n, WfdMsg::Caps { host, join })]
    }

    pub fn neighbor_down(&mut self, n: &NeighborId) {
        self.peers.remove(n);
        self.waiting.remove(n);
    }

    /// A message from a neighbour (only accepted over Bluetooth).
    pub fn receive(
        &mut self,
        from: NeighborId,
        msg: WfdMsg,
        me: &NeighborId,
        has_fast: bool,
        now: u64,
    ) -> Outbox {
        if has_fast {
            return vec![];
        }
        match msg {
            WfdMsg::Caps { host, join } => {
                let mut out = Vec::new();
                let p = self.peers.entry(from).or_default();
                p.caps = Some((host, join));
                if !p.told_caps {
                    out.extend(self.neighbor_up(from));
                }
                out.extend(self.decide(from, me, now));
                out
            }
            WfdMsg::Offer {
                ssid,
                passphrase,
                addr,
            } => {
                let Some(addr) = valid_offer(&ssid, &passphrase, &addr) else {
                    return vec![];
                };
                if !self.caps().1 {
                    return vec![];
                }
                match &self.role {
                    Role::Idle => {
                        if self
                            .failed
                            .get(&ssid)
                            .is_some_and(|t| now.saturating_sub(*t) < RETRY_SECS)
                        {
                            return vec![];
                        }
                        self.command(WfdCommand::Join {
                            ssid: ssid.clone(),
                            passphrase,
                        });
                        self.role = Role::Joining {
                            ssid,
                            addr,
                            since: now,
                        };
                        self.set_status();
                    }
                    Role::Joined { ssid: mine, .. } if *mine == ssid => self.lan.connect(addr),
                    _ => {}
                }
                vec![]
            }
        }
    }

    fn decide(&mut self, n: NeighborId, me: &NeighborId, now: u64) -> Outbox {
        let (host, join) = self.caps();
        let Some((their_host, their_join)) = self.peers.get(&n).and_then(|p| p.caps) else {
            return vec![];
        };
        match &self.role {
            Role::Hosting { .. } if their_join => {
                self.offer().map(|o| vec![(n, o)]).unwrap_or_default()
            }
            Role::StartingHost { .. } if their_join => {
                self.waiting.insert(n);
                vec![]
            }
            Role::Idle => {
                let i_host = host && their_join && (!their_host || !join || me > &n);
                if i_host {
                    self.command(WfdCommand::StartHosting);
                    self.role = Role::StartingHost { since: now };
                    self.waiting.insert(n);
                    self.set_status();
                }
                vec![]
            }
            _ => vec![],
        }
    }

    /// Background work, once per service tick. `neighbors` are the current
    /// neighbours with whether each has a fast route.
    pub fn tick(&mut self, now: u64, neighbors: &[(NeighborId, bool)], me: &NeighborId) -> Outbox {
        let mut out = Vec::new();
        let notes = std::mem::take(&mut self.shared.ctl.lock().unwrap().notes);
        for note in notes {
            match (note, &self.role) {
                (
                    Note::HostReady {
                        ssid,
                        passphrase,
                        ip,
                    },
                    Role::StartingHost { .. } | Role::Hosting { .. },
                ) => {
                    let addr = SocketAddr::new(ip, self.port);
                    self.role = Role::Hosting {
                        ssid,
                        passphrase,
                        addr,
                        idle_since: None,
                    };
                    let offer = self.offer().unwrap();
                    for n in self.waiting.drain() {
                        out.push((n, offer.clone()));
                    }
                }
                (Note::HostReady { .. }, _) => self.command(WfdCommand::StopHosting),
                (Note::HostGone, Role::StartingHost { .. } | Role::Hosting { .. }) => {
                    self.role = Role::Idle;
                    self.waiting.clear();
                }
                (Note::Joined(true), Role::Joining { ssid, addr, .. }) => {
                    let (ssid, addr) = (ssid.clone(), *addr);
                    self.lan.connect(addr);
                    self.role = Role::Joined {
                        ssid,
                        addr,
                        idle_since: None,
                    };
                }
                (Note::Joined(false), Role::Joining { ssid, .. }) => {
                    self.failed.insert(ssid.clone(), now);
                    self.role = Role::Idle;
                }
                (Note::Left, Role::Joining { .. } | Role::Joined { .. }) => {
                    self.lan.disconnect_all();
                    self.role = Role::Idle;
                }
                _ => {}
            }
        }

        let links = self.lan.link_count();
        match &mut self.role {
            Role::StartingHost { since } if now.saturating_sub(*since) > HOST_TIMEOUT_SECS => {
                self.command(WfdCommand::StopHosting);
                self.role = Role::Idle;
                self.waiting.clear();
            }
            Role::Joining { ssid, since, .. } if now.saturating_sub(*since) > JOIN_TIMEOUT_SECS => {
                self.failed.insert(ssid.clone(), now);
                self.command(WfdCommand::Leave);
                self.role = Role::Idle;
            }
            Role::Hosting { idle_since, .. } => {
                if links > 0 || !self.waiting.is_empty() {
                    *idle_since = None;
                } else if idle_since.is_none() {
                    *idle_since = Some(now);
                } else if idle_since.is_some_and(|t| now.saturating_sub(t) > HOST_IDLE_SECS) {
                    self.command(WfdCommand::StopHosting);
                    self.role = Role::Idle;
                }
            }
            Role::Joined {
                idle_since, addr, ..
            } => {
                if links > 0 {
                    *idle_since = None;
                } else if idle_since.is_none() {
                    *idle_since = Some(now);
                    let a = *addr;
                    self.lan.connect(a); // the first dial may have raced the network coming up
                } else if idle_since.is_some_and(|t| now.saturating_sub(t) > JOIN_IDLE_SECS) {
                    self.command(WfdCommand::Leave);
                    self.role = Role::Idle;
                }
            }
            _ => {}
        }

        // Forget people who left, and now and then look again at those
        // still only on Bluetooth (they may be able to join now).
        let here: HashSet<NeighborId> = neighbors.iter().map(|(n, _)| *n).collect();
        self.peers.retain(|n, _| here.contains(n));
        self.waiting.retain(|n| here.contains(n));
        self.failed
            .retain(|_, t| now.saturating_sub(*t) < RETRY_SECS);
        if now.saturating_sub(self.last_check) >= RECHECK_SECS {
            self.last_check = now;
            for (n, fast) in neighbors {
                if *fast {
                    continue;
                }
                if self.peers.get(n).is_none_or(|p| p.caps.is_none()) {
                    if let Some(p) = self.peers.get_mut(n) {
                        p.told_caps = false;
                    }
                    out.extend(self.neighbor_up(*n));
                } else {
                    out.extend(self.decide(*n, me, now));
                }
            }
        }
        self.set_status();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_are_checked() {
        assert!(valid_offer("DIRECT-tl-ab12", "correcthorse", "192.168.49.1:47655").is_some());
        assert!(valid_offer("Home WiFi", "correcthorse", "192.168.49.1:47655").is_none());
        assert!(valid_offer("DIRECT-x", "short", "192.168.49.1:47655").is_none());
        assert!(valid_offer("DIRECT-x", "correcthorse", "8.8.8.8:47655").is_none());
        assert!(valid_offer("DIRECT-x", "correcthorse", "203.0.113.9:47655").is_none());
        assert!(valid_offer("DIRECT-x", "correcthorse", "192.168.49.1:0").is_none());
        assert!(valid_offer("DIRECT-x", "correcthorse", "not an address").is_none());
    }
}
