//! Bluetooth LE on Windows (WinRT).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use treeline_net::bluetooth::BluetoothHandle;
use windows::core::{IInspectable, Result};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCharacteristicProperties, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattLocalCharacteristic, GattLocalCharacteristicParameters, GattProtectionLevel,
    GattServiceProvider, GattServiceProviderAdvertisingParameters, GattSession, GattSubscribedClient,
    GattValueChangedEventArgs, GattWriteOption, GattWriteRequestedEventArgs,
};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothError, BluetoothLEDevice};
use windows::Foundation::TypedEventHandler;

use super::{from_buffer, service_le_bytes, to_buffer, RX, SERVICE, TX};
use crate::Notes;

const PUMP: Duration = Duration::from_millis(15);
const REDIAL_AFTER: Duration = Duration::from_secs(8);
/// Advertisement data type: service data with a 128-bit UUID.
const AD_SERVICE_DATA_128: u8 = 0x21;

#[derive(Default)]
struct State {
    /// Devices connected to our GATT server, by WinRT device id.
    inbound: HashMap<String, (u64, GattSubscribedClient)>,
    /// Devices we connected to, by Bluetooth address.
    out: HashMap<u64, u64>,
    dialing: HashSet<u64>,
    closed_at: HashMap<u64, Instant>,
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

pub fn run(bt: BluetoothHandle, notes: Notes) {
    loop {
        match run_once(&bt, &notes) {
            Ok(()) => {}
            Err(e) => notes.set("bluetooth", &format!("Bluetooth: {}", e.message())),
        }
        bt.set_available(false);
        std::thread::sleep(Duration::from_secs(10));
    }
}

fn run_once(bt: &BluetoothHandle, notes: &Notes) -> Result<()> {
    let state: Shared = Arc::new(Mutex::new(State::default()));

    // ---- The GATT server ----
    let created = GattServiceProvider::CreateAsync(SERVICE)?.join()?;
    if created.Error()? != BluetoothError::Success {
        notes.set(
            "bluetooth",
            match created.Error()? {
                BluetoothError::RadioNotAvailable => "Bluetooth is off.",
                BluetoothError::NotSupported => "This PC's Bluetooth can't share a service (Bluetooth LE peripheral mode).",
                BluetoothError::DisabledByPolicy | BluetoothError::DisabledByUser => "Bluetooth is turned off for apps.",
                _ => "Bluetooth couldn't start.",
            },
        );
        return Ok(());
    }
    let provider = created.ServiceProvider()?;
    let service = provider.Service()?;

    let p = GattLocalCharacteristicParameters::new()?;
    p.SetCharacteristicProperties(GattCharacteristicProperties::Write | GattCharacteristicProperties::WriteWithoutResponse)?;
    p.SetWriteProtectionLevel(GattProtectionLevel::Plain)?;
    let rx = service.CreateCharacteristicAsync(RX, &p)?.join()?.Characteristic()?;

    let p = GattLocalCharacteristicParameters::new()?;
    p.SetCharacteristicProperties(GattCharacteristicProperties::Notify)?;
    p.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
    let tx = service.CreateCharacteristicAsync(TX, &p)?.join()?.Characteristic()?;

    // Someone wrote a chunk to RX.
    {
        let (st, bt) = (state.clone(), bt.clone());
        rx.WriteRequested(&TypedEventHandler::<GattLocalCharacteristic, GattWriteRequestedEventArgs>::new(
            move |_, args| {
                let args = args.ok()?;
                let deferral = args.GetDeferral()?;
                let who = args.Session()?.DeviceId()?.Id()?.to_string();
                let req = args.GetRequestAsync()?.join()?;
                let value = from_buffer(&req.Value()?)?;
                let peer = lock(&st).inbound.get(&who).map(|(p, _)| *p);
                if let Some(p) = peer {
                    bt.received(p, &value);
                }
                if req.Option()? == GattWriteOption::WriteWithResponse {
                    req.Respond()?;
                }
                deferral.Complete()?;
                Ok(())
            },
        ))?;
    }

    // Devices subscribing to TX (and going away).
    {
        let (st, bt) = (state.clone(), bt.clone());
        tx.SubscribedClientsChanged(&TypedEventHandler::<GattLocalCharacteristic, IInspectable>::new(move |sender, _| {
            let sender = sender.ok()?;
            let clients = sender.SubscribedClients()?;
            let mut now: HashMap<String, GattSubscribedClient> = HashMap::new();
            for i in 0..clients.Size()? {
                let c = clients.GetAt(i)?;
                now.insert(c.Session()?.DeviceId()?.Id()?.to_string(), c);
            }
            let mut s = lock(&st);
            let gone: Vec<String> = s.inbound.keys().filter(|k| !now.contains_key(*k)).cloned().collect();
            for k in gone {
                if let Some((id, _)) = s.inbound.remove(&k) {
                    bt.disconnected(id);
                }
            }
            for (k, c) in now {
                if s.inbound.contains_key(&k) {
                    continue;
                }
                let id = s.new_id();
                // MaxNotificationSize is the payload; the engine wants the ATT MTU.
                let mtu = c.MaxNotificationSize().unwrap_or(20).saturating_add(3);
                if bt.connected(id, mtu) {
                    s.inbound.insert(k, (id, c));
                }
            }
            Ok(())
        }))?;
    }

    // Advertise our token. No name, nothing that identifies you.
    let ap = GattServiceProviderAdvertisingParameters::new()?;
    ap.SetIsConnectable(true)?;
    ap.SetIsDiscoverable(true)?;
    ap.SetServiceData(&to_buffer(&bt.token())?)?;
    provider.StartAdvertisingWithParameters(&ap)?;

    // ---- Finding others and connecting out ----
    let (found_tx, found_rx) = channel::<(u64, Vec<u8>)>();
    let watcher = BluetoothLEAdvertisementWatcher::new()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Passive)?;
    watcher.Received(&TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementReceivedEventArgs>::new(
        move |_, args| {
            let args = args.ok()?;
            let sections = args.Advertisement()?.DataSections()?;
            let want = service_le_bytes();
            for i in 0..sections.Size()? {
                let s = sections.GetAt(i)?;
                if s.DataType()? != AD_SERVICE_DATA_128 {
                    continue;
                }
                let d = from_buffer(&s.Data()?)?;
                if d.len() == 20 && d[..16] == want {
                    let _ = found_tx.send((args.BluetoothAddress()?, d[16..].to_vec()));
                }
            }
            Ok(())
        },
    ))?;
    watcher.Start()?;
    bt.set_available(true);
    notes.set("bluetooth", "");

