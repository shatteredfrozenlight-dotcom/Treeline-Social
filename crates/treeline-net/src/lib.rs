//! # treeline-net
//!
//! How Treeline devices find each other and talk, in the background, over
//! whatever is available: **Bluetooth LE**, **Wi-Fi Direct**, or the local
//! **WLAN**, and through relays on extended mesh networks.
//!
//! - [`link`]: the `Transport` trait and the `LinkManager` that uses the best
//!   available link to each neighbour and falls back automatically
//! - [`lan`]: the WLAN transport (multicast discovery + TCP), also used for relays
//! - [`bluetooth`]: the Bluetooth LE transport every platform's radio code plugs into
//! - [`wifi_direct`]: agreeing over Bluetooth to set up a Wi-Fi Direct group,
//!   then fast TCP links inside it
//! - [`fragment`]: splitting frames for Bluetooth's small packets
//! - [`frame`]: what neighbours say to each other
//! - [`service`]: the background service that ties the core, Shield and the
//!   links together
//! - [`mem`]: a simulated radio environment for tests
//!
//! Bluetooth and Wi-Fi Direct need each platform's own radio APIs. That code
//! (Kotlin on Android, BlueZ and NetworkManager on Linux, WinRT on Windows)
//! only moves bytes and runs commands; every decision is made here, so all
//! platforms behave the same.

pub mod bluetooth;
pub mod fragment;
pub mod frame;
pub mod guard;
pub mod lan;
pub mod link;
pub mod mem;
pub mod private_media;
pub mod service;
pub mod wifi_direct;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NetError {
    #[error("no link to that neighbour")]
    NoRoute,
    #[error("no fast link (Wi-Fi Direct or WLAN) to that neighbour")]
    NoFastRoute,
    #[error("frame too large")]
    TooLarge,
    #[error("could not encode or decode a frame")]
    Encoding,
}
