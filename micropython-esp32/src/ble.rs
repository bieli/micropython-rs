//! Bluetooth Low Energy for MicroPython's `bluetooth` module (the `ble`
//! feature): scanning for advertising devices, as MicroPython's
//! `BLE().gap_scan()` with its `_IRQ_SCAN_RESULT` / `_IRQ_SCAN_DONE` events.
//!
//! esp-radio gives the controller's HCI (`BleConnector`); this module speaks
//! the few HCI commands a scan needs (Reset, Set Event Mask, LE Set Scan
//! Parameters, LE Set Scan Enable) and reads LE Advertising Reports. The
//! reports wait in a queue (up to `QUEUE` of them; more are dropped and
//! counted) until the script takes them: the frozen `bluetooth` module
//! (modules/bluetooth.py) calls the script's `irq` handler for each, from the
//! board's event loop (`Board::poll_event`, event `BLE_EVENT`), between
//! statements and while the script sleeps.
//!
//! Advertising (`gap_advertise`): LE Set Advertising Parameters, Data, Scan
//! Response Data and Enable. Always non-connectable (there are no
//! connections yet): ADV_SCAN_IND with scan response data, else
//! ADV_NONCONN_IND, at least every 100 ms (the shortest interval those
//! allow).
//!
//! Connections and GATT as a central (`gap_connect`, `gattc_*`): see
//! `ble_gatt.rs`.
//!
//! The controller starts the first time a script turns BLE on and stays on
//! (esp-radio deinitializes it when its connector is dropped, which would
//! also give up the peripheral); `active(False)` stops a scan and
//! advertising, disconnects, and ignores the radio's reports.
//!
//! A scan filters duplicates (the controller reports each device once per
//! scan, so the queue can't fill up with one chatty device): a script that
//! wants fresh RSSI values scans again (each scan starts a new list).

extern crate alloc;

use alloc::collections::VecDeque;

use esp_hal::peripherals::BT;
use esp_radio::ble::controller::BleConnector;
use esp_radio::Controller;
use micropython_rs::{Error, Returns};

#[path = "ble_gatt.rs"]
mod gatt;
use gatt::{AclFlow, Conn, Connecting, Event};

/// The event number `poll_event` gives for BLE (pins are 0-39, timers 100-107).
pub const BLE_EVENT: i64 = 200;
/// MicroPython's IRQ numbers.
pub const IRQ_SCAN_RESULT: i64 = 5;
pub const IRQ_SCAN_DONE: i64 = 6;

/// Reports kept for the script (about 48 bytes each).
const QUEUE: usize = 32;
/// How long a command may take to complete.
const COMMAND_TIMEOUT_US: u64 = 500_000;

/// HCI packet types (the H4 indicator) and event codes.
const HCI_COMMAND: u8 = 0x01;
const HCI_EVENT: u8 = 0x04;
const EVT_COMMAND_COMPLETE: u8 = 0x0E;
const EVT_COMMAND_STATUS: u8 = 0x0F;
const EVT_LE_META: u8 = 0x3E;
const LE_ADVERTISING_REPORT: u8 = 0x02;

/// Command opcodes (OGF << 10 | OCF).
const OP_RESET: u16 = 0x0C03;
const OP_SET_EVENT_MASK: u16 = 0x0C01;
const OP_READ_BD_ADDR: u16 = 0x1009;
const OP_LE_SET_SCAN_PARAMETERS: u16 = 0x200B;
const OP_LE_SET_SCAN_ENABLE: u16 = 0x200C;
const OP_LE_SET_ADV_PARAMETERS: u16 = 0x2006;
const OP_LE_SET_ADV_DATA: u16 = 0x2008;
const OP_LE_SET_SCAN_RESPONSE_DATA: u16 = 0x2009;
const OP_LE_SET_ADV_ENABLE: u16 = 0x200A;
/// Advertising and scan response data: 31 bytes at most (legacy PDUs).
pub const ADV_DATA_MAX: usize = 31;
/// ADV_SCAN_IND / ADV_NONCONN_IND: every 100 ms at the most often.
const MIN_ADV_SLOTS: u16 = 0x00A0;

/// One LE Advertising Report.
struct Report {
    addr_type: u8,
    /// As MicroPython gives it: the most significant byte first
    addr: [u8; 6],
    adv_type: u8,
    rssi: i8,
    len: u8,
    data: [u8; 31],
}

