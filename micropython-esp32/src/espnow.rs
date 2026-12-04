//! ESP-NOW for MicroPython's `espnow` module (the `espnow` feature): short
//! messages (up to 250 bytes) straight between boards, with no access point
//! and no IP, on the Wi-Fi radio's current channel.
//!
//! esp-radio sets ESP-NOW up together with Wi-Fi (`esp_radio::wifi::new`),
//! so the link lives inside `Wifi` and exists once Wi-Fi has started; a
//! script turns it on with `ESPNow().active(True)` after a `WLAN` interface
//! is active, as on MicroPython. Turning it on or off empties the peer list
//! and the queue of received messages (MicroPython deinitializes ESP-NOW).
//!
//! The frozen `espnow` module (modules/espnow.py) wraps the flat `espnow_*`
//! functions in the `ESPNow` class; `recv(timeout_ms)` waits in Python with
//! `sleep_ms`, so the watchdog, events, Ctrl-C and Wi-Fi go on meanwhile.

use esp_radio::esp_now::{
    EspNow, EspNowWifiInterface, PeerInfo, ReceivedData, BROADCAST_ADDRESS, ESP_NOW_MAX_DATA_LEN,
};
use micropython_rs::{Error, Returns};

/// The length of the keys (PMK and LMK).
pub const KEY_LEN: usize = 16;

/// ESP-NOW on the Wi-Fi radio.
pub struct EspNowLink {
    now: EspNow<'static>,
    active: bool,
    /// A message taken from the driver's queue by `any()`, not yet read.
    pending: Option<ReceivedData>,
    /// `stats()`: sent, answered (sync sends), not acknowledged, received.
    tx_packets: u32,
    tx_responses: u32,
    tx_failures: u32,
    rx_packets: u32,
}

fn io<T>(_: T) -> Error {
    Error::IoError
}

/// A MAC address: 6 bytes.
fn mac6(bytes: &[u8]) -> Result<[u8; 6], Error> {
    bytes.try_into().map_err(|_| Error::ValueError)
}

