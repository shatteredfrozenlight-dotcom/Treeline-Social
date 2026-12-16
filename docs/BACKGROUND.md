# Running in the background

Treeline keeps sending, receiving and discovering when the app isn't on screen. The shared Rust `Service` (in `treeline-net`) does the work. Each platform's job is to keep it alive and to provide the radios it can't reach from Rust.

| Transport | What it's for | Who implements it |
|---|---|---|
| WLAN | Fastest; same Wi-Fi or wired network, plus relays | `treeline-net::lan` (done, tested on real sockets) |
| Wi-Fi Direct | Fast, phone to phone, no router needed | Android: `WifiP2pManager`. Windows: WinRT `WiFiDirect`. Linux: `wpa_supplicant` P2P, where the Wi-Fi chip supports it. |
| Bluetooth LE | Slow but always on and battery-friendly; used for discovery and text | Android: `BluetoothLeAdvertiser` / `BluetoothLeScanner` + GATT. Windows: WinRT Bluetooth LE. Linux: BlueZ over D-Bus. Frames are split with `treeline-net::fragment`. |

The link manager uses whichever link to a neighbour is best right now (WLAN, then Wi-Fi Direct, then Bluetooth), and falls back automatically when one drops. Text goes over any link. Photos, voice clips and files wait for a fast link (WLAN or Wi-Fi Direct), so they never crawl over Bluetooth.

## Android

Android only lets apps do this kind of work in the background through a **foreground service**. That comes with a small persistent notification ("Treeline is connected to 4 people nearby"), which is honest about what's running.

- **Service type:** `connectedDevice`. Since Android 14 the type must be declared in the manifest, along with the `FOREGROUND_SERVICE` and `FOREGROUND_SERVICE_CONNECTED_DEVICE` permissions.
- **Bluetooth:** `BLUETOOTH_SCAN` (declared `neverForLocation`), `BLUETOOTH_ADVERTISE` and `BLUETOOTH_CONNECT`. These form the "Nearby devices" permission the user grants once.
- **Wi-Fi Direct:** `NEARBY_WIFI_DEVICES` (declared `neverForLocation`) on Android 13+. Keep `ACCESS_FINE_LOCATION` with `maxSdkVersion="32"` for older phones. Treeline never uses Wi-Fi to work out location.
- **WLAN discovery:** Android drops multicast packets unless the app holds a `WifiManager.MulticastLock`, which needs `CHANGE_WIFI_MULTICAST_STATE`. Hold it only while the service runs.
- **Battery:**
  - Scan Bluetooth in bursts (bitchat uses adaptive duty cycling).
  - Send WLAN beacons every 3 s only while on Wi-Fi.
  - Optionally ask to be excluded from battery optimisation, with a clear explanation.
- **Start on boot:** a `BOOT_COMPLETED` receiver restarts the service if the user turned "Keep running" on.

## Windows

- **Startup:** runs as a tray app that starts at login. The Tauri window can close while the service keeps running.
- **Radios:** Bluetooth LE and Wi-Fi Direct through the WinRT APIs.
- **Firewall:** the first time Treeline listens for connections, Windows Firewall asks whether to allow it on private networks. That's the OS's own prompt, not an outside scanner looking at Treeline's data.

## Linux

- **Startup:** runs as a `systemd --user` service that starts at login, with the Tauri window as a front-end.
- **Bluetooth:** BlueZ over D-Bus. Advertising (peripheral mode) depends on the adapter, so test it early.
- **Wi-Fi Direct:** through `wpa_supplicant` or NetworkManager P2P. Many laptop Wi-Fi chips don't support it, so Linux devices will often use WLAN and Bluetooth only, and that's fine.

## Timestamps

Every post carries the author's **sent** time (signed, so it can't be changed in transit). Every device records its own **received** time when the post arrives. DMs also carry encrypted **delivery receipts**, so the sender sees "Sent 8:02 AM · Delivered 8:03 AM", or "Waiting for rowan to be in range" until it arrives.

Phones' clocks can be wrong. A post more than 5 minutes "in the future" is refused, and the app should show times in the reader's own time zone.
