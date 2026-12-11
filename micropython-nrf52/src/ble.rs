//! Bluetooth LE scanning on the chip's own radio, without the SoftDevice:
//! MicroPython's `BLE().gap_scan()` with its `_IRQ_SCAN_RESULT` and
//! `_IRQ_SCAN_DONE` events, through the same `ble_*` functions as the ESP32
//! (so the frozen `bluetooth` module and scripts run unchanged).
//!
//! The RADIO receives on the three advertising channels (37, 38, 39: 2402,
//! 2426, 2480 MHz) in BLE 1 Mbit mode: access address 0x8E89BED6, CRC 24 bits
//! from 0x555555, whitening from the channel's number. TIMER2 moves it to the
//! next channel every `interval_us`, and listens `window_us` of it (the
//! whole of it when they're equal). Each packet with a good CRC is an
//! advertisement for the script, queued from the radio's interrupt (32 of
//! them; more are dropped and counted) until `ble_event` takes it.
//!
//! Active scanning sends a SCAN_REQ to an ADV_IND or ADV_SCAN_IND sender, 150
//! us after its packet (the radio's TIFS), and the SCAN_RSP comes in as
//! adv_type 4. The radio's shortcuts do the timing: while scanning actively,
//! the end of every received packet starts the transmitter (END -> DISABLE,
//! DISABLED -> TXEN), and the END interrupt either fills in the request (the
//! advertiser's address) or stops the transmitter before it sends. The
//! transmitter's packet pointer is the request's buffer from the start of
//! each receive (the radio reads PACKETPTR at START), so a late interrupt
//! never sends the received packet back; a request is sent only when the
//! interrupt came within 80 us of the packet's end (PPI channel 27 captures
//! that moment into TIMER0's CC[2]), else it's stopped.
//!
//! Duplicates: a device's advertisement is reported once per scan while its
//! data stays the same (a new reading, a new report), its scan response
//! likewise; once it has answered, it gets no more requests this scan. (The
//! ESP32's controller reports a device once per scan.)
//!
//! The scanner's address (SCAN_REQ's ScanA) is the chip's random static
//! address from FICR.DEVICEADDR, as Nordic's stacks use it.
//!
//! Advertising (`gap_advertise`): ADV_NONCONN_IND (no connections, no scan
//! responses) every `interval_us` (100 ms at the most often, as on the
//! ESP32) plus a random 0-10 ms (the spec's advDelay), from TIMER3: each event
//! sends the packet on 37, 38 and 39 (about 1.5 ms with the fast ramp-up),
//! pausing a scan meanwhile. Its address is the chip's, or one the script sets
//! (`ble_adv_address`: a relay gives each sensor it repeats its own).

use core::cell::RefCell;

use cortex_m::interrupt::Mutex;
use micropython_rs::{Error, Returns};
use nrf52840_pac as pac;
use pac::interrupt;

/// The event number `poll_event` gives for BLE (as on the ESP32).
pub const BLE_EVENT: i64 = 200;
/// MicroPython's IRQ numbers.
const IRQ_SCAN_RESULT: i64 = 5;
const IRQ_SCAN_DONE: i64 = 6;

/// Reports kept for the script (about 41 bytes each).
const QUEUE: usize = 32;
/// Devices remembered per scan (for duplicates and requests).
const SEEN: usize = 64;
/// Advertising and scan response data: 31 bytes at most (legacy PDUs).
const ADV_DATA_MAX: usize = 31;
/// A request only if the END interrupt runs this soon after the packet.
const LATE_US: u32 = 80;

/// The advertising channels: (number, FREQUENCY = MHz - 2400).
const CHANNELS: [(u32, u32); 3] = [(37, 2), (38, 26), (39, 80)];

/// RADIO.SHORTS bits.
const READY_START: u32 = 1 << 0;
const END_DISABLE: u32 = 1 << 1;
const DISABLED_TXEN: u32 = 1 << 2;
const DISABLED_RXEN: u32 = 1 << 3;
const ADDRESS_RSSISTART: u32 = 1 << 4;