/// The controller and the scan's state.
pub struct Ble {
    conn: BleConnector<'static>,
    active: bool,
    /// While scanning: when the scan ends (`u64::MAX`: when stopped).
    scan_until: Option<u64>,
    reports: VecDeque<Report>,
    /// A scan ended and the script wasn't told yet (`_IRQ_SCAN_DONE`).
    done: bool,
    /// Reports dropped since the scan started: the queue was full.
    dropped: u32,
    /// Advertising: on or off, and the data of the last `gap_advertise`
    /// (a call without data reuses it, as on MicroPython)
    advertising: bool,
    adv: ([u8; ADV_DATA_MAX], usize),
    resp: ([u8; ADV_DATA_MAX], usize),
    /// The controller's address (Read BD_ADDR), most significant byte first
    addr: [u8; 6],
    /// Connections (one at a time) and GATT's events for the script
    connecting: Option<Connecting>,
    link: Option<Conn>,
    events: VecDeque<Event>,
    /// The controller's ACL buffers and the packets waiting for them
    acl: AclFlow,
}

fn now_us() -> u64 {
    esp_hal::time::Instant::now()
        .duration_since_epoch()
        .as_micros()
}

/// A scan interval or window in microseconds as the controller's 0.625 ms
/// units (2.5 ms to 10.24 s).
fn slots(us: i64) -> Result<u16, Error> {
    let n = us.checked_mul(10).ok_or(Error::ValueError)? / 6250;
    if !(0x0004..=0x4000).contains(&n) {
        return Err(Error::ValueError);
    }
    Ok(n as u16)
}

impl Ble {
    /// Starts the controller: Reset, then the events a scan needs (LE Meta).
    pub fn start(radio: &'static Controller<'static>, bt: BT<'static>) -> Result<Self, Error> {
        let config = esp_radio::ble::Config::default();
        let conn = BleConnector::new(radio, bt, config).map_err(|_| Error::IoError)?;
        let mut ble = Ble {
            conn,
            active: false,
            scan_until: None,
            reports: VecDeque::new(),
            done: false,
            dropped: 0,
            advertising: false,
            adv: ([0; ADV_DATA_MAX], 0),
            resp: ([0; ADV_DATA_MAX], 0),
            addr: [0; 6],
            connecting: None,
            link: None,
            events: VecDeque::new(),
            acl: AclFlow::new(),
        };
        ble.command(OP_RESET, &[])?;
        // The defaults (bits 0-44) and LE Meta (bit 61)
        ble.command(
            OP_SET_EVENT_MASK,
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x1F, 0x00, 0x20],
        )?;
        // The address it advertises with (esp-radio's, not the eFuse MAC's
        // ESP-IDF rule: on the TTGO fa:b3:b7:a1:7f:8d for f8:b3:..:7f:8c)
        let mut reply = [0u8; 6];
        if ble.command_reply(OP_READ_BD_ADDR, &[], &mut reply)? == 6 {
            for (i, b) in reply.iter().rev().enumerate() {
                ble.addr[i] = *b;
            }
        }
        ble.read_acl_slots();
        Ok(ble)
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// `active(on)`: off stops a scan and forgets the reports waiting.
    pub fn set_active(&mut self, on: bool) -> Result<(), Error> {
        if !on {
            if self.scan_until.is_some() {
                self.scan_enable(false)?;
                self.scan_until = None;
            }
            if self.advertising {
                self.command(OP_LE_SET_ADV_ENABLE, &[0])?;
                self.advertising = false;
            }
            self.end_links();
            self.reports.clear();
            self.done = false;
            self.events.clear();
        }
        self.active = on;
        Ok(())
    }

    fn require_active(&self) -> Result<(), Error> {
        if self.active {
            Ok(())
        } else {
            Err(Error::IoError) // MicroPython: OSError(EPERM) when inactive
        }
    }

    /// `gap_scan(duration_ms, interval_us, window_us, active)`; a negative
    /// duration stops a scan (`gap_scan(None)`), 0 scans until stopped. A
    /// scan already running is stopped first (and reports its end).
    pub fn scan(
        &mut self,
        duration_ms: i64,
        interval_us: i64,
        window_us: i64,
        active: bool,
    ) -> Result<(), Error> {
        self.require_active()?;
        if self.scan_until.is_some() {
            self.scan_enable(false)?;
            self.scan_until = None;
            self.done = true;
        }
        if duration_ms < 0 {
            return Ok(());
        }
        let (interval, window) = (slots(interval_us)?, slots(window_us)?);
        if window > interval {
            return Err(Error::ValueError);
        }
        let mut params = [0u8; 7];
        params[0] = active as u8;
        params[1..3].copy_from_slice(&interval.to_le_bytes());
        params[3..5].copy_from_slice(&window.to_le_bytes());
        // params[5]: our public address; params[6]: no filter list
        self.command(OP_LE_SET_SCAN_PARAMETERS, &params)?;
        self.dropped = 0;
        self.done = false;
        self.scan_enable(true)?;
        self.scan_until = Some(match duration_ms {
            0 => u64::MAX,
            ms => now_us().saturating_add(ms as u64 * 1000),
        });
        Ok(())
    }

