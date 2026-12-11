//! The nRF52840's functions for scripts (`HardwareBridge`): the same names,
//! arguments and constants as the other boards' (pin_mode, sleep_ms,
//! cpu_info, ...), so the frozen `machine` and `time` modules from
//! micropython-esp32/modules run unchanged and scripts move between boards.

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Returns};
use nrf52840_pac as pac;

use crate::ble;
use crate::clock;
use crate::gpio::{self, PinId};
use crate::uart;

pub const PWRON_RESET: i64 = 1;
pub const HARD_RESET: i64 = 2;
pub const WDT_RESET: i64 = 3;
pub const DEEPSLEEP_RESET: i64 = 4;
pub const SOFT_RESET: i64 = 5;

/// The blue LED: P0.15, lit when high.
pub const LED_PIN: i64 = 15;

const FUNCTIONS: &[HwFn] = &[
    HwFn::new("sleep_ms", "ms", "Wait ms milliseconds"),
    HwFn::new("sleep_us", "us", "Wait us microseconds"),
    HwFn::new("delay_ms", "ms", "Same as sleep_ms"),
    HwFn::new("ticks_ms", "", "Milliseconds since boot"),
    HwFn::new("ticks_us", "", "Microseconds since boot"),
    HwFn::new("ticks_diff", "new, old", "new - old"),
    HwFn::new(
        "pin_mode",
        "pin, mode",
        "mode: OUT, IN, IN_PULLUP, IN_PULLDOWN, OUT_OD, OUT_OD_PULLUP",
    ),
    HwFn::new("pin_write", "pin, value", "Set an output pin to 0 or 1"),
    HwFn::new("pin_read", "pin", "Read a pin: 0 or 1"),
    HwFn::new("pin_toggle", "pin", "Invert an output pin"),
    HwFn::new("led_on", "", "The blue LED on (P0.15)"),
    HwFn::new("led_off", "", "The blue LED off"),
    HwFn::new("reset", "", "Restart the board"),
    HwFn::new(
        "bootloader",
        "",
        "Restart into the UF2 bootloader (its USB drive, for make flash)",
    ),
    HwFn::new(
        "reset_cause",
        "",
        "PWRON_RESET, HARD_RESET, WDT_RESET, SOFT_RESET, ...",
    ),
    HwFn::new("unique_id", "", "The chip's 64-bit device ID (8 bytes)").returning_bytes(),
    HwFn::new("cpu_freq", "", "CPU clock in Hz"),
    HwFn::with_args(
        "rtc_set",
        1,
        2,
        "seconds, [microseconds]",
        "Set the clock: seconds since 2000-01-01 (UTC)",
    ),
    HwFn::new(
        "cpu_info",
        "",
        "Chip, CPU, memory and build details as a dict (machine.lscpu())",
    )
    .returning_values(),
    HwFn::with_args(
        "uart_init",
        2,
        3,
        "tx, rx, [baud]",
        "UART0 on these pins (default 115200 baud; tx == rx: a loopback)",
    ),
    HwFn::new("uart_write", "data", "Send bytes or a str; returns how many"),
    HwFn::with_args(
        "uart_read",
        0,
        2,
        "[n], [timeout_ms]",
        "Up to n received bytes (default 64), waiting up to timeout_ms",
    )
    .returning_bytes(),
    HwFn::new("uart_any", "", "Number of received bytes waiting"),
    HwFn::with_args(
        "ble_active",
        0,
        1,
        "[on]",
        "Bluetooth LE on/off; returns whether it's on (use bluetooth.BLE)",
    ),
    HwFn::new(
        "ble_scan",
        "duration_ms, interval_us, window_us, active",
        "Scan for advertising devices (duration -1: stop, 0: until stopped)",
    ),
    HwFn::new(
        "ble_event",
        "",
        "The next scan event: (5, addr_type, addr, adv_type, rssi, adv_data), (6,) or None",
    )
    .returning_values(),
    HwFn::new("ble_irq", "on", "Whether scan events go to the event loop (event 200)"),
    HwFn::new("ble_scanning", "", "Whether a scan is running"),
    HwFn::new("ble_dropped", "", "Reports dropped in this scan (the queue of 32 was full)"),
    HwFn::new("ble_mac", "", "The Bluetooth address (6 bytes; the chip's random static one)")
        .returning_bytes(),
    HwFn::new(
        "ble_advertise",
        "interval_us, adv, set_adv, resp, set_resp",
        "Advertise, non-connectable (interval -1: stop); set_adv 0 keeps the last data (use bluetooth.BLE)",
    ),
    HwFn::new("ble_advertising", "", "Whether it's advertising"),
    HwFn::new(
        "ble_adv_address",
        "addr",
        "The address to advertise from (6 bytes, a random static one; b'': the chip's)",
    ),
    HwFn::new(
        "ble_stats",
        "",
        "This scan's (packets, CRC errors, requests, responses, late, dropped)",
    )
    .returning_values(),
    HwFn::with_args(
        "cpu_bench",
        1,
        2,
        "name, [pin]",
        "A native speed test: operations, bytes or toggles per second (use machine.bench())",
    ),
];