/// Advertising PDU types (the header's low 4 bits).
const ADV_IND: u8 = 0;
const ADV_DIRECT_IND: u8 = 1;
const ADV_NONCONN_IND: u8 = 2;
const SCAN_REQ: u8 = 3;
const SCAN_RSP: u8 = 4;
const ADV_SCAN_IND: u8 = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Not receiving (off, or between windows).
    Idle,
    /// Receiving advertisements.
    Rx,
    /// Sending a SCAN_REQ.
    TxReq,
    /// Receiving the SCAN_RSP.
    WaitRsp,
    /// Sending an advertisement (on CHANNELS[adv_ch]).
    AdvTx,
}

#[derive(Clone, Copy)]
struct Report {
    addr_type: u8,
    /// Most significant byte first (as printed: a4:c1:38:..).
    addr: [u8; 6],
    adv_type: u8,
    rssi: i8,
    len: u8,
    data: [u8; ADV_DATA_MAX],
}

const NO_REPORT: Report = Report {
    addr_type: 0,
    addr: [0; 6],
    adv_type: 0,
    rssi: 0,
    len: 0,
    data: [0; ADV_DATA_MAX],
};

#[derive(Clone, Copy)]
struct Seen {
    /// As received (least significant byte first).
    addr: [u8; 6],
    /// Bit 0: the address type; bit 1: a scan response.
    kind: u8,
    /// FNV-1a of the data last reported.
    hash: u32,
}

struct State {
    /// `ble_active(1)` configured the radio.
    on: bool,
    phase: Phase,
    scanning: bool,
    active: bool,
    channel: usize,
    window_us: u32,
    interval_us: u32,
    /// When the scan ends (`now_us`), `u64::MAX`: until stopped.
    until_us: u64,
    /// A scan ended: `_IRQ_SCAN_DONE` waits for the script.
    done: bool,
    queue: [Report; QUEUE],
    head: usize,
    len: usize,
    seen: [Seen; SEEN],
    seen_len: usize,
    /// The address a request went to (as received).
    req_addr: [u8; 6],
    /// Within a scan window (TIMER2): after an advertisement, receive again.
    listening: bool,
    advertising: bool,
    adv_interval_us: u32,
    adv_ch: usize,
    /// The advertisement's address (as sent: least significant byte first).
    adv_addr: [u8; 6],
    adv_data: [u8; ADV_DATA_MAX],
    adv_len: usize,
    /// xorshift32: the advertising delays.
    rng: u32,
    stats: Stats,
}

#[derive(Clone, Copy, Default)]
pub struct Stats {
    pub packets: u32,
    pub crc_errors: u32,
    pub requests: u32,
    pub responses: u32,
    pub late: u32,
    pub dropped: u32,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    on: false,
    phase: Phase::Idle,
    scanning: false,
    active: false,
    channel: 0,
    window_us: 0,
    interval_us: 0,
    until_us: 0,
    done: false,
    queue: [NO_REPORT; QUEUE],
    head: 0,
    len: 0,
    seen: [Seen {
        addr: [0; 6],
        kind: 0,
        hash: 0,
    }; SEEN],
    seen_len: 0,
    req_addr: [0; 6],
    listening: false,
    advertising: false,
    adv_interval_us: 0,
    adv_ch: 0,
    adv_addr: [0; 6],
    adv_data: [0; ADV_DATA_MAX],
    adv_len: 0,
    rng: 0,
    stats: Stats {
        packets: 0,
        crc_errors: 0,
        requests: 0,
        responses: 0,
        late: 0,
        dropped: 0,
    },
}));

/// The radio's packet buffers (it reads and writes them by DMA): S0 (the
/// header byte), LENGTH, then up to 255 bytes.
static mut RX_BUF: [u8; 258] = [0; 258];
/// SCAN_REQ: header, length 12, ScanA, AdvA.
static mut REQ_BUF: [u8; 14] = [0; 14];
/// The advertisement: header, length, AdvA, up to 31 bytes of data.
static mut ADV_BUF: [u8; 39] = [0; 39];

fn radio() -> &'static pac::radio::RegisterBlock {
    // SAFETY: only this module uses the RADIO
    unsafe { &*pac::RADIO::ptr() }
}

fn timer() -> &'static pac::timer0::RegisterBlock {
    // SAFETY: only this module uses TIMER2
    unsafe { &*pac::TIMER2::ptr() }
}

fn timer3() -> &'static pac::timer3::RegisterBlock {
    // SAFETY: only this module uses TIMER3
    unsafe { &*pac::TIMER3::ptr() }
}