impl EspNowLink {
    /// The link esp-radio made with Wi-Fi; off until a script turns it on.
    pub fn new(now: EspNow<'static>) -> Self {
        EspNowLink {
            now,
            active: false,
            pending: None,
            tx_packets: 0,
            tx_responses: 0,
            tx_failures: 0,
            rx_packets: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// `ESPNow().active(on)`: either way, the peers and the messages waiting
    /// are dropped (esp-radio's broadcast peer too: as on MicroPython, a
    /// script adds `b'\xff' * 6` to broadcast), and the rate goes back to
    /// 1 Mbps.
    pub fn set_active(&mut self, on: bool) {
        if on != self.active {
            self.clear();
            self.active = on;
        }
    }

    fn clear(&mut self) {
        // fetch_peer skips broadcast and multicast addresses: those by name
        while let Ok(peer) = self.now.fetch_peer(true) {
            if self.now.remove_peer(&peer.peer_address).is_err() {
                break;
            }
        }
        let _ = self.now.remove_peer(&BROADCAST_ADDRESS);
        // The driver keeps a `config(rate=)` until Wi-Fi is deinitialized:
        // left at a long range rate, a board's next script would send what
        // boards without MODE_LR can't hear
        // SAFETY: ESP-NOW is set up (esp-radio's `wifi::new`); an error (the
        // radio stopped) leaves nothing to undo
        let _ = unsafe { esp_wifi_config_espnow_rate(WIFI_IF_STA, DEFAULT_RATE) };
        self.pending = None;
        while self.now.receive().is_some() {}
        self.tx_packets = 0;
        self.tx_responses = 0;
        self.tx_failures = 0;
        self.rx_packets = 0;
    }

    fn require_active(&self) -> Result<(), Error> {
        if self.active {
            Ok(())
        } else {
            Err(Error::IoError) // like MicroPython: ESP_ERR_ESPNOW_NOT_INIT
        }
    }

    /// `send(mac, msg, sync)`: with `sync`, waits for the peer's
    /// acknowledgement and returns whether it came (broadcasts always
    /// succeed). Without, returns at once (the result isn't known).
    pub fn send(&mut self, mac: &[u8], msg: &[u8], sync: bool) -> Result<bool, Error> {
        self.require_active()?;
        let mac = mac6(mac)?;
        if msg.len() > ESP_NOW_MAX_DATA_LEN {
            return Err(Error::ValueError);
        }
        let waiter = self.now.send(&mac, msg).map_err(io)?;
        self.tx_packets += 1;
        if !sync {
            // Its drop would wait for the driver's callback
            core::mem::forget(waiter);
            return Ok(true);
        }
        let acked = waiter.wait().is_ok();
        self.tx_responses += 1;
        if !acked {
            self.tx_failures += 1;
        }
        Ok(acked)
    }

    /// Whether a message is waiting.
    pub fn any(&mut self) -> Result<bool, Error> {
        self.require_active()?;
        if self.pending.is_none() {
            self.pending = self.now.receive();
        }
        Ok(self.pending.is_some())
    }

    /// The oldest message as `(mac, msg, rssi)`, or `None` (doesn't wait).
    pub fn recv(&mut self, out: &mut Returns<'_>) -> Result<(), Error> {
        self.require_active()?;
        let Some(received) = self.pending.take().or_else(|| self.now.receive()) else {
            return out.none();
        };
        self.rx_packets += 1;
        out.begin_tuple()?;
        out.bytes(&received.info.src_address)?;
        out.bytes(received.data())?;
        // The driver's `signed rssi:8` bitfield arrives zero-extended (209
        // for -47 dBm on the ESP32): its low byte, signed
        out.int(received.info.rx_control.rssi as i8 as i64)?;
        out.end()
    }

    /// `add_peer` (or `mod_peer` with `modify`): an empty `lmk` means none,
    /// channel 0 the current one, `ifidx` 0 the station and 1 the access
    /// point.
    pub fn add_peer(
        &mut self,
        mac: &[u8],
        lmk: &[u8],
        channel: i64,
        ifidx: i64,
        encrypt: bool,
        modify: bool,
    ) -> Result<(), Error> {
        self.require_active()?;
        let lmk: Option<[u8; KEY_LEN]> = match lmk.len() {
            0 => None,
            KEY_LEN => lmk.try_into().ok(),
            _ => return Err(Error::ValueError),
        };
        if !(0..=14).contains(&channel) || (encrypt && lmk.is_none()) {
            return Err(Error::ValueError);
        }
        let interface = match ifidx {
            0 => EspNowWifiInterface::Sta,
            1 => EspNowWifiInterface::Ap,
            _ => return Err(Error::ValueError),
        };
        let peer = PeerInfo {
            interface,
            peer_address: mac6(mac)?,
            lmk,
            channel: (channel != 0).then_some(channel as u8),
            encrypt,
        };
        if modify {
            self.now.modify_peer(peer).map_err(io)
        } else {
            self.now.add_peer(peer).map_err(io)
        }
    }

    pub fn del_peer(&mut self, mac: &[u8]) -> Result<(), Error> {
        self.require_active()?;
        self.now.remove_peer(&mac6(mac)?).map_err(io)
    }

    /// `get_peer(mac)`: `(mac, lmk, channel, ifidx, encrypt)`.
    pub fn get_peer(&mut self, mac: &[u8], out: &mut Returns<'_>) -> Result<(), Error> {
        self.require_active()?;
        let peer = self.now.peer(&mac6(mac)?).map_err(io)?;
        write_peer(out, &peer)
    }

    /// `get_peers()`: a tuple of `get_peer` tuples (unicast peers: the
    /// driver's list skips broadcast and multicast addresses).
    pub fn get_peers(&mut self, out: &mut Returns<'_>) -> Result<(), Error> {
        self.require_active()?;
        out.begin_tuple()?;
        let mut from_head = true;
        while let Ok(peer) = self.now.fetch_peer(from_head) {
            from_head = false;
            write_peer(out, &peer)?;
        }
        out.end()
    }

    /// `peer_count()`: `(total, encrypted)`.
    pub fn peer_count(&mut self, out: &mut Returns<'_>) -> Result<(), Error> {
        self.require_active()?;
        let count = self.now.peer_count().map_err(io)?;
        out.begin_tuple()?;
        out.int(count.total_count as i64)?;
        out.int(count.encrypted_count as i64)?;
        out.end()
    }

    /// `config(rate=)`: the transmit rate, as ESP-IDF's `wifi_phy_rate_t`
    /// numbers (MicroPython's). Not esp-radio's `set_rate`: its
    /// `WifiPhyRate` misses ESP-IDF's gap at 4, so from `Rate2mS` on it
    /// hands the driver the next rate down's neighbour.
    pub fn set_rate(&mut self, rate: i64) -> Result<(), Error> {
        self.require_active()?;
        // The C6 (Wi-Fi 6) has MCS8 and MCS9 too, so its SGI rates go to 35
        let last_mcs = if cfg!(feature = "esp32c6") { 35 } else { 31 };
        if !matches!(rate, 0..=3 | 41 | 42) && !(5..=last_mcs).contains(&rate) {
            return Err(Error::ValueError);
        }
        // SAFETY: ESP-NOW is set up (esp-radio's `wifi::new`) and active
        match unsafe { esp_wifi_config_espnow_rate(WIFI_IF_STA, rate as u32) } {
            0 => Ok(()),
            _ => Err(Error::IoError),
        }
    }

    pub fn set_pmk(&mut self, pmk: &[u8]) -> Result<(), Error> {
        self.require_active()?;
        let pmk: [u8; KEY_LEN] = pmk.try_into().map_err(|_| Error::ValueError)?;
        self.now.set_pmk(&pmk).map_err(io)
    }

    /// `stats()`: `(tx_pkts, tx_responses, tx_failures, rx_packets,
    /// rx_dropped)`. esp-radio drops the oldest of 10 waiting messages
    /// without counting it: `rx_dropped` is always 0.
    pub fn stats(&mut self, out: &mut Returns<'_>) -> Result<(), Error> {
        out.begin_tuple()?;
        for n in [
            self.tx_packets,
            self.tx_responses,
            self.tx_failures,
            self.rx_packets,
            0,
        ] {
            out.int(n as i64)?;
        }
        out.end()
    }
}

/// `wifi_interface_t`'s station.
const WIFI_IF_STA: u32 = 0;
/// ESP-NOW's rate until a script sets one: `WIFI_PHY_RATE_1M_L`.
const DEFAULT_RATE: u32 = 0;

extern "C" {
    fn esp_wifi_config_espnow_rate(ifx: u32, rate: u32) -> i32;
}

fn write_peer(out: &mut Returns<'_>, peer: &PeerInfo) -> Result<(), Error> {
    out.begin_tuple()?;
    out.bytes(&peer.peer_address)?;
    out.bytes(&peer.lmk.unwrap_or([0; KEY_LEN]))?;
    out.int(peer.channel.unwrap_or(0) as i64)?;
    out.int(match peer.interface {
        EspNowWifiInterface::Sta => 0,
        EspNowWifiInterface::Ap => 1,
    })?;
    out.bool(peer.encrypt)?;
    out.end()
}