/// MicroPython's `utime` (the frozen `time` module adds `mktime` on top).
const TIME_MODULE: Module = Module {
    name: "utime",
    doc: "Delays, timestamps and the clock (MicroPython names)",
    functions: &[
        HwFn::new("sleep", "s", "Wait s seconds (a float: 0.5)"),
        HwFn::new("sleep_ms", "ms", "Wait ms milliseconds"),
        HwFn::new("sleep_us", "us", "Wait us microseconds"),
        HwFn::new("ticks_ms", "", "Milliseconds since boot"),
        HwFn::new("ticks_us", "", "Microseconds since boot"),
        HwFn::new("ticks_diff", "new, old", "new - old"),
        HwFn::new("ticks_add", "ticks, delta", "ticks + delta"),
        HwFn::new("time", "", "Seconds since 2000-01-01 (UTC), from the clock"),
        HwFn::new("time_ns", "", "Nanoseconds since 2000-01-01 (UTC)"),
        HwFn::with_args(
            "gmtime",
            0,
            1,
            "[secs]",
            "(year, month, mday, hour, minute, second, weekday, yearday)",
        )
        .returning_values(),
        HwFn::with_args(
            "localtime",
            0,
            1,
            "[secs]",
            "The same as gmtime: the board has no time zone",
        )
        .returning_values(),
        HwFn::new(
            "_mktime",
            "year, month, mday, hour, minute, second",
            "Seconds since 2000 (time.mktime takes the tuple)",
        ),
    ],
    constants: &[],
};

const CONSTANTS: &[(&str, i64)] = &[
    ("OUT", gpio::OUT),
    ("IN", gpio::IN),
    ("IN_PULLUP", gpio::IN_PULLUP),
    ("IN_PULLDOWN", gpio::IN_PULLDOWN),
    ("OUT_OD", gpio::OUT_OD),
    ("OUT_OD_PULLUP", gpio::OUT_OD_PULLUP),
    ("HIGH", 1),
    ("LOW", 0),
    ("PWRON_RESET", PWRON_RESET),
    ("HARD_RESET", HARD_RESET),
    ("WDT_RESET", WDT_RESET),
    ("DEEPSLEEP_RESET", DEEPSLEEP_RESET),
    ("SOFT_RESET", SOFT_RESET),
    ("D0", gpio::LABELS[0].1),
    ("D1", gpio::LABELS[1].1),
    ("D2", gpio::LABELS[2].1),
    ("D3", gpio::LABELS[3].1),
    ("D4", gpio::LABELS[4].1),
    ("D5", gpio::LABELS[5].1),
    ("D6", gpio::LABELS[6].1),
    ("D7", gpio::LABELS[7].1),
    ("D8", gpio::LABELS[8].1),
    ("D9", gpio::LABELS[9].1),
    ("D10", gpio::LABELS[10].1),
    ("D14", gpio::LABELS[11].1),
    ("D15", gpio::LABELS[12].1),
    ("D16", gpio::LABELS[13].1),
    ("D18", gpio::LABELS[14].1),
    ("D19", gpio::LABELS[15].1),
    ("D20", gpio::LABELS[16].1),
    ("D21", gpio::LABELS[17].1),
    ("LED", LED_PIN),
    // The VCC pin's power switch (P0.13; high turns VCC off)
    ("VCC_OFF", 13),
];