fn rx_buf() -> u32 {
    core::ptr::addr_of!(RX_BUF) as u32
}

fn req_buf() -> u32 {
    core::ptr::addr_of!(REQ_BUF) as u32
}

/// The chip's random static address (FICR.DEVICEADDR), least significant
/// byte first; the top two bits set, as a static address has them.
fn own_addr() -> [u8; 6] {
    // SAFETY: reads of FICR words
    let (lo, hi) = unsafe {
        (
            core::ptr::read_volatile(0x1000_00A4 as *const u32),
            core::ptr::read_volatile(0x1000_00A8 as *const u32),
        )
    };
    let mut a = [0u8; 6];
    a[..4].copy_from_slice(&lo.to_le_bytes());
    a[4..].copy_from_slice(&(hi as u16 | 0xC000).to_le_bytes());
    a
}

/// `ble_mac()`: the address, most significant byte first.
pub fn mac() -> [u8; 6] {
    let mut a = own_addr();
    a.reverse();
    a
}

fn rx_shorts(active: bool) -> u32 {
    READY_START | ADDRESS_RSSISTART | END_DISABLE | if active { DISABLED_TXEN } else { 0 }
}

/// Stops the radio whatever it does (no shortcut starts it again).
fn radio_stop() {
    let r = radio();
    // SAFETY: RADIO's tasks and registers; STATE 0 is Disabled
    unsafe {
        r.shorts.write(|w| w.bits(0));
        r.tasks_disable.write(|w| w.bits(1));
        for _ in 0..10_000 {
            if r.state.read().bits() == 0 {
                break;
            }
        }
        r.events_ready.write(|w| w.bits(0));
        r.events_end.write(|w| w.bits(0));
        r.events_disabled.write(|w| w.bits(0));
    }
}

/// Receives on the scan's channel (stopping whatever ran).
fn start_rx(s: &mut State) {
    radio_stop();
    let r = radio();
    let (number, freq) = CHANNELS[s.channel];
    // SAFETY: RADIO's registers while it's disabled
    unsafe {
        r.frequency.write(|w| w.bits(freq));
        r.datawhiteiv.write(|w| w.bits(number));
        // The radio keeps the TIFS (a request 150 us after the packet) only
        // with the default ramp-up (140 us): fast (40 us) sent requests 100
        // us early, and 1 in 100 was answered. Passive scans ramp up fast
        let fast = if s.active { 0 } else { 1 };
        r.modecnf0.write(|w| w.bits(fast | 2 << 8));
        r.packetptr.write(|w| w.bits(rx_buf()));
        r.shorts.write(|w| w.bits(rx_shorts(s.active)));
        r.tasks_rxen.write(|w| w.bits(1));
    }
    s.phase = Phase::Rx;
}

/// Sends the advertisement on CHANNELS[s.adv_ch] (stopping whatever ran).
fn tx_adv(s: &mut State) {
    radio_stop();
    let r = radio();
    let (number, freq) = CHANNELS[s.adv_ch];
    // SAFETY: RADIO's registers while it's disabled; ADV_BUF is only
    // written while the radio isn't sending it (`build_adv` stops it)
    unsafe {
        r.frequency.write(|w| w.bits(freq));
        r.datawhiteiv.write(|w| w.bits(number));
        r.modecnf0.write(|w| w.bits(1 | 2 << 8)); // fast ramp-up: no TIFS here
        r.packetptr
            .write(|w| w.bits(core::ptr::addr_of!(ADV_BUF) as u32));
        r.shorts.write(|w| w.bits(READY_START | END_DISABLE));
        r.tasks_txen.write(|w| w.bits(1));
    }
    s.phase = Phase::AdvTx;
}

/// After an advertisement: the scan goes on, if one runs and is in its window.
fn resume(s: &mut State) {
    if s.scanning && s.listening {
        start_rx(s);
    } else {
        radio_stop();
        s.phase = Phase::Idle;
    }
}