    /// `gap_advertise(interval_us, adv_data, resp_data)`: a negative
    /// interval stops advertising; `None` data (`adv` / `resp` here) keeps
    /// the last call's.
    pub fn advertise(
        &mut self,
        interval_us: i64,
        adv: Option<&[u8]>,
        resp: Option<&[u8]>,
    ) -> Result<(), Error> {
        self.require_active()?;
        if self.advertising {
            self.command(OP_LE_SET_ADV_ENABLE, &[0])?;
            self.advertising = false;
        }
        if interval_us < 0 {
            return Ok(());
        }
        for (new, kept) in [(adv, &mut self.adv), (resp, &mut self.resp)] {
            if let Some(data) = new {
                if data.len() > ADV_DATA_MAX {
                    return Err(Error::ValueError);
                }
                kept.0[..data.len()].copy_from_slice(data);
                kept.1 = data.len();
            }
        }
        let interval = slots(interval_us).map_or(MIN_ADV_SLOTS, |n| n.max(MIN_ADV_SLOTS));
        let mut params = [0u8; 15];
        params[0..2].copy_from_slice(&interval.to_le_bytes());
        params[2..4].copy_from_slice(&interval.to_le_bytes());
        // ADV_SCAN_IND (2) answers scan requests, ADV_NONCONN_IND (3) doesn't
        params[4] = if self.resp.1 > 0 { 2 } else { 3 };
        // params[5..14]: our public address, no peer; all 3 channels; no filter
        params[13] = 0x07;
        self.command(OP_LE_SET_ADV_PARAMETERS, &params)?;
        for (opcode, (data, len)) in [
            (OP_LE_SET_ADV_DATA, self.adv),
            (OP_LE_SET_SCAN_RESPONSE_DATA, self.resp),
        ] {
            let mut buf = [0u8; 1 + ADV_DATA_MAX];
            buf[0] = len as u8;
            buf[1..].copy_from_slice(&data);
            self.command(opcode, &buf)?;
        }
        self.command(OP_LE_SET_ADV_ENABLE, &[1])?;
        self.advertising = true;
        Ok(())
    }

    /// Whether it's advertising.
    pub fn advertising(&self) -> bool {
        self.advertising
    }

    fn scan_enable(&mut self, on: bool) -> Result<(), Error> {
        // (filtering duplicates: each device once per scan)
        self.command(OP_LE_SET_SCAN_ENABLE, &[on as u8, 1])
    }

    /// Sends a command and waits for its Command Complete (or Status):
    /// IoError if it failed or took too long. Reports that come meanwhile
    /// are kept.
    fn command(&mut self, opcode: u16, params: &[u8]) -> Result<(), Error> {
        self.command_reply(opcode, params, &mut []).map(|_| ())
    }