/// Python modules built into the firmware: micropython-esp32's `machine`,
/// `time` and `bluetooth`, on the same functions.
pub static FROZEN_MODULES: &[(&str, &str)] = &[
    (
        "bluetooth",
        include_str!("../../micropython-esp32/modules/bluetooth.py"),
    ),
    (
        "ubluetooth",
        include_str!("../../micropython-esp32/modules/bluetooth.py"),
    ),
    (
        "machine",
        include_str!("../../micropython-esp32/modules/machine.py"),
    ),
    (
        "time",
        include_str!("../../micropython-esp32/modules/time.py"),
    ),
];

/// The longest frozen module's text (in flash): `bench`'s flash read test.
pub fn frozen_text() -> &'static str {
    FROZEN_MODULES
        .iter()
        .map(|&(_, text)| text)
        .max_by_key(|text| text.len())
        .unwrap_or("")
}

/// The LED on or off.
pub fn led(on: bool) {
    if let Ok(id) = PinId::new(LED_PIN) {
        gpio::write(id, on);
    }
}

/// A FICR word (factory information: IDs, sizes), by its offset.
fn ficr(offset: usize) -> u32 {
    // SAFETY: FICR (0x10000000) is read-only factory data; the offsets are
    // the product specification's
    unsafe { ((0x1000_0000 + offset) as *const u32).read_volatile() }
}

/// FICR.DEVICEID: 64 bits, most significant byte first.
fn device_id() -> [u8; 8] {
    let mut id = [0u8; 8];
    id[..4].copy_from_slice(&ficr(0x064).to_be_bytes());
    id[4..].copy_from_slice(&ficr(0x060).to_be_bytes());
    id
}

pub struct Board {
    /// Why the chip started (`reset_cause()`): POWER.RESETREAS at boot.
    reset_cause: i64,
    /// Scan events go to the script's handler (`ble_irq(1)`).
    ble_irq: bool,
    /// Sleeps stop for events (`HardwareBridge::set_events`).
    events_on: bool,
}

impl Board {
    pub fn new() -> Self {
        // SAFETY: POWER.RESETREAS, read once and cleared (its bits stay set
        // across resets until written back as 1s)
        let r = unsafe {
            let power = &*pac::POWER::ptr();
            let r = power.resetreas.read().bits();
            power.resetreas.write(|w| w.bits(r));
            r
        };
        // RESETPIN (0), DOG (1), SREQ (2: a software reset, also the
        // bootloader starting this firmware), LOCKUP (3), OFF (16: wake from
        // System OFF), none: power on
        let reset_cause = if r & 1 << 1 != 0 {
            WDT_RESET
        } else if r & 1 << 16 != 0 {
            DEEPSLEEP_RESET
        } else if r & 1 != 0 {
            HARD_RESET
        } else if r & 0b1100 != 0 {
            SOFT_RESET
        } else {
            PWRON_RESET
        };
        Self {
            reset_cause,
            ble_irq: false,
            events_on: false,
        }
    }

    fn ble_waiting(&self) -> bool {
        self.ble_irq && ble::pending()
    }

    fn sleep_ms(&mut self, ms: i64) -> Result<(), Error> {
        self.sleep_for_us(non_negative(ms)?.saturating_mul(1000) as u64)
    }

    /// Waits `us`: Ctrl-C on the console stops it. The CPU sleeps (WFI)
    /// between interrupts while more than a millisecond is left: TIMER1
    /// wakes it each millisecond.
    fn sleep_for_us(&mut self, us: u64) -> Result<(), Error> {
        let until = clock::now_us().saturating_add(us);
        loop {
            if micropython_port::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            let now = clock::now_us();
            if now >= until {
                return Ok(());
            }
            // A scan report for the script's handler: it runs now, and the
            // sleep goes on after it (`resume_sleep`)
            if self.events_on && self.ble_waiting() {
                let left_ms = (until - now).div_ceil(1000);
                return Err(Error::Pending(left_ms.min(u32::MAX as u64) as u32));
            }
            if until - now > 1500 {
                cortex_m::asm::wfi();
            }
        }
    }
}

fn non_negative(v: i64) -> Result<i64, Error> {
    if v < 0 {
        Err(Error::ValueError)
    } else {
        Ok(v)
    }
}

fn pin(v: i64) -> Result<PinId, Error> {
    PinId::new(v)
}