/// The advertisement's packet, from its address and data.
fn build_adv(s: &State) {
    // SAFETY: called with the radio not sending it (in a critical section,
    // where no event of it is handled; a send in progress is stopped first)
    unsafe {
        let b = &mut *core::ptr::addr_of_mut!(ADV_BUF);
        b[0] = ADV_NONCONN_IND | 1 << 6; // from a random address
        b[1] = (6 + s.adv_len) as u8;
        b[2..8].copy_from_slice(&s.adv_addr);
        b[8..8 + s.adv_len].copy_from_slice(&s.adv_data[..s.adv_len]);
    }
}

fn timer3_stop() {
    let t = timer3();
    // SAFETY: TIMER3's tasks and events
    unsafe {
        t.tasks_stop.write(|w| w.bits(1));
        t.intenclr.write(|w| w.bits(u32::MAX));
        t.events_compare[0].write(|w| w.bits(0));
    }
}

/// TIMER3: COMPARE[0] at each advertising event (cleared by it), 1 MHz; the
/// first one in `first_us`.
fn timer3_start(first_us: u32) {
    timer3_stop();
    let t = timer3();
    // SAFETY: TIMER3's configuration while it's stopped
    unsafe {
        t.mode.write(|w| w.bits(0));
        t.bitmode.write(|w| w.bits(3));
        t.prescaler.write(|w| w.bits(4));
        t.cc[0].write(|w| w.bits(first_us));
        t.shorts.write(|w| w.bits(1)); // COMPARE0_CLEAR
        t.intenset.write(|w| w.bits(1 << 16));
        t.tasks_clear.write(|w| w.bits(1));
        t.tasks_start.write(|w| w.bits(1));
    }
}

/// Sets the radio up for BLE advertising channels (`ble_active(1)`).
fn configure() {
    radio_stop();
    let r = radio();
    // SAFETY: RADIO's configuration while it's disabled; PPI's fixed
    // channel 27 (RADIO END -> TIMER0 CAPTURE[2]): the packets' end times
    unsafe {
        r.power.write(|w| w.bits(1));
        // Ble_1Mbit
        r.mode.write(|w| w.bits(3));
        // LFLEN 8 bits, S0 1 byte, S1 none
        r.pcnf0.write(|w| w.bits(8 | 1 << 8));
        // MAXLEN 255, base address 3 bytes, little endian, whitening
        r.pcnf1.write(|w| w.bits(255 | 3 << 16 | 1 << 25));
        r.base0.write(|w| w.bits(0x89BE_D600));
        r.prefix0.write(|w| w.bits(0x8E));
        r.txaddress.write(|w| w.bits(0));
        r.rxaddresses.write(|w| w.bits(1));
        // CRC: 3 bytes, the address not included
        r.crccnf.write(|w| w.bits(3 | 1 << 8));
        r.crcpoly.write(|w| w.bits(0x0000_065B));
        r.crcinit.write(|w| w.bits(0x0055_5555));
        r.tifs.write(|w| w.bits(150));
        // 0 dBm
        r.txpower.write(|w| w.bits(0));
        // Interrupts: READY (bit 0), END (bit 3)
        r.intenclr.write(|w| w.bits(u32::MAX));
        r.intenset.write(|w| w.bits(1 | 1 << 3));
        // (and none of the other fixed channels that touch the radio or
        // TIMER0: 20-22 would start the radio at TIMER0's wraps, 26 would
        // overwrite the clock's CC[1])
        let ppi = &*pac::PPI::ptr();
        ppi.chenclr
            .write(|w| w.bits(0b1111_0111_1111 << 20 & !(1 << 27)));
        ppi.chenset.write(|w| w.bits(1 << 27));
        // The request's fixed part: SCAN_REQ from a random address
        let req = &mut *core::ptr::addr_of_mut!(REQ_BUF);
        req[0] = SCAN_REQ | 1 << 6;
        req[1] = 12;
        req[2..8].copy_from_slice(&own_addr());
        req[8..14].fill(0);
        let mut nvic = cortex_m::Peripherals::steal().NVIC;
        // Above the UART and USB, below TIMER0 (the clock's wraps); RADIO
        // and TIMER2 alike, so neither interrupts the other
        nvic.set_priority(pac::Interrupt::RADIO, 0x20);
        nvic.set_priority(pac::Interrupt::TIMER2, 0x20);
        nvic.set_priority(pac::Interrupt::TIMER3, 0x20);
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::RADIO);
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::TIMER2);
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::TIMER3);
    }
}

