//! Starts the desktop radios for a few seconds and prints what they report.
//! `cargo run -p treeline-radio --example radio_status`
fn main() {
    let (_t, bt) = treeline_net::bluetooth::BluetoothTransport::new_preferring_central();
    let (_w, _coord, wfd) = treeline_net::wifi_direct::start().expect("Wi-Fi Direct TCP");
    let notes = treeline_radio::start(bt, Some(wfd));
    std::thread::sleep(std::time::Duration::from_secs(4));
    for (radio, note) in notes.all() {
        println!("{radio}: {note}");
    }
}
