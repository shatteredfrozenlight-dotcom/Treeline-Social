//! Type-checks crates/treeline-radio/src/windows against the real WinRT
//! bindings from Linux (see README in this folder).
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Notes(Arc<Mutex<BTreeMap<String, String>>>);
impl Notes {
    pub fn set(&self, radio: &str, text: &str) {
        let mut g = self.0.lock().unwrap();
        if text.is_empty() { g.remove(radio); } else { g.insert(radio.into(), text.into()); }
    }
}

#[path = "../../../crates/treeline-radio/src/windows/mod.rs"]
pub mod windows_radio;
