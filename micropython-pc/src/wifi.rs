//! `network.WLAN(network.STA_IF).scan()` on a PC: the access points the
//! PC's Wi-Fi card sees, asked from the system's own tool:
//!
//! - Linux: NetworkManager's `nmcli` (a fresh scan, as the user may ask for one)
//! - Windows: `netsh wlan show networks mode=bssid` (the last scan Windows made;
//!   Windows 11 asks for the location permission first)
//! - macOS: `system_profiler SPAirPortDataType -json` (no BSSIDs: macOS hides them,
//!   and since macOS 14 the names too, without the location permission)
//!
//! The signal comes as a percentage (Linux, Windows): it's turned back into
//! dBm the way the system made it, so `-67` means about the same as on a board.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::bridge::ABORT;

/// MicroPython's `network.AUTH_*` numbers.
const AUTH_OPEN: i64 = 0;
const AUTH_WEP: i64 = 1;
const AUTH_WPA: i64 = 2;
const AUTH_WPA2: i64 = 3;
const AUTH_WPA_WPA2: i64 = 4;
const AUTH_WPA2_ENTERPRISE: i64 = 5;
const AUTH_WPA3: i64 = 6;
const AUTH_WPA2_WPA3: i64 = 7;

/// One access point, as a board's `scan()` gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccessPoint {
    pub ssid: Vec<u8>,
    pub bssid: [u8; 6],
    pub channel: i64,
    pub rssi: i64,
    pub auth: i64,
}

/// Why a scan failed, for the message on stderr.
pub enum ScanError {
    Interrupted,
    Failed(String),
}

/// The access points around, in the order the system lists them.
pub fn scan() -> Result<Vec<AccessPoint>, ScanError> {
    if cfg!(target_os = "linux") {
        let fields = ["-t", "-e", "yes", "-f", "SSID,BSSID,CHAN,SIGNAL,SECURITY"];
        let list = |rescan: &str| {
            let mut args = fields.to_vec();
            args.extend(["device", "wifi", "list", "--rescan", rescan]);
            run("nmcli", &args)
        };
        // A rescan right after another one is refused: then the last results
        let out = list("yes").or_else(|err| match err {
            ScanError::Interrupted => Err(err),
            ScanError::Failed(_) => list("no"),
        })?;
        Ok(parse_nmcli(&out))
    } else if cfg!(windows) {
        Ok(parse_netsh(&run(
            "netsh",
            &["wlan", "show", "networks", "mode=bssid"],
        )?))
    } else if cfg!(target_os = "macos") {
        let out = run("system_profiler", &["SPAirPortDataType", "-json"])?;
        parse_system_profiler(&out).map_err(ScanError::Failed)
    } else {
        Err(ScanError::Failed(format!(
            "no Wi-Fi scan on {}",
            std::env::consts::OS
        )))
    }
}

/// A command's output; Ctrl-C stops it.
fn run(program: &str, args: &[&str]) -> Result<String, ScanError> {
    let failed = |what: String| ScanError::Failed(format!("{program}: {what}"));
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| failed(err.to_string()))?;
    // Read as it comes (a full pipe would stop the command)
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let status = loop {
        if ABORT.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ScanError::Interrupted);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(err) => return Err(failed(err.to_string())),
        }
    };
    let out = reader.join().unwrap_or_default();
    if !status.success() {
        let mut err = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut err);
        }
        let err = err.trim();
        return Err(failed(if err.is_empty() {
            status.to_string()
        } else {
            err.to_string()
        }));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// `aa:bb:cc:dd:ee:ff` (or with `-`), or `None`.
fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let mut mac = [0u8; 6];
    let mut parts = text.trim().split([':', '-']);
    for byte in &mut mac {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    parts.next().is_none().then_some(mac)
}