fn timer_stop() {
    let t = timer();
    // SAFETY: TIMER2's tasks and events
    unsafe {
        t.tasks_stop.write(|w| w.bits(1));
        t.intenclr.write(|w| w.bits(u32::MAX));
        t.events_compare[0].write(|w| w.bits(0));
        t.events_compare[1].write(|w| w.bits(0));
    }
}

/// TIMER2: COMPARE[1] every interval (the next channel), COMPARE[0] after
/// the window (the radio off until then), at 1 MHz.
fn timer_start(window_us: u32, interval_us: u32) {
    timer_stop();
    let t = timer();
    // SAFETY: TIMER2's configuration while it's stopped
    unsafe {
        t.mode.write(|w| w.bits(0));
        t.bitmode.write(|w| w.bits(3));
        t.prescaler.write(|w| w.bits(4));
        t.cc[0].write(|w| w.bits(window_us));
        t.cc[1].write(|w| w.bits(interval_us));
        t.shorts.write(|w| w.bits(1 << 1)); // COMPARE1_CLEAR
        let window_int = if window_us < interval_us { 1 << 16 } else { 0 };
        t.intenset.write(|w| w.bits(1 << 17 | window_int));
        t.tasks_clear.write(|w| w.bits(1));
        t.tasks_start.write(|w| w.bits(1));
    }
}

fn now_us() -> u64 {
    crate::clock::now_us()
}

impl State {
    fn stop_scan(&mut self) {
        timer_stop();
        if self.phase != Phase::AdvTx {
            radio_stop();
            self.phase = Phase::Idle;
        }
        self.listening = false;
        if self.scanning {
            self.scanning = false;
            self.done = true;
        }
    }

    /// The device's entry in this scan's list, if any.
    fn seen(&self, addr: &[u8; 6], kind: u8) -> Option<usize> {
        self.seen[..self.seen_len]
            .iter()
            .position(|e| e.kind == kind && e.addr == *addr)
    }

    /// Queues a packet for the script, unless it's a duplicate.
    fn report(&mut self, pdu: &[u8], rssi: i8) {
        let header = pdu[0];
        let len = pdu[1] as usize;
        let kind = header & 0x0F;
        let adv_type = match kind {
            ADV_IND => 0,
            ADV_DIRECT_IND => 1,
            ADV_SCAN_IND => 2,
            ADV_NONCONN_IND => 3,
            SCAN_RSP => 4,
            _ => return,
        };
        if !(6..=37).contains(&len) {
            return;
        }
        let mut addr = [0u8; 6];
        addr.copy_from_slice(&pdu[2..8]);
        let data: &[u8] = if kind == ADV_DIRECT_IND {
            &[]
        } else {
            &pdu[8..2 + len]
        };
        let tag = (header >> 6) & 1 | if kind == SCAN_RSP { 2 } else { 0 };
        let hash = data.iter().fold(0x811C_9DC5u32, |h, &b| {
            (h ^ b as u32).wrapping_mul(0x0100_0193)
        });
        let known = self.seen(&addr, tag);
        if known.is_some_and(|i| self.seen[i].hash == hash) {
            return;
        }
        // Full: dropped, and not remembered (it's reported when it comes again)
        if self.len == QUEUE {
            self.stats.dropped += 1;
            return;
        }
        match known {
            Some(i) => self.seen[i].hash = hash,
            None if self.seen_len < SEEN => {
                self.seen[self.seen_len] = Seen {
                    addr,
                    kind: tag,
                    hash,
                };
                self.seen_len += 1;
            }
            None => {}
        }
        let r = &mut self.queue[(self.head + self.len) % QUEUE];
        self.len += 1;
        r.addr_type = (header >> 6) & 1;
        for (i, b) in addr.iter().rev().enumerate() {
            r.addr[i] = *b;
        }
        r.adv_type = adv_type;
        r.rssi = rssi;
        let n = data.len().min(ADV_DATA_MAX);
        r.len = n as u8;
        r.data[..n].copy_from_slice(&data[..n]);
    }

