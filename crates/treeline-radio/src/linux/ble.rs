//! Bluetooth LE on Linux, through BlueZ (the standard Linux Bluetooth stack).
//!
//! The same GATT service as Android and Windows. BlueZ sends a notification
//! to every subscribed device at once, so this computer serves only one
//! incoming link; the engine gives Linux "low" tokens so that it is normally
//! the side that connects out (see `treeline_net::bluetooth`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bluer::adv::{Advertisement, Type as AdvType};
use bluer::gatt::local::{
    characteristic_control, Application, Characteristic, CharacteristicControlEvent, CharacteristicNotify,
    CharacteristicNotifyMethod, CharacteristicWrite, CharacteristicWriteMethod, ReqError, Service,
};
use bluer::gatt::{CharacteristicReader, CharacteristicWriter};
use bluer::{Adapter, AdapterEvent, Address, Device, DiscoveryFilter, DiscoveryTransport, Session};
use futures::{pin_mut, FutureExt, StreamExt};
use treeline_net::bluetooth::{self, BluetoothHandle};
use uuid::Uuid;

use crate::Notes;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const REDIAL_AFTER: Duration = Duration::from_secs(8);
const PUMP: Duration = Duration::from_millis(15);

#[derive(Default)]
struct State {
    /// Links we dialed, by device.
    out: HashMap<Address, u64>,
    /// The one incoming link (see the module docs).
    inbound: Option<(Address, u64)>,
    dialing: HashSet<Address>,
    closed_at: HashMap<Address, std::time::Instant>,
    next: u64,
}