    let mut last_check = Instant::now();
    loop {
        // Chunks for devices connected to our server.
        let inbound: Vec<(u64, GattSubscribedClient)> = lock(&state).inbound.values().cloned().collect();
        for (id, client) in inbound {
            while let Some(c) = bt.next_chunk(id) {
                let ok = tx
                    .NotifyValueForSubscribedClientAsync(&to_buffer(&c)?, &client)
                    .and_then(|op| op.join())
                    .and_then(|r| r.Status())
                    .is_ok_and(|s| s == GattCommunicationStatus::Success);
                if !ok {
                    break; // the next SubscribedClientsChanged tidies up
                }
            }
        }
        // Devices we've heard advertising.
        while let Ok((addr, token)) = found_rx.try_recv() {
            maybe_dial(addr, &token, bt, &state);
        }
        if last_check.elapsed() > Duration::from_secs(5) {
            last_check = Instant::now();
            if provider.AdvertisementStatus().is_err() {
                notes.set("bluetooth", "Bluetooth stopped.");
                let _ = watcher.Stop();
                return Ok(());
            }
        }
        std::thread::sleep(PUMP);
    }
}

fn maybe_dial(addr: u64, token: &[u8], bt: &BluetoothHandle, state: &Shared) {
    {
        let mut s = lock(state);
        if s.out.contains_key(&addr) || s.dialing.contains(&addr) {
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
    std::thread::spawn(move || {
        let id = lock(&state).new_id();
        let r = connect_out(addr, id, &bt, &state);
        let mut s = lock(&state);
        s.dialing.remove(&addr);
        s.out.remove(&addr);
        s.closed_at.insert(addr, Instant::now());
        drop(s);
        if r.is_ok() {
            bt.disconnected(id);
        }
    });
}

/// Connects to one device and moves chunks until the link drops.
/// Returns Ok once the link had been up (so the caller reports it closed).
fn connect_out(addr: u64, id: u64, bt: &BluetoothHandle, state: &Shared) -> std::result::Result<(), ()> {
    let open = || -> Result<Option<(BluetoothLEDevice, GattSession, GattCharacteristic, GattCharacteristic)>> {
        let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)?.join()?;
        let services = dev.GetGattServicesForUuidWithCacheModeAsync(SERVICE, BluetoothCacheMode::Uncached)?.join()?;
        if services.Status()? != GattCommunicationStatus::Success || services.Services()?.Size()? == 0 {
            return Ok(None);
        }
        let svc = services.Services()?.GetAt(0)?;
        let rxs = svc.GetCharacteristicsForUuidAsync(RX)?.join()?.Characteristics()?;
        let txs = svc.GetCharacteristicsForUuidAsync(TX)?.join()?.Characteristics()?;
        if rxs.Size()? == 0 || txs.Size()? == 0 {
            return Ok(None);
        }
        let session = GattSession::FromDeviceIdAsync(&dev.BluetoothDeviceId()?)?.join()?;
        session.SetMaintainConnection(true)?;
        Ok(Some((dev, session, rxs.GetAt(0)?, txs.GetAt(0)?)))
    };
    let Ok(Some((dev, session, rx, tx))) = open() else { return Err(()) };

    let closed = Arc::new(AtomicBool::new(false));
    let subscribe = || -> Result<bool> {
        {
            let bt = bt.clone();
            tx.ValueChanged(&TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(move |_, a| {
                let a = a.ok()?;
                bt.received(id, &from_buffer(&a.CharacteristicValue()?)?);
                Ok(())
            }))?;
        }
        {
            let closed = closed.clone();
            dev.ConnectionStatusChanged(&TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(move |d, _| {
                if d.ok()?.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected {
                    closed.store(true, Ordering::Relaxed);
                }
                Ok(())
            }))?;
        }
        let st = tx
            .WriteClientCharacteristicConfigurationDescriptorAsync(GattClientCharacteristicConfigurationDescriptorValue::Notify)?
            .join()?;
        Ok(st == GattCommunicationStatus::Success)
    };
    if !subscribe().unwrap_or(false) {
        let _ = session.Close();
        let _ = dev.Close();
        return Err(());
    }
    let mtu = session.MaxPduSize().unwrap_or(23);
    lock(state).out.insert(addr, id);
    if !bt.connected(id, mtu) {
        let _ = session.Close();
        let _ = dev.Close();
        return Err(());
    }
    'link: while !closed.load(Ordering::Relaxed) {
        while let Some(c) = bt.next_chunk(id) {
            let ok = to_buffer(&c)
                .and_then(|b| rx.WriteValueWithResultAndOptionAsync(&b, GattWriteOption::WriteWithResponse))
                .and_then(|op| op.join())
                .and_then(|r| r.Status())
                .is_ok_and(|s| s == GattCommunicationStatus::Success);
            if !ok {
                break 'link;
            }
        }
        std::thread::sleep(PUMP);
    }
    let _ = session.Close();
    let _ = dev.Close();
    Ok(())
}