    /// The radio finished a packet (received or sent).
    fn on_end(&mut self) {
        let r = radio();
        let crc_ok = r.crcstatus.read().bits() & 1 == 1;
        let rssi = -(r.rssisample.read().bits() as i32 & 0x7F) as i8;
        // SAFETY: the radio is done with the buffer until the next START,
        // which only this handler (or one at its priority) triggers
        let pdu = unsafe { &*core::ptr::addr_of!(RX_BUF) };
        match self.phase {
            Phase::Rx => {
                self.stats.packets += 1;
                let kind = pdu[0] & 0x0F;
                let mut addr = [0u8; 6];
                addr.copy_from_slice(&pdu[2..8]);
                let tag = (pdu[0] >> 6) & 1 | 2;
                let want = self.active
                    && crc_ok
                    && (kind == ADV_IND || kind == ADV_SCAN_IND)
                    && (6..=37).contains(&pdu[1])
                    && self.seen(&addr, tag).is_none();
                let mut sending = false;
                if want {
                    // The time since the packet's end (TIMER0 CC[2], by
                    // PPI); CC[3] is now
                    // SAFETY: TIMER0's CAPTURE[3] (CC[3] is this module's)
                    let elapsed = unsafe {
                        let t0 = &*pac::TIMER0::ptr();
                        t0.tasks_capture[3].write(|w| w.bits(1));
                        t0.cc[3].read().bits().wrapping_sub(t0.cc[2].read().bits())
                    };
                    if elapsed <= LATE_US {
                        // SAFETY: the transmitter reads it at its START, not
                        // before the ramp-up ends (40 us from now at least)
                        unsafe {
                            let req = &mut *core::ptr::addr_of_mut!(REQ_BUF);
                            req[0] = SCAN_REQ | 1 << 6 | (pdu[0] & 1 << 6) << 1;
                            req[8..14].copy_from_slice(&addr);
                            // After it: receive the response (TIFS again)
                            r.shorts.write(|w| {
                                w.bits(
                                    READY_START | ADDRESS_RSSISTART | END_DISABLE | DISABLED_RXEN,
                                )
                            });
                        }
                        self.req_addr = addr;
                        self.phase = Phase::TxReq;
                        self.stats.requests += 1;
                        sending = true;
                    } else {
                        self.stats.late += 1;
                    }
                }
                if crc_ok {
                    self.report(pdu, rssi);
                } else {
                    self.stats.crc_errors += 1;
                }
                if !sending {
                    start_rx(self);
                }
            }
            Phase::TxReq => {
                // The request is out; the radio turns to receive by itself
                self.phase = Phase::WaitRsp;
            }
            Phase::WaitRsp => {
                self.stats.packets += 1;
                if crc_ok {
                    if pdu[0] & 0x0F == SCAN_RSP && pdu[2..8] == self.req_addr {
                        self.stats.responses += 1;
                    }
                    self.report(pdu, rssi);
                } else {
                    self.stats.crc_errors += 1;
                }
                start_rx(self);
            }
            Phase::AdvTx => {
                self.adv_ch += 1;
                if self.adv_ch < CHANNELS.len() {
                    tx_adv(self);
                } else {
                    resume(self);
                }
            }
            Phase::Idle => radio_stop(),
        }
    }

    fn stop_adv(&mut self) {
        timer3_stop();
        self.advertising = false;
        if self.phase == Phase::AdvTx {
            resume(self);
        }
    }

    /// Ends the scan if its time is up (from the main code and TIMER2).
    fn check_time(&mut self) {
        if self.scanning && now_us() >= self.until_us {
            self.stop_scan();
        }
    }
}

#[interrupt]
fn RADIO() {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        let r = radio();
        // READY first: one pending with an END belongs to the receive that
        // ended (a transmitter's READY comes over 100 us after the END, and
        // an END handled that late stops the transmitter)
        if r.events_ready.read().bits() != 0 {
            // SAFETY: clearing the event; PACKETPTR is read at the next
            // START (this READY's START has read it already)
            unsafe {
                r.events_ready.write(|w| w.bits(0));
                match s.phase {
                    // A receive started: a transmission after it sends the
                    // request's buffer, never the received packet
                    Phase::Rx if s.active => r.packetptr.write(|w| w.bits(req_buf())),
                    // The request's START: the response goes to RX_BUF
                    Phase::TxReq => r.packetptr.write(|w| w.bits(rx_buf())),
                    _ => {}
                }
            }
        }
        if r.events_end.read().bits() != 0 {
            // SAFETY: clearing the event
            unsafe { r.events_end.write(|w| w.bits(0)) };
            s.on_end();
        }
        // Read back: the clears have reached the radio before returning
        let _ = r.events_end.read().bits();
    });
}