/// The security a system names, as an `AUTH_*` number.
fn auth_from_text(text: &str) -> i64 {
    let t = text.to_ascii_uppercase();
    let wpa3 = t.contains("WPA3") || t.contains("SAE");
    let wpa2 = t.contains("WPA2");
    // "WPA1", or "WPA" on its own (not the start of "WPA2"/"WPA3")
    let wpa1 = t.contains("WPA1")
        || t.match_indices("WPA")
            .any(|(i, _)| !matches!(t.as_bytes().get(i + 3), Some(b'2' | b'3')));
    if t.contains("802.1X") || t.contains("ENTERPRISE") || t.contains("EAP") {
        AUTH_WPA2_ENTERPRISE
    } else if wpa3 && wpa2 {
        AUTH_WPA2_WPA3
    } else if wpa3 {
        AUTH_WPA3
    } else if wpa2 && wpa1 {
        AUTH_WPA_WPA2
    } else if wpa2 {
        AUTH_WPA2
    } else if wpa1 {
        AUTH_WPA
    } else if t.contains("WEP") || t.contains("SHARED") {
        AUTH_WEP
    } else {
        AUTH_OPEN
    }
}

/// `nmcli -t -e yes -f SSID,BSSID,CHAN,SIGNAL,SECURITY device wifi list`:
/// one access point per line, fields split by `:`, a `:` in a field
/// escaped as `\:`.
fn parse_nmcli(out: &str) -> Vec<AccessPoint> {
    let mut found = Vec::new();
    for line in out.lines() {
        let mut fields = vec![String::new()];
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => fields.last_mut().unwrap().extend(chars.next()),
                ':' => fields.push(String::new()),
                c => fields.last_mut().unwrap().push(c),
            }
        }
        let [ssid, bssid, channel, signal, security] = &fields[..] else {
            continue;
        };
        let (Some(bssid), Ok(channel), Ok(signal)) =
            (parse_mac(bssid), channel.parse(), signal.parse::<i64>())
        else {
            continue;
        };
        found.push(AccessPoint {
            ssid: ssid.as_bytes().to_vec(),
            bssid,
            channel,
            // NetworkManager's percentage: -100 dBm (or less) is 0 %, -40 dBm 100 %
            rssi: -40 - (100 - signal.clamp(0, 100)) * 60 / 100,
            auth: auth_from_text(security),
        });
    }
    found
}

/// `netsh wlan show networks mode=bssid`: an `SSID n : name` block with the
/// authentication, then a `BSSID n : address` block per access point with
/// its signal (a percentage) and channel. Windows translates the other
/// labels, so they're told apart by their values.
fn parse_netsh(out: &str) -> Vec<AccessPoint> {
    let mut found: Vec<AccessPoint> = Vec::new();
    let mut ssid = Vec::new();
    let mut auth = AUTH_OPEN;
    // In an SSID's own lines (before its first BSSID)
    let mut header = false;
    // Whether the last access point's channel is still to come
    let mut channel_due = false;
    for line in out.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.starts_with("SSID") {
            ssid = value.as_bytes().to_vec();
            auth = AUTH_OPEN;
            header = true;
            channel_due = false;
        } else if key.starts_with("BSSID") {
            header = false;
            if let Some(bssid) = parse_mac(value) {
                found.push(AccessPoint {
                    ssid: ssid.clone(),
                    bssid,
                    channel: 0,
                    rssi: -100,
                    auth,
                });
                channel_due = true;
            }
        } else if header {
            // The SSID's lines: the authentication ("WPA2-Personal", ...) and
            // the encryption ("CCMP", "WEP", "None")
            let named = auth_from_text(value);
            if named != AUTH_OPEN && auth == AUTH_OPEN {
                auth = named;
            }
        } else if let Some(ap) = found.last_mut() {
            if let Some(percent) = value.strip_suffix('%') {
                // Windows' percentage: -100 dBm is 0 %, -50 dBm 100 %
                if let Ok(percent) = percent.trim().parse::<i64>() {
                    ap.rssi = percent.clamp(0, 100) / 2 - 100;
                }
            } else if let (true, Ok(channel)) = (channel_due, value.parse::<i64>()) {
                // The first number after the signal (then come the
                // "connected stations" and such)
                ap.channel = channel;
                channel_due = false;
            }
        }
    }
    found
}