impl HardwareBridge for Board {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        match name {
            "sleep_ms" | "delay_ms" => self.sleep_ms(int(0)?).map(|()| None),
            "sleep_us" => {
                clock::delay_us(non_negative(int(0)?)? as u64);
                Ok(None)
            }
            "ticks_ms" => Ok(Some(clock::now_ms() as i64)),
            "ticks_us" => Ok(Some(clock::now_us() as i64)),
            "ticks_diff" => Ok(Some(int(0)?.wrapping_sub(int(1)?))),
            "pin_mode" => gpio::pin_mode(int(0)?, int(1)?).map(|()| None),
            "pin_write" => {
                gpio::write(pin(int(0)?)?, int(1)? != 0);
                Ok(None)
            }
            "pin_read" => Ok(Some(gpio::read(pin(int(0)?)?) as i64)),
            "pin_toggle" => {
                gpio::toggle(pin(int(0)?)?);
                Ok(None)
            }
            "led_on" | "led_off" => {
                gpio::pin_mode(LED_PIN, gpio::OUT)?;
                led(name == "led_on");
                Ok(None)
            }
            "reset" => {
                crate::usb::flush(50);
                cortex_m::peripheral::SCB::sys_reset()
            }
            "bootloader" => {
                crate::usb::flush(50);
                crate::usb::enter_bootloader()
            }
            "reset_cause" => Ok(Some(self.reset_cause)),
            "cpu_freq" => Ok(Some(crate::CPU_HZ as i64)),
            "rtc_set" => {
                let us = match args.get(1) {
                    Some(us) => us.int()?,
                    None => 0,
                };
                let wall = int(0)?
                    .checked_mul(1_000_000)
                    .and_then(|s| s.checked_add(us))
                    .ok_or(Error::ValueError)?;
                clock::set_wall_us(wall);
                Ok(None)
            }
            "uart_init" => {
                let baud = match args.get(2) {
                    Some(b) => b.int()?,
                    None => 115_200,
                };
                uart::init(pin(int(0)?)?, pin(int(1)?)?, baud).map(|()| None)
            }
            "uart_write" => uart::write(args[0].bytes()?).map(|n| Some(n as i64)),
            "uart_any" => {
                if !uart::running() {
                    return Err(Error::IoError);
                }
                Ok(Some(uart::any() as i64))
            }
            "ble_active" => {
                if let Some(on) = args.first() {
                    ble::set_active(on.int()? != 0);
                }
                Ok(Some(ble::is_active() as i64))
            }
            "ble_scan" => {
                let (duration, interval, window) = (int(0)?, int(1)?, int(2)?);
                ble::scan(duration, interval, window, int(3)? != 0).map(|()| None)
            }
            "ble_irq" => {
                self.ble_irq = int(0)? != 0;
                Ok(None)
            }
            "ble_scanning" => Ok(Some(ble::scanning() as i64)),
            "ble_advertise" => {
                let adv = if int(2)? != 0 {
                    Some(args[1].bytes()?)
                } else {
                    None
                };
                ble::advertise(int(0)?, adv).map(|()| None)
            }
            "ble_advertising" => Ok(Some(ble::advertising() as i64)),
            "ble_adv_address" => ble::set_adv_address(args[0].bytes()?).map(|()| None),
            "ble_dropped" => Ok(Some(ble::stats().dropped as i64)),
            "cpu_bench" => {
                let test = args[0].str()?;
                if test.starts_with("gpio") {
                    let n = args.get(1).ok_or(Error::TypeError)?.int()?;
                    let id = pin(n)?;
                    gpio::pin_mode(n, gpio::OUT)?;
                    let r = crate::bench::gpio(id, test).ok_or(Error::ValueError);
                    gpio::write(id, false); // it ends low
                    return r.map(Some);
                }
                crate::bench::run(test).map(Some).ok_or(Error::ValueError)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_bytes(&mut self, name: &str, args: &[Arg<'_>], out: &mut [u8]) -> Result<usize, Error> {
        match name {
            "uart_read" => {
                let n = match args.first() {
                    Some(a) => a.int()?,
                    None => 64,
                };
                let n = usize::try_from(n)
                    .map_err(|_| Error::ValueError)?
                    .min(out.len());
                let timeout = match args.get(1) {
                    Some(a) => non_negative(a.int()?)? as u64,
                    None => 0,
                };
                if !uart::running() {
                    return Err(Error::IoError);
                }
                let until = clock::now_us() + timeout * 1000;
                let mut got = 0;
                loop {
                    got += uart::read(&mut out[got..n]);
                    if got == n || clock::now_us() >= until {
                        return Ok(got);
                    }
                    if micropython_port::ABORT.load(Ordering::Relaxed) {
                        return Err(Error::Interrupted);
                    }
                    // the next byte (or a millisecond tick) wakes the CPU
                    cortex_m::asm::wfi();
                }
            }
            "unique_id" => {
                out[..8].copy_from_slice(&device_id());
                Ok(8)
            }
            "ble_mac" => {
                out[..6].copy_from_slice(&ble::mac());
                Ok(6)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_values(
        &mut self,
        module: Option<&str>,
        name: &str,
        args: &[Arg<'_>],
        out: &mut Returns<'_>,
    ) -> Result<(), Error> {
        match (module, name) {
            (None, "cpu_info") => cpu_info(self.reset_cause, out),
            (None, "ble_event") => ble::next_event(out),
            (None, "ble_stats") => {
                let st = ble::stats();
                out.begin_tuple()?;
                for v in [
                    st.packets,
                    st.crc_errors,
                    st.requests,
                    st.responses,
                    st.late,
                    st.dropped,
                ] {
                    out.int(v as i64)?;
                }
                out.end()
            }
            (Some("utime"), "gmtime" | "localtime") => {
                let secs = match args.first() {
                    Some(arg) => arg.int()?,
                    None => clock::wall_us().div_euclid(1_000_000),
                };
                let t = micropython_rs::calendar::gmtime(secs);
                out.begin_tuple()?;
                for v in [
                    t.year, t.month, t.mday, t.hour, t.minute, t.second, t.weekday, t.yearday,
                ] {
                    out.int(v)?;
                }
                out.end()
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_module(
        &mut self,
        _module: &str,
        name: &str,
        args: &[Arg<'_>],
    ) -> Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        match name {
            "sleep" => {
                let s = args[0].float()?;
                if !(0.0..=4.0e6).contains(&s) {
                    return Err(Error::ValueError);
                }
                self.sleep_ms((s * 1000.0) as i64).map(|()| None)
            }
            "ticks_add" => Ok(Some(int(0)?.wrapping_add(int(1)?))),
            "time" => Ok(Some(clock::wall_us().div_euclid(1_000_000))),
            "time_ns" => Ok(Some(clock::wall_us().saturating_mul(1000))),
            "_mktime" => Ok(Some(micropython_rs::calendar::mktime(
                int(0)?,
                int(1)?,
                int(2)?,
                int(3)?,
                int(4)?,
                int(5)?,
            ))),
            // sleep_ms, sleep_us, ticks_ms, ticks_us, ticks_diff
            _ => self.call_args(name, args),
        }
    }

    /// A soft reset stops the last session's UART (its pins go back to
    /// inputs) and Bluetooth.
    fn soft_reset(&mut self) {
        uart::stop();
        ble::reset();
        self.ble_irq = false;
        self.events_on = false;
    }

    fn poll_event(&mut self) -> Option<i64> {
        self.ble_waiting().then_some(ble::BLE_EVENT)
    }

    fn set_events(&mut self, on: bool) {
        self.events_on = on;
    }

    fn resume_sleep(&mut self, remaining_ms: u32) -> Result<(), Error> {
        self.sleep_for_us(remaining_ms as u64 * 1000)
    }

    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }

    fn modules(&self) -> &[Module] {
        &[TIME_MODULE]
    }

    fn constants(&self) -> &[(&'static str, i64)] {
        CONSTANTS
    }
}

/// The SoftDevice in flash, from its info struct at 0x3000 (magic
/// 0x51B1E5DB at +4, its ID at +0x10 and version at +0x14: 140 and
/// 6_001_001 for S140 6.1.1).
fn softdevice() -> Option<(u32, u32)> {
    // SAFETY: reads of the flash below this firmware (MBR and SoftDevice)
    unsafe {
        let word = |a: usize| (a as *const u32).read_volatile();
        if word(0x3004) != 0x51B1_E5DB {
            return None;
        }
        Some((word(0x3010), word(0x3014)))
    }
}

/// `cpu_info()`: what `machine.lscpu()` shows, with the other boards' keys
/// (sizes in bytes); `machine.py` fills in the Python heap.
fn cpu_info(reset_cause: i64, out: &mut Returns<'_>) -> Result<(), Error> {
    use core::fmt::Write;
    // FICR.INFO: PART (0x52840), VARIANT (four ASCII letters: AAD0, ...),
    // RAM and FLASH in KB
    let mut model = Text::<24>::new();
    let variant = ficr(0x104).to_be_bytes();
    let _ = write!(
        model,
        "nRF{:x}-{}",
        ficr(0x100),
        core::str::from_utf8(&variant).unwrap_or("?")
    );
    // FICR.DEVICEADDR: the Bluetooth address (a random static one: its top
    // two bits set), shown most significant byte first
    let (lo, hi) = (ficr(0x0A4), ficr(0x0A8));
    let mut addr = [0u8; 6];
    addr[..2].copy_from_slice(&((hi as u16) | 0xC000).to_be_bytes());
    addr[2..].copy_from_slice(&lo.to_be_bytes());
    let mut mac = Text::<24>::new();
    for (i, b) in addr.iter().enumerate() {
        let _ = write!(mac, "{}{:02x}", if i == 0 { "" } else { ":" }, b);
    }
    let mut sd = Text::<40>::new();
    match softdevice() {
        Some((id, version)) => {
            let _ = write!(
                sd,
                "S{} {}.{}.{} (kept, not used)",
                id,
                version / 1_000_000,
                version / 1000 % 1000,
                version % 1000
            );
        }
        None => {
            let _ = write!(sd, "none");
        }
    }
    let mut build = Text::<32>::new();
    let level = if cfg!(feature = "minimal") {
        "minimal"
    } else if cfg!(feature = "medium") {
        "medium"
    } else {
        "full"
    };
    let _ = write!(
        build,
        "{}{}",
        level,
        if cfg!(feature = "float32") {
            " float32"
        } else {
            ""
        }
    );
    let reset = match reset_cause {
        PWRON_RESET => "power on",
        WDT_RESET => "watchdog",
        DEEPSLEEP_RESET => "wake from System OFF",
        SOFT_RESET => "soft reset",
        _ => "reset pin",
    };
    // UICR.NFCPINS bit 0: P0.09/P0.10 (D10, D16) are the NFC antenna's
    // SAFETY: a read of UICR (0x10001000)
    let nfc = unsafe { (0x1000_120C as *const u32).read_volatile() } & 1 != 0;
    let text = |out: &mut Returns<'_>, key: &str, value: &str| -> Result<(), Error> {
        out.str(key)?;
        out.str(value)
    };
    let int = |out: &mut Returns<'_>, key: &str, value: i64| -> Result<(), Error> {
        out.str(key)?;
        out.int(value)
    };
    out.begin_dict()?;
    text(out, "Architecture", "armv7e-m")?;
    text(out, "Byte Order", "Little Endian")?;
    int(out, "CPU(s)", 1)?;
    text(out, "Vendor ID", "Nordic Semiconductor")?;
    text(out, "Model name", model.as_str())?;
    text(out, "CPU core", "Arm Cortex-M4F")?;
    int(out, "CPU MHz", (crate::CPU_HZ / 1_000_000) as i64)?;
    int(out, "CPU max MHz", 64)?;
    text(
        out,
        "Clock source",
        "64 MHz; timers on the 32 MHz crystal (HFXO)",
    )?;
    text(out, "Flags", "fpu dsp ble 802.15.4 usb nfc")?;
    int(out, "Flash size", ficr(0x110) as i64 * 1024)?;
    int(out, "SRAM size", ficr(0x10C) as i64 * 1024)?;
    int(out, "PSRAM size", 0)?;
    int(out, "Stack size", crate::stack_size() as i64)?;
    for key in ["Python heap size", "Python heap free"] {
        out.str(key)?;
        out.none()?;
    }
    text(out, "MAC address", mac.as_str())?;
    text(out, "Board", "nice!nano v2 (SuperMini nRF52840)")?;
    text(out, "SoftDevice", sd.as_str())?;
    text(
        out,
        "NFC pins (D10, D16)",
        if nfc { "NFC antenna" } else { "GPIO" },
    )?;
    text(out, "Firmware", crate::VERSION)?;
    text(out, "Commit", crate::COMMIT)?;
    text(out, "Build", build.as_str())?;
    int(out, "Uptime (ms)", clock::now_ms() as i64)?;
    text(out, "Reset cause", reset)?;
    int(out, "Console bytes lost", crate::usb::dropped() as i64)?;
    out.end()
}

/// A small text buffer on the stack, for `write!`.
struct Text<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> core::fmt::Write for Text<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        self.buf
            .get_mut(self.len..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}