#[interrupt]
fn TIMER2() {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        let t = timer();
        if t.events_compare[0].read().bits() != 0 {
            // SAFETY: clearing the event
            unsafe { t.events_compare[0].write(|w| w.bits(0)) };
            // The window is over: quiet until the next interval (an
            // advertisement being sent finishes first)
            s.listening = false;
            if s.phase != Phase::AdvTx {
                radio_stop();
                s.phase = Phase::Idle;
            }
        }
        if t.events_compare[1].read().bits() != 0 {
            // SAFETY: clearing the event
            unsafe { t.events_compare[1].write(|w| w.bits(0)) };
            s.check_time();
            if s.scanning {
                s.channel = (s.channel + 1) % CHANNELS.len();
                s.listening = true;
                if s.phase != Phase::AdvTx {
                    start_rx(&mut s);
                }
            }
        }
        let _ = t.events_compare[1].read().bits();
    });
}

#[interrupt]
fn TIMER3() {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        let t = timer3();
        if t.events_compare[0].read().bits() != 0 {
            // SAFETY: clearing the event; the timer restarted from 0 at the
            // compare (COMPARE0_CLEAR): the next event is CC[0] from now
            unsafe { t.events_compare[0].write(|w| w.bits(0)) };
            let mut x = s.rng;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            s.rng = x;
            let next = s.adv_interval_us + x % 10_001;
            // SAFETY: the next event's time
            unsafe { t.cc[0].write(|w| w.bits(next)) };
            // A scan's request and response are given up for it
            s.adv_ch = 0;
            tx_adv(&mut s);
        }
        let _ = t.events_compare[0].read().bits();
    });
}

/// `ble_active([on])`: on configures the radio; off stops a scan.
pub fn set_active(on: bool) {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        if on && !s.on {
            configure();
            s.on = true;
        } else if !on && s.on {
            s.stop_adv();
            s.stop_scan();
            radio_stop();
            s.phase = Phase::Idle;
            s.on = false;
        }
    });
}

pub fn is_active() -> bool {
    cortex_m::interrupt::free(|cs| STATE.borrow(cs).borrow().on)
}

/// `ble_scan(duration_ms, interval_us, window_us, active)`: a negative
/// duration stops the scan, 0 scans until stopped. Starting one stops the
/// last (its `_IRQ_SCAN_DONE` comes first).
pub fn scan(duration_ms: i64, interval_us: i64, window_us: i64, active: bool) -> Result<(), Error> {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        if !s.on {
            return Err(Error::IoError);
        }
        s.stop_scan();
        if duration_ms < 0 {
            return Ok(());
        }
        // As the HCI allows: 2.5 ms to 10.24 s, the window within the interval
        let range = 2_500..=10_240_000;
        if !range.contains(&interval_us) || !range.contains(&window_us) || window_us > interval_us {
            return Err(Error::ValueError);
        }
        s.active = active;
        s.window_us = window_us as u32;
        s.interval_us = interval_us as u32;
        s.until_us = match duration_ms {
            0 => u64::MAX,
            ms => now_us().saturating_add(ms as u64 * 1000),
        };
        s.seen_len = 0;
        s.stats = Stats::default();
        s.done = false;
        s.scanning = true;
        s.listening = true;
        s.channel = 0;
        if s.phase != Phase::AdvTx {
            start_rx(&mut s);
        }
        let (w, i) = (s.window_us, s.interval_us);
        timer_start(w, i);
        Ok(())
    })
}

pub fn scanning() -> bool {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        s.check_time();
        s.scanning
    })
}

/// Something waits for the script's handler.
pub fn pending() -> bool {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        s.check_time();
        s.len > 0 || s.done
    })
}