/// `system_profiler SPAirPortDataType -json`: the networks of each Wi-Fi
/// interface, the one it's connected to first.
fn parse_system_profiler(out: &str) -> Result<Vec<AccessPoint>, String> {
    use serde_json::Value;
    let json: Value = serde_json::from_str(out).map_err(|err| format!("system_profiler: {err}"))?;
    let mut found = Vec::new();
    let interfaces = json["SPAirPortDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|item| {
            item["spairport_airport_interfaces"]
                .as_array()
                .into_iter()
                .flatten()
        });
    for interface in interfaces {
        let current = interface.get("spairport_current_network_information");
        let others = interface["spairport_airport_other_local_wireless_networks"]
            .as_array()
            .into_iter()
            .flatten();
        for network in current.into_iter().chain(others) {
            let text = |key: &str| match &network[key] {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            };
            // "-56 dBm / -92 dBm": the signal, then the noise
            let rssi = text("spairport_signal_noise")
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(-100);
            // "6 (2GHz, 20MHz)", or 6
            let channel = text("spairport_network_channel")
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            // "spairport_security_mode_wpa2_personal"
            let security = text("spairport_security_mode").replace('_', " ");
            found.push(AccessPoint {
                ssid: text("_name").into_bytes(),
                bssid: [0; 6],
                channel,
                rssi,
                auth: auth_from_text(&security),
            });
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmcli_terse_output() {
        let out = "PLAY Internet 4G LTE-C28B:F4\\:9F\\:F3\\:4A\\:C2\\:8B:1:100:WPA2\n\
                   :02\\:B5\\:13\\:01\\:52\\:C6:36:55:WPA1 WPA2\n\
                   a\\:b\\\\c:54\\:DB\\:A2\\:FB\\:37\\:00:13:0:\n\
                   Home:54\\:DB\\:A2\\:FB\\:37\\:01:6:70:WPA2 WPA3\n\
                   Office:54\\:DB\\:A2\\:FB\\:37\\:02:11:40:WPA2 802.1X\n\
                   broken line\n";
        let found = parse_nmcli(out);
        assert_eq!(found.len(), 5);
        assert_eq!(found[0].ssid, b"PLAY Internet 4G LTE-C28B");
        assert_eq!(found[0].bssid, [0xF4, 0x9F, 0xF3, 0x4A, 0xC2, 0x8B]);
        assert_eq!(
            (found[0].channel, found[0].rssi, found[0].auth),
            (1, -40, AUTH_WPA2)
        );
        assert_eq!(found[1].ssid, b"");
        assert_eq!(
            (found[1].channel, found[1].rssi, found[1].auth),
            (36, -67, AUTH_WPA_WPA2)
        );
        assert_eq!(found[2].ssid, b"a:b\\c");
        assert_eq!((found[2].rssi, found[2].auth), (-100, AUTH_OPEN));
        assert_eq!(found[3].auth, AUTH_WPA2_WPA3);
        assert_eq!(found[4].auth, AUTH_WPA2_ENTERPRISE);
    }

    #[test]
    fn netsh_output() {
        let out = "\r\nInterface name : Wi-Fi \r\nThere are 2 networks currently visible. \r\n\r\n\
            SSID 1 : Home: upstairs\r\n\
            \x20   Network type            : Infrastructure\r\n\
            \x20   Authentication          : WPA2-Personal\r\n\
            \x20   Encryption              : CCMP \r\n\
            \x20   BSSID 1                 : aa:bb:cc:dd:ee:01\r\n\
            \x20        Signal             : 80%  \r\n\
            \x20        Radio type         : 802.11ac\r\n\
            \x20        Band               : 5 GHz\r\n\
            \x20        Channel            : 36 \r\n\
            \x20        Bss Load:\r\n\
            \x20            Connected Stations:        3\r\n\
            \x20        Basic rates (Mbps) : 6 12 24\r\n\
            \x20   BSSID 2                 : aa:bb:cc:dd:ee:02\r\n\
            \x20        Sygnał             : 31%  \r\n\
            \x20        Kanał              : 6 \r\n\
            \r\n\
            SSID 2 : \r\n\
            \x20   Typ sieci               : Infrastruktura\r\n\
            \x20   Uwierzytelnianie        : Otwarte\r\n\
            \x20   Szyfrowanie             : Brak\r\n\
            \x20   BSSID 1                 : aa:bb:cc:dd:ee:03\r\n\
            \x20        Sygnał             : 0%  \r\n\
            \x20        Kanał              : 11 \r\n";
        let found = parse_netsh(out);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].ssid, b"Home: upstairs");
        assert_eq!(found[0].bssid, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01]);
        assert_eq!(
            (found[0].channel, found[0].rssi, found[0].auth),
            (36, -60, AUTH_WPA2)
        );
        assert_eq!(
            (found[1].channel, found[1].rssi, found[1].auth),
            (6, -85, AUTH_WPA2)
        );
        assert_eq!(found[2].ssid, b"");
        assert_eq!(
            (found[2].channel, found[2].rssi, found[2].auth),
            (11, -100, AUTH_OPEN)
        );
    }

    #[test]
    fn system_profiler_output() {
        let out = r#"{"SPAirPortDataType": [{"spairport_airport_interfaces": [
            {"_name": "en0",
             "spairport_current_network_information": {"_name": "Home",
                "spairport_network_channel": "36 (5GHz, 80MHz)",
                "spairport_security_mode": "spairport_security_mode_wpa2_wpa3_personal",
                "spairport_signal_noise": "-52 dBm / -93 dBm"},
             "spairport_airport_other_local_wireless_networks": [
                {"_name": "Cafe", "spairport_network_channel": 6,
                 "spairport_security_mode": "spairport_security_mode_none",
                 "spairport_signal_noise": "-81 dBm / -90 dBm"},
                {"_name": "Old", "spairport_network_channel": "1 (2GHz, 20MHz)",
                 "spairport_security_mode": "spairport_security_mode_wpa_personal"}]},
            {"_name": "awdl0"}]}]}"#;
        let found = parse_system_profiler(out).unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].ssid, b"Home");
        assert_eq!(
            (found[0].channel, found[0].rssi, found[0].auth),
            (36, -52, AUTH_WPA2_WPA3)
        );
        assert_eq!(
            (found[1].channel, found[1].rssi, found[1].auth),
            (6, -81, AUTH_OPEN)
        );
        assert_eq!(
            (found[2].channel, found[2].rssi, found[2].auth),
            (1, -100, AUTH_WPA)
        );
        assert!(parse_system_profiler("not json").is_err());
    }

    #[test]
    fn security_names() {
        for (text, auth) in [
            ("", AUTH_OPEN),
            ("--", AUTH_OPEN),
            ("OWE", AUTH_OPEN),
            ("WEP", AUTH_WEP),
            ("Shared", AUTH_WEP),
            ("WPA1", AUTH_WPA),
            ("WPA-Personal", AUTH_WPA),
            ("WPA2-Personal", AUTH_WPA2),
            ("WPA1 WPA2", AUTH_WPA_WPA2),
            ("WPA3-Personal", AUTH_WPA3),
            ("WPA2 WPA3", AUTH_WPA2_WPA3),
            ("WPA2-Enterprise", AUTH_WPA2_ENTERPRISE),
            ("spairport security mode wpa2 personal", AUTH_WPA2),
        ] {
            assert_eq!(auth_from_text(text), auth, "{text:?}");
        }
    }
}
