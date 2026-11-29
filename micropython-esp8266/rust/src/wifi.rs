//! Wi-Fi (the `wifi` feature, experimental): the other boards' wifi_*
//! functions (what micropython-esp32's `network` and `ntptime` modules are
//! built on), over the SDK's Wi-Fi and lwIP (sdk/main/wifi.c). The radio
//! starts at the first wifi_active(1) / wifi_ap_active(1).
//!
//! Experimental: the radio needs about 31 KB of RAM, which leaves the
//! interpreter a 32 KB stack, too little to import `network` or `machine`
//! (their classes take about 33 KB): scripts call wifi_* themselves.

use micropython_rs::{Arg, Error, HwFn, Returns};

use crate::sys::c_int;

extern "C" {
    fn mp_wifi_active(on: i32) -> i32;
    fn mp_wifi_ap_active(on: i32) -> i32;
    fn mp_wifi_connect(ssid: *const u8, ssid_len: i32, key: *const u8, key_len: i32) -> i32;
    fn mp_wifi_disconnect();
    fn mp_wifi_status() -> i32;
    fn mp_wifi_rssi(rssi: *mut i32) -> i32;
    fn mp_wifi_ifconfig(ap: i32, out: *mut u32) -> i32;
    fn mp_wifi_mac(ap: i32, out: *mut u8);
    fn mp_wifi_scan(out: *mut ApInfo, max: i32) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn mp_wifi_ap_config(
        ssid: *const u8,
        ssid_len: i32,
        key: *const u8,
        key_len: i32,
        authmode: i32,
        channel: i32,
        hidden: i32,
        max_clients: i32,
    ) -> i32;
    fn mp_wifi_ap_stations(out: *mut u8, max: i32) -> i32;
    fn mp_wifi_ntp(host: *const u8, host_len: i32, timeout_ms: i32) -> i64;
}

/// An access point from a scan (wifi.c's `mp_ap_t`).
#[repr(C)]
#[derive(Clone, Copy)]
struct ApInfo {
    ssid: [u8; 33],
    bssid: [u8; 6],
    channel: u8,
    rssi: i8,
    authmode: u8,
}

/// Access points a scan keeps (the strongest).
const SCAN_MAX: usize = 16;

pub const FUNCTIONS: &[HwFn] = &[
    HwFn::with_args(
        "wifi_active",
        0,
        1,
        "[on]",
        "Wi-Fi station on/off; returns whether it's on",
    ),
    HwFn::new(
        "wifi_scan",
        "",
        "Access points: [(ssid, bssid, channel, RSSI, security, hidden)]",
    )
    .returning_values(),
    HwFn::with_args(
        "wifi_connect",
        1,
        2,
        "ssid, [key]",
        "Start connecting to a network",
    ),
    HwFn::new("wifi_disconnect", "", "Disconnect"),
    HwFn::new(
        "wifi_status",
        "",
        "network.STAT_IDLE / CONNECTING / GOT_IP / ...",
    ),
    HwFn::new("wifi_ifconfig", "", "(IP, netmask, gateway, DNS)").returning_values(),
    HwFn::new("wifi_mac", "", "The station's MAC address (6 bytes)").returning_bytes(),
    HwFn::with_args(
        "wifi_ap_active",
        0,
        1,
        "[on]",
        "Access point on/off; returns whether it's on",
    ),
    HwFn::with_args(
        "wifi_ap_config",
        6,
        6,
        "ssid, key, authmode, channel, hidden, max_clients",
        "Configure the access point",
    ),
    HwFn::new(
        "wifi_ap_ifconfig",
        "",
        "The access point's (IP, netmask, gateway, DNS)",
    )
    .returning_values(),
    HwFn::new(
        "wifi_ap_stations",
        "",
        "MAC addresses of the devices joined (6 bytes each)",
    )
    .returning_bytes(),
    HwFn::new(
        "wifi_ap_mac",
        "",
        "The access point's MAC address (6 bytes)",
    )
    .returning_bytes(),
    HwFn::new("wifi_rssi", "", "Signal strength of the connection, dBm"),
    HwFn::with_args(
        "wifi_ntp",
        1,
        2,
        "host, [timeout_ms]",
        "Time from an NTP server: microseconds since 2000-01-01 (use ntptime)",
    ),
];

fn check(r: i32) -> Result<i32, Error> {
    match r {
        -1 => Err(Error::ValueError),
        r if r < 0 => Err(Error::IoError),
        r => Ok(r),
    }
}