/// `ble_event()`: the next report `(5, addr_type, addr, adv_type, rssi,
/// adv_data)`, then `(6,)` once a scan has ended, else `None`.
pub fn next_event(out: &mut Returns<'_>) -> Result<(), Error> {
    let (report, done) = cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        s.check_time();
        if s.len > 0 {
            let r = s.queue[s.head];
            s.head = (s.head + 1) % QUEUE;
            s.len -= 1;
            (Some(r), false)
        } else {
            (None, core::mem::take(&mut s.done))
        }
    });
    if let Some(r) = report {
        out.begin_tuple()?;
        out.int(IRQ_SCAN_RESULT)?;
        out.int(r.addr_type as i64)?;
        out.bytes(&r.addr)?;
        out.int(r.adv_type as i64)?;
        out.int(r.rssi as i64)?;
        out.bytes(&r.data[..r.len as usize])?;
        return out.end();
    }
    if done {
        out.begin_tuple()?;
        out.int(IRQ_SCAN_DONE)?;
        return out.end();
    }
    out.none()
}

/// This scan's counters (`ble_stats()`).
pub fn stats() -> Stats {
    cortex_m::interrupt::free(|cs| STATE.borrow(cs).borrow().stats)
}

/// A soft reset: the radio off, nothing queued.
pub fn reset() {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        s.stop_adv();
        s.stop_scan();
        radio_stop();
        s.phase = Phase::Idle;
        s.on = false;
        s.done = false;
        s.len = 0;
    });
}

/// Runs `f` (a flash erase or write: the CPU stalls for up to 85 ms) with
/// the radio quiet, then goes on scanning.
pub fn quiet<T>(f: impl FnOnce() -> T) -> T {
    let was = cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        let was = (s.scanning, s.advertising);
        timer_stop();
        timer3_stop();
        radio_stop();
        s.phase = Phase::Idle;
        was
    });
    let result = f();
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        if was.0 && s.scanning {
            s.listening = true;
            start_rx(&mut s);
            let (w, i) = (s.window_us, s.interval_us);
            timer_start(w, i);
        }
        if was.1 && s.advertising {
            let first = s.adv_interval_us;
            timer3_start(first);
        }
    });
    result
}

/// `ble_advertise(interval_us, adv, set_adv, resp, set_resp)` (the ESP32's
/// function): a negative interval stops; `adv` None keeps the last data.
/// Scan responses aren't sent (ADV_NONCONN_IND): `resp` is ignored.
pub fn advertise(interval_us: i64, adv: Option<&[u8]>) -> Result<(), Error> {
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        if !s.on {
            return Err(Error::IoError);
        }
        if interval_us < 0 {
            s.stop_adv();
            return Ok(());
        }
        if let Some(data) = adv {
            if data.len() > ADV_DATA_MAX {
                return Err(Error::ValueError);
            }
            s.adv_data[..data.len()].copy_from_slice(data);
            s.adv_len = data.len();
        }
        if interval_us > 10_240_000 {
            return Err(Error::ValueError);
        }
        if s.adv_addr == [0; 6] {
            s.adv_addr = own_addr();
        }
        if s.rng == 0 {
            // SAFETY: a read of FICR.DEVICEID[0]
            s.rng = unsafe { core::ptr::read_volatile(0x1000_0060 as *const u32) } | 1;
        }
        let was = s.advertising;
        // A packet being sent is finished with the old data: changed between
        // events only (the next one is at least 100 ms away)
        if s.phase == Phase::AdvTx {
            resume(&mut s);
        }
        s.adv_interval_us = (interval_us as u32).max(100_000);
        build_adv(&s);
        s.advertising = true;
        if !was {
            timer3_start(1000);
        }
        Ok(())
    })
}

pub fn advertising() -> bool {
    cortex_m::interrupt::free(|cs| STATE.borrow(cs).borrow().advertising)
}

/// `ble_adv_address(addr)`: the address advertisements are sent from (6
/// bytes, most significant first; its top two bits are set: a random static
/// address); `b''`: the chip's own again.
pub fn set_adv_address(addr: &[u8]) -> Result<(), Error> {
    let mut a = match addr.len() {
        0 => own_addr(),
        6 => {
            let mut a = [0u8; 6];
            for (i, b) in addr.iter().rev().enumerate() {
                a[i] = *b;
            }
            a[5] |= 0xC0;
            a
        }
        _ => return Err(Error::ValueError),
    };
    cortex_m::interrupt::free(|cs| {
        let mut s = STATE.borrow(cs).borrow_mut();
        core::mem::swap(&mut s.adv_addr, &mut a);
        if s.phase == Phase::AdvTx {
            resume(&mut s);
        }
        build_adv(&s);
    });
    Ok(())
}