impl State {
    fn new_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

type Shared = Arc<Mutex<State>>;

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

fn uuid(s: &str) -> Uuid {
    s.parse().expect("valid UUID constant")
}

fn explain(e: &bluer::Error) -> String {
    use bluer::ErrorKind::*;
    match &e.kind {
        NotFound => "No Bluetooth adapter found.".into(),
        NotReady => "Bluetooth is off.".into(),
        NotAuthorized | NotPermitted => "Bluetooth isn't allowed for this user (check BlueZ permissions).".into(),
        _ if e.message.contains("ServiceUnknown") || e.message.contains("bluez") || e.message.contains("system_bus_socket") => {
            "The Bluetooth service isn't running on this computer (install or start bluez).".into()
        }
        _ => format!("Bluetooth: {}", e.message),
    }
}

/// Runs for the life of the app, restarting when the adapter comes and goes.
pub async fn run(bt: BluetoothHandle, notes: Notes) {
    loop {
        if let Err(e) = run_once(&bt, &notes).await {
            notes.set("bluetooth", &explain(&e));
        }
        bt.set_available(false);
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

async fn run_once(bt: &BluetoothHandle, notes: &Notes) -> bluer::Result<()> {
    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    while !adapter.is_powered().await? {
        notes.set("bluetooth", "Bluetooth is off.");
        bt.set_available(false);
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    let state: Shared = Arc::new(Mutex::new(State::default()));
    let service = uuid(bluetooth::SERVICE_UUID);

    // The GATT server: others write chunks to RX; we notify chunks on TX.
    let (tx_ctl, tx_handle) = characteristic_control();
    let write_fn = {
        let (st, bt) = (state.clone(), bt.clone());
        CharacteristicWriteMethod::Fun(Box::new(move |value, req| {
            let (st, bt) = (st.clone(), bt.clone());
            async move {
                let peer = lock(&st).inbound.filter(|(a, _)| *a == req.device_address).map(|(_, p)| p);
                match peer {
                    Some(p) if req.offset == 0 => {
                        bt.received(p, &value);
                        Ok(())
                    }
                    _ => Err(ReqError::NotPermitted),
                }
            }
            .boxed()
        }))
    };
    let app = Application {
        services: vec![Service {
            uuid: service,
            primary: true,
            characteristics: vec![
                Characteristic {
                    uuid: uuid(bluetooth::RX_UUID),
                    write: Some(CharacteristicWrite {
                        write: true,
                        write_without_response: true,
                        method: write_fn,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                Characteristic {
                    uuid: uuid(bluetooth::TX_UUID),
                    notify: Some(CharacteristicNotify {
                        notify: true,
                        method: CharacteristicNotifyMethod::Io,
                        ..Default::default()
                    }),
                    control_handle: tx_handle,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let _app = adapter.serve_gatt_application(app).await?;

    // Advertise our token. No name, nothing that identifies you.
    let adv = Advertisement {
        advertisement_type: AdvType::Peripheral,
        service_data: [(service, bt.token().to_vec())].into_iter().collect(),
        discoverable: Some(true),
        ..Default::default()
    };
    let _adv = match adapter.advertise(adv).await {
        Ok(h) => Some(h),
        Err(e) => {
            notes.set("bluetooth", &format!("This adapter can't advertise ({}); it can still find others.", e.message));
            None
        }
    };

    adapter
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            duplicate_data: false,
            ..Default::default()
        })
        .await?;
    let events = adapter.discover_devices_with_changes().await?;
    pin_mut!(events);
    pin_mut!(tx_ctl);
    bt.set_available(true);
    if _adv.is_some() {
        notes.set("bluetooth", "");
    }
    let mut check = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            ev = events.next() => match ev {
                Some(AdapterEvent::DeviceAdded(addr)) => maybe_dial(&adapter, addr, service, bt, &state).await,
                Some(_) => {}
                None => return Ok(()),
            },
            ctl = tx_ctl.next() => match ctl {
                Some(CharacteristicControlEvent::Notify(w)) => inbound(w, bt, &state),
                Some(_) => {}
                None => return Ok(()),
            },
            _ = check.tick() => {
                if !adapter.is_powered().await.unwrap_or(false) {
                    notes.set("bluetooth", "Bluetooth is off.");
                    return Ok(());
                }
            }
        }
    }
}

async fn maybe_dial(adapter: &Adapter, addr: Address, service: Uuid, bt: &BluetoothHandle, state: &Shared) {
    let Ok(device) = adapter.device(addr) else { return };
    let Ok(Some(data)) = device.service_data().await else { return };
    let Some(token) = data.get(&service) else { return };
    {
        let mut s = lock(state);
        if s.out.contains_key(&addr) || s.dialing.contains(&addr) || s.inbound.is_some_and(|(a, _)| a == addr) {
            return;
        }
        if s.closed_at.get(&addr).is_some_and(|t| t.elapsed() < REDIAL_AFTER) {
            return;
        }
        if !bt.should_connect(token) {
            return;
        }
        s.dialing.insert(addr);
    }
    let (bt, state) = (bt.clone(), state.clone());
    tokio::spawn(async move {
        let opened = tokio::time::timeout(CONNECT_TIMEOUT, open(&device, service)).await;
        let Ok(Ok((reader, writer))) = opened else {
            {
                let mut s = lock(&state);
                s.dialing.remove(&addr);
                s.closed_at.insert(addr, std::time::Instant::now());
            }
            let _ = device.disconnect().await;
            return;
        };
        let id = {
            let mut s = lock(&state);
            s.dialing.remove(&addr);
            let id = s.new_id();
            s.out.insert(addr, id);
            id
        };
        if bt.connected(id, writer.mtu().min(u16::MAX as usize) as u16) {
            link(id, Some(reader), writer, &bt).await;
            bt.disconnected(id);
        }
        {
            let mut s = lock(&state);
            s.out.remove(&addr);
            s.closed_at.insert(addr, std::time::Instant::now());
        }
        let _ = device.disconnect().await;
    });
}

/// Connects, finds the Treeline service, subscribes to TX and opens RX.
async fn open(device: &Device, service: Uuid) -> bluer::Result<(CharacteristicReader, CharacteristicWriter)> {
    if !device.is_connected().await? {
        device.connect().await?;
    }
    let rx_id = uuid(bluetooth::RX_UUID);
    let tx_id = uuid(bluetooth::TX_UUID);
    for s in device.services().await? {
        if s.uuid().await? != service {
            continue;
        }
        let (mut rx, mut tx) = (None, None);
        for c in s.characteristics().await? {
            let u = c.uuid().await?;
            if u == rx_id {
                rx = Some(c);
            } else if u == tx_id {
                tx = Some(c);
            }
        }
        if let (Some(rx), Some(tx)) = (rx, tx) {
            let reader = tx.notify_io().await?;
            let writer = rx.write_io().await?;
            return Ok((reader, writer));
        }
    }
    Err(bluer::Error { kind: bluer::ErrorKind::NotFound, message: "no Treeline service".into() })
}

/// Someone subscribed to our TX: that's the incoming link.
fn inbound(writer: CharacteristicWriter, bt: &BluetoothHandle, state: &Shared) {
    let addr = writer.device_address();
    let id = {
        let mut s = lock(state);
        if s.inbound.is_some() || s.out.contains_key(&addr) {
            return; // dropping the writer ends their session
        }
        let id = s.new_id();
        s.inbound = Some((addr, id));
        id
    };
    let (bt, state) = (bt.clone(), state.clone());
    tokio::spawn(async move {
        if bt.connected(id, writer.mtu().min(u16::MAX as usize) as u16) {
            link(id, None, writer, &bt).await;
            bt.disconnected(id);
        }
        let mut s = lock(&state);
        if s.inbound.is_some_and(|(_, p)| p == id) {
            s.inbound = None;
        }
    });
}

/// Moves chunks both ways until either side stops.
async fn link(id: u64, reader: Option<CharacteristicReader>, writer: CharacteristicWriter, bt: &BluetoothHandle) {
    let send = async {
        loop {
            while let Some(c) = bt.next_chunk(id) {
                if writer.send(&c).await.is_err() {
                    return;
                }
            }
            if writer.is_closed().unwrap_or(true) {
                return;
            }
            tokio::time::sleep(PUMP).await;
        }
    };
    match reader {
        Some(r) => {
            let recv = async {
                while let Ok(buf) = r.recv().await {
                    if buf.is_empty() {
                        break;
                    }
                    bt.received(id, &buf);
                }
            };
            tokio::select! {
                _ = send => {}
                _ = recv => {}
            }
        }
        None => send.await,
    }
}