    /// `command`, with the Command Complete's return parameters after the
    /// status copied to `reply`: how many.
    fn command_reply(&mut self, opcode: u16, params: &[u8], reply: &mut [u8]) -> Result<usize, Error> {
        let mut packet = [0u8; 4 + 32];
        packet[0] = HCI_COMMAND;
        packet[1..3].copy_from_slice(&opcode.to_le_bytes());
        packet[3] = params.len() as u8;
        packet[4..4 + params.len()].copy_from_slice(params);
        self.conn
            .write(&packet[..4 + params.len()])
            .map_err(|_| Error::IoError)?;
        let deadline = now_us() + COMMAND_TIMEOUT_US;
        let mut buf = [0u8; 260];
        while now_us() < deadline {
            let n = self.conn.next(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let p = &buf[..n];
            match p {
                // Command Complete: [04 0E len ncmd op_lo op_hi status ...]
                [HCI_EVENT, EVT_COMMAND_COMPLETE, _, _, lo, hi, status, rest @ ..]
                    if u16::from_le_bytes([*lo, *hi]) == opcode =>
                {
                    if *status != 0 {
                        return Err(Error::IoError);
                    }
                    let n = rest.len().min(reply.len());
                    reply[..n].copy_from_slice(&rest[..n]);
                    return Ok(n);
                }
                // Command Status: [04 0F len status ncmd op_lo op_hi]
                [HCI_EVENT, EVT_COMMAND_STATUS, _, status, _, lo, hi, ..]
                    if u16::from_le_bytes([*lo, *hi]) == opcode =>
                {
                    return if *status == 0 { Ok(0) } else { Err(Error::IoError) };
                }
                _ => self.packet(p),
            }
        }
        Err(Error::IoError)
    }

    /// An HCI packet from the controller: the advertising reports in it,
    /// and connections' events and data (`gatt::packet`).
    fn packet(&mut self, p: &[u8]) {
        if self.link_packet(p) {
            return;
        }
        let [HCI_EVENT, EVT_LE_META, len, LE_ADVERTISING_REPORT, count, rest @ ..] = p else {
            return;
        };
        if !self.active || self.scan_until.is_none() || rest.len() + 2 < *len as usize {
            return;
        }
        // Each report: type, address type, address (LSB first), data
        // length, data, RSSI
        let mut at = 0;
        for _ in 0..*count {
            let Some(&[adv_type, addr_type]) = rest.get(at..at + 2) else {
                return;
            };
            let Some(addr) = rest.get(at + 2..at + 8) else {
                return;
            };
            let Some(&data_len) = rest.get(at + 8) else {
                return;
            };
            let data_len = data_len.min(31) as usize;
            let Some(data) = rest.get(at + 9..at + 9 + data_len) else {
                return;
            };
            let Some(&rssi) = rest.get(at + 9 + data_len) else {
                return;
            };
            at += 10 + data_len;
            if self.reports.len() >= QUEUE {
                self.dropped += 1;
                continue;
            }
            let mut report = Report {
                addr_type,
                addr: [0; 6],
                adv_type,
                rssi: rssi as i8,
                len: data_len as u8,
                data: [0; 31],
            };
            for (i, b) in addr.iter().rev().enumerate() {
                report.addr[i] = *b;
            }
            report.data[..data_len].copy_from_slice(data);
            self.reports.push_back(report);
        }
    }

    /// Reads what the controller sent and ends a scan whose time is up.
    pub fn pump(&mut self) {
        let mut buf = [0u8; 260];
        loop {
            let n = self.conn.next(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            self.packet(&buf[..n]);
        }
        if self.scan_until.is_some_and(|end| now_us() >= end) {
            // (a failed stop is still the scan's end for the script)
            let _ = self.scan_enable(false);
            self.scan_until = None;
            self.done = true;
        }
        self.connect_timeout();
    }

    /// Something for the script: a report, or the end of a scan.
    pub fn pending(&mut self) -> bool {
        self.pump();
        self.active && (!self.reports.is_empty() || self.done || !self.events.is_empty())
    }

    /// The next event: `(5, addr_type, addr, adv_type, rssi, adv_data)`,
    /// `(6,)` at a scan's end, or None.
    pub fn next_event(&mut self, out: &mut Returns<'_>) -> Result<(), Error> {
        self.pump();
        if let Some(e) = self.events.pop_front() {
            return e.write(out);
        }
        if let Some(r) = self.reports.pop_front() {
            out.begin_tuple()?;
            out.int(IRQ_SCAN_RESULT)?;
            out.int(r.addr_type as i64)?;
            out.bytes(&r.addr)?;
            out.int(r.adv_type as i64)?;
            out.int(r.rssi as i64)?;
            out.bytes(&r.data[..r.len as usize])?;
            return out.end();
        }
        if core::mem::take(&mut self.done) {
            out.begin_tuple()?;
            out.int(IRQ_SCAN_DONE)?;
            return out.end();
        }
        out.none()
    }

    /// Whether a scan is running.
    pub fn scanning(&self) -> bool {
        self.scan_until.is_some()
    }

    /// Reports dropped in this scan (the queue was full).
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// The controller's address, as it advertises (most significant byte
    /// first).
    pub fn address(&self) -> [u8; 6] {
        self.addr
    }
}

/// The Bluetooth MAC address before the controller has started (and tells
/// its own): the chip's base address + 2, ESP-IDF's rule for the ESP32
/// (station, access point, Bluetooth).
pub fn mac() -> [u8; 6] {
    let mut mac = esp_hal::efuse::Efuse::mac_address();
    let last = u16::from(mac[5]) + 2;
    mac[5] = last as u8;
    if last > 0xFF {
        mac[4] = mac[4].wrapping_add(1);
    }
    mac
}
