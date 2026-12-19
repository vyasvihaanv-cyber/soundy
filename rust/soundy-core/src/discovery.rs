//! LAN helpers: pick the laptop's address, answer discovery probes and build
//! the reply the phone expects. The socket loop lives in `soundyd`; the pure
//! address selection and payload shaping live here so they can be tested.

use std::net::Ipv4Addr;

use if_addrs::{get_if_addrs, IfAddr};
use serde::{Deserialize, Serialize};

pub const DISCOVERY_BASE_PORT: u16 = 4401;
pub const DISCOVERY_SPAN: u16 = 10;
pub const DISCOVERY_APP: &str = "soundy";

/// Reply sent back to a phone probe on UDP 4401-4410.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DiscoveryReply {
    pub app: String,
    pub name: String,
    pub version: Option<String>,
    pub port: u16,
    pub url: String,
}

/// The machine hostname, or "Soundy" when it cannot be read. Reads the usual
/// environment variables first (no extra native dependency needed).
pub fn hostname() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if let Ok(value) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "Soundy".to_string()
}

/// True when a UDP datagram looks like a Soundy discovery probe.
pub fn is_probe(bytes: &[u8]) -> bool {
    let end = bytes.len().min(160);
    String::from_utf8_lossy(&bytes[..end])
        .to_ascii_lowercase()
        .contains("soundy")
}

/// Builds the discovery reply for a probe that arrived from `remote`.
pub fn build_reply(remote: Ipv4Addr, port: u16, version: Option<&str>) -> DiscoveryReply {
    let host = address_for(remote);
    DiscoveryReply {
        app: DISCOVERY_APP.to_string(),
        name: hostname(),
        version: version.map(str::to_string),
        port,
        url: format!("http://{host}:{port}/mixer"),
    }
}

fn ipv4_interfaces() -> Vec<(String, Ipv4Addr, Ipv4Addr)> {
    let mut out = Vec::new();
    for iface in get_if_addrs().unwrap_or_default() {
        if let IfAddr::V4(v4) = iface.addr {
            out.push((iface.name, v4.ip, v4.netmask));
        }
    }
    out
}

fn is_usable(ip: Ipv4Addr) -> bool {
    !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified()
}

fn name_lower(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn is_virtual_name(lower: &str) -> bool {
    const SKIP: &[&str] = &[
        "vmware",
        "virtualbox",
        "vbox",
        "vethernet",
        "hyper-v",
        "hyperv",
        "wsl",
        "docker",
        "tailscale",
        "zerotier",
        "loopback",
        "veth",
    ];
    SKIP.iter().any(|needle| lower.contains(needle))
}

fn score(name_lower: &str, ip: Ipv4Addr) -> i32 {
    let mut score = 0;
    let octets = ip.octets();
    if octets[0] == 192 && octets[1] == 168 {
        score += 30;
    } else if octets[0] == 10 {
        score += 20;
    } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
        score += 10;
    }
    if ["wifi", "wi-fi", "wlan", "wireless", "ethernet"]
        .iter()
        .any(|needle| name_lower.contains(needle))
    {
        score += 5;
    }
    score
}

/// Picks the address the laptop should advertise (private LAN preferred).
pub fn lan_address() -> Ipv4Addr {
    let mut candidates: Vec<(i32, Ipv4Addr)> = Vec::new();
    for (name, ip, _mask) in ipv4_interfaces() {
        let lower = name_lower(&name);
        if is_virtual_name(&lower) || !is_usable(ip) {
            continue;
        }
        candidates.push((score(&lower, ip), ip));
    }
    // Stable sort keeps interface order for equal scores, like the Node code.
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.first().map(|(_, ip)| *ip).unwrap_or(Ipv4Addr::LOCALHOST)
}

