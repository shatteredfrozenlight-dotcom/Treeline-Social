//! The WLAN transport keeps working when discovery can't, and says why.

use std::net::UdpSocket;
use std::time::Duration;

use treeline_net::lan::{LanConfig, LanTransport};

#[test]
fn a_busy_discovery_port_doesnt_stop_wlan() {
    // Another program holds the discovery port (without sharing it).
    let squatter = UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = squatter.local_addr().unwrap().port();
    let cfg = LanConfig { listen_port: 0, discovery_port: port, ..LanConfig::default() };
    let t = LanTransport::start(cfg).expect("WLAN still starts");
    let d = t.handle().diagnostics();
    assert!(d.listen_error.as_deref().is_some_and(|e| e.contains(&port.to_string())), "{d:?}");
}

#[test]
fn discovery_counts_what_it_sends() {
    let squatter = UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = squatter.local_addr().unwrap().port();
    drop(squatter);
    let cfg = LanConfig { listen_port: 0, discovery_port: port, beacon_interval: Duration::from_millis(50), ..LanConfig::default() };
    let t = LanTransport::start(cfg).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let d = t.handle().diagnostics();
    assert!(d.beacons_sent > 0, "{d:?}");
    assert!(d.listen_error.is_none(), "{d:?}");
}

#[test]
fn only_devices_on_the_local_network_may_link() {
    use std::net::IpAddr;
    use treeline_net::lan::is_local_peer;
    let ok = ["192.168.1.20", "10.0.0.7", "172.20.3.4", "169.254.9.9", "100.101.2.3", "127.0.0.1", "::ffff:192.168.0.5"];
    let no = ["8.8.8.8", "203.0.113.9", "100.128.0.1", "2001:db8::1", "::ffff:1.1.1.1"];
    for a in ok {
        assert!(is_local_peer(a.parse::<IpAddr>().unwrap()), "{a} should be allowed");
    }
    for a in no {
        assert!(!is_local_peer(a.parse::<IpAddr>().unwrap()), "{a} is out on the internet");
    }
}