/// `[on]`: -1 when absent (only asks).
fn on_arg(args: &[Arg<'_>]) -> Result<i32, Error> {
    match args.first() {
        Some(a) => Ok((a.int()? != 0) as i32),
        None => Ok(-1),
    }
}

/// The wifi_* functions that return an int or nothing; `None`: not one.
pub fn call_args(name: &str, args: &[Arg<'_>]) -> Option<Result<Option<i64>, Error>> {
    // SAFETY (all below): the C functions take plain values, or pointers
    // with their lengths, and keep no pointer
    let r = match name {
        "wifi_active" => on_arg(args)
            .and_then(|on| check(unsafe { mp_wifi_active(on) }))
            .map(|v| Some(v as i64)),
        "wifi_ap_active" => on_arg(args)
            .and_then(|on| check(unsafe { mp_wifi_ap_active(on) }))
            .map(|v| Some(v as i64)),
        "wifi_connect" => (|| {
            let ssid = args[0].str()?;
            let key = match args.get(1) {
                Some(k) => k.str()?,
                None => "",
            };
            let (sl, kl) = (c_int(ssid.len() as i64)?, c_int(key.len() as i64)?);
            check(unsafe { mp_wifi_connect(ssid.as_ptr(), sl, key.as_ptr(), kl) })?;
            Ok(None)
        })(),
        "wifi_disconnect" => {
            unsafe { mp_wifi_disconnect() };
            Ok(None)
        }
        "wifi_status" => Ok(Some(unsafe { mp_wifi_status() } as i64)),
        "wifi_rssi" => {
            // Not connected: 0 (an int, as MicroPython returns one)
            let mut rssi = 0;
            match unsafe { mp_wifi_rssi(&mut rssi) } {
                0 => Ok(Some(rssi as i64)),
                _ => Ok(Some(0)),
            }
        }
        "wifi_ap_config" => (|| {
            let (ssid, key) = (args[0].str()?, args[1].str()?);
            let n = |i: usize| -> Result<i32, Error> { c_int(args[i].int()?) };
            let (sl, kl) = (c_int(ssid.len() as i64)?, c_int(key.len() as i64)?);
            check(unsafe {
                mp_wifi_ap_config(
                    ssid.as_ptr(),
                    sl,
                    key.as_ptr(),
                    kl,
                    n(2)?,
                    n(3)?,
                    n(4)?,
                    n(5)?,
                )
            })?;
            Ok(None)
        })(),
        "wifi_ntp" => (|| {
            let host = args[0].str()?;
            let timeout = match args.get(1) {
                Some(t) => c_int(t.int()?)?.clamp(1, 60_000),
                None => 1000,
            };
            let us = unsafe { mp_wifi_ntp(host.as_ptr(), c_int(host.len() as i64)?, timeout) };
            match us {
                -1 => Err(Error::ValueError),
                us if us < 0 => Err(Error::IoError),
                us => Ok(Some(us)),
            }
        })(),
        _ => return None,
    };
    Some(r)
}

/// The wifi_* functions that return bytes.
pub fn call_bytes(name: &str, out: &mut [u8]) -> Option<Result<usize, Error>> {
    let r = match name {
        "wifi_mac" | "wifi_ap_mac" => {
            unsafe { mp_wifi_mac((name == "wifi_ap_mac") as i32, out.as_mut_ptr()) };
            Ok(6)
        }
        "wifi_ap_stations" => {
            let max = (out.len() / 6).min(8) as i32;
            Ok(unsafe { mp_wifi_ap_stations(out.as_mut_ptr(), max) }.max(0) as usize * 6)
        }
        _ => return None,
    };
    Some(r)
}

/// "a.b.c.d" of an address as lwIP keeps it (the first byte lowest).
fn ip_text(addr: u32, buf: &mut [u8; 16]) -> &str {
    use core::fmt::Write;
    struct W<'b>(&'b mut [u8; 16], usize);
    impl Write for W<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let end = self.1 + s.len();
            self.0
                .get_mut(self.1..end)
                .ok_or(core::fmt::Error)?
                .copy_from_slice(s.as_bytes());
            self.1 = end;
            Ok(())
        }
    }
    let b = addr.to_le_bytes();
    let mut w = W(buf, 0);
    let _ = write!(w, "{}.{}.{}.{}", b[0], b[1], b[2], b[3]);
    let len = w.1;
    core::str::from_utf8(&buf[..len]).unwrap_or("0.0.0.0")
}

/// The wifi_* functions that return values (a list, a tuple).
pub fn call_values(name: &str, out: &mut Returns<'_>) -> Option<Result<(), Error>> {
    let r = match name {
        "wifi_ifconfig" | "wifi_ap_ifconfig" => (|| {
            let mut addrs = [0u32; 4];
            unsafe { mp_wifi_ifconfig((name == "wifi_ap_ifconfig") as i32, addrs.as_mut_ptr()) };
            out.begin_tuple()?;
            for a in addrs {
                let mut buf = [0u8; 16];
                out.str(ip_text(a, &mut buf))?;
            }
            out.end()
        })(),
        "wifi_scan" => (|| {
            let mut aps = [ApInfo {
                ssid: [0; 33],
                bssid: [0; 6],
                channel: 0,
                rssi: 0,
                authmode: 0,
            }; SCAN_MAX];
            let n = check(unsafe { mp_wifi_scan(aps.as_mut_ptr(), SCAN_MAX as i32) })? as usize;
            out.begin_list()?;
            for ap in &aps[..n] {
                let len = ap.ssid.iter().position(|&b| b == 0).unwrap_or(32);
                // A hidden network has no name in its beacons
                let ssid = core::str::from_utf8(&ap.ssid[..len]).unwrap_or("");
                out.begin_tuple()?;
                out.bytes(ssid.as_bytes())?;
                out.bytes(&ap.bssid)?;
                out.int(ap.channel as i64)?;
                out.int(ap.rssi as i64)?;
                out.int(ap.authmode as i64)?;
                out.bool(len == 0)?;
                out.end()?;
            }
            out.end()
        })(),
        _ => return None,
    };
    Some(r)
}