/// Classifies a local network interface adapter into `"usb_tether"`,
/// `"bt_pan"`, `"wifi"`, `"ethernet"`, or `"other"`.
pub fn classify_interface_kind(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if [
        "bluetooth",
        "bnep",
        "bt-pan",
        "btpan",
        "personal area",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return "bt_pan";
    }
    if [
        "rndis",
        "remote ndis",
        "usb",
        "android",
        "apple mobile",
        "tether",
        "usb0",
        "enx",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return "usb_tether";
    }
    if ["wifi", "wi-fi", "wlan", "wireless"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return "wifi";
    }
    if ["ethernet", "eth", "lan", "realtek", "intel"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return "ethernet";
    }
    "other"
}

/// Returns all usable local IPv4 addresses (including USB-tethered RNDIS
/// adapters) sorted with private LAN / USB-tether interfaces first.
pub fn all_lan_addresses() -> Vec<(String, Ipv4Addr)> {
    all_lan_addresses_classified()
        .into_iter()
        .map(|(name, ip, _)| (name, ip))
        .collect()
}

/// Same as [`all_lan_addresses`] with interface classification (`usb_tether`,
/// `wifi`, `ethernet`, `other`).
pub fn all_lan_addresses_classified() -> Vec<(String, Ipv4Addr, &'static str)> {
    let mut candidates: Vec<(i32, String, Ipv4Addr, &'static str)> = Vec::new();
    for (name, ip, _mask) in ipv4_interfaces() {
        let lower = name_lower(&name);
        if is_virtual_name(&lower) || !is_usable(ip) {
            continue;
        }
        let kind = classify_interface_kind(&name);
        let boost = match kind {
            "usb_tether" => 8,
            "bt_pan" => 6,
            _ => 0,
        };
        candidates.push((score(&lower, ip) + boost, name, ip, kind));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates
        .into_iter()
        .map(|(_, name, ip, kind)| (name, ip, kind))
        .collect()
}

/// Picks the laptop's address that shares a subnet with the probing phone.
pub fn address_for(remote: Ipv4Addr) -> Ipv4Addr {
    let interfaces = ipv4_interfaces();
    let mut fallback: Option<Ipv4Addr> = None;
    let want = u32::from(remote);
    for (name, ip, mask) in &interfaces {
        if !is_usable(*ip) || is_virtual_name(name) {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(*ip);
        }
        let ip_bits = u32::from(*ip);
        let mask_bits = u32::from(*mask);
        if (ip_bits & mask_bits) == (want & mask_bits) {
            return *ip;
        }
    }
    fallback.or_else(|| {
        let lan = lan_address();
        if lan.is_unspecified() {
            Some(Ipv4Addr::LOCALHOST)
        } else {
            Some(lan)
        }
    })
    .unwrap_or(Ipv4Addr::LOCALHOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_detection_is_lenient_but_bounded() {
        assert!(is_probe(br#"{"soundy":"discover"}"#));
        assert!(is_probe(b"\x00SOUNDY probe"));
        assert!(!is_probe(b"hello"));
        assert!(!is_probe(&[b'x'; 400]));
    }

    #[test]
    fn reply_matches_the_legacy_contract() {
        let reply = build_reply(Ipv4Addr::new(192, 168, 1, 50), 4400, Some("0.3.0"));
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["app"], "soundy");
        assert_eq!(value["port"], 4400);
        assert!(value["url"].as_str().unwrap().ends_with(":4400/mixer"));
        assert!(value["name"].as_str().is_some());
        assert_eq!(value["version"], "0.3.0");
    }

    #[test]
    fn classifies_bt_pan_and_usb_tether_adapters() {
        assert_eq!(classify_interface_kind("Bluetooth Network Connection"), "bt_pan");
        assert_eq!(classify_interface_kind("bnep0"), "bt_pan");
        assert_eq!(classify_interface_kind("Remote NDIS based Internet Sharing Device"), "usb_tether");
        assert_eq!(classify_interface_kind("Wi-Fi"), "wifi");
    }

    #[test]
    fn address_selection_returns_usable_addresses() {
        let lan = lan_address();
        assert!(!lan.is_unspecified());
        let for_remote = address_for(Ipv4Addr::new(192, 168, 1, 77));
        assert!(!for_remote.is_unspecified());
        // Loopback can be chosen only when the machine has no LAN interface.
        assert!(!for_remote.is_link_local());
    }
}
