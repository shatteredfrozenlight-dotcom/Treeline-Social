//! Signature stand-in for type-checking the Windows radio code. Mirrors
//! the parts of treeline_net that the radio code calls.
pub mod bluetooth {
    #[derive(Clone)]
    pub struct BluetoothHandle;
    impl BluetoothHandle {
        pub fn token(&self) -> [u8; 4] { [0; 4] }
        pub fn should_connect(&self, _t: &[u8]) -> bool { false }
        pub fn has_room(&self) -> bool { true }
        pub fn set_available(&self, _on: bool) {}
        pub fn connected(&self, _p: u64, _mtu: u16) -> bool { true }
        pub fn set_mtu(&self, _p: u64, _mtu: u16) {}
        pub fn disconnected(&self, _p: u64) {}
        pub fn received(&self, _p: u64, _c: &[u8]) {}
        pub fn next_chunk(&self, _p: u64) -> Option<Vec<u8>> { None }
    }
}
pub mod wifi_direct {
    use std::time::Duration;
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum WfdCommand { StartHosting, StopHosting, Join { ssid: String, passphrase: String }, Leave }
    #[derive(Clone)]
    pub struct WifiDirectHandle;
    impl WifiDirectHandle {
        pub fn set_caps(&self, _h: bool, _j: bool) {}
        pub fn take_commands(&self, _w: Duration) -> Vec<WfdCommand> { vec![] }
        pub fn hosting_ready(&self, _s: &str, _p: &str, _ip: &str) {}
        pub fn hosting_stopped(&self) {}
        pub fn joined(&self, _ok: bool) {}
        pub fn left(&self) {}
        pub fn status(&self) -> String { String::new() }
    }
}
