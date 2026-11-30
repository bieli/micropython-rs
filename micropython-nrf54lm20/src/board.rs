//! The XIAO nRF54LM20A's functions for scripts (`HardwareBridge`): the
//! same names, arguments and constants as the other boards' (pin_mode,
//! sleep_ms, cpu_info, ...), so the frozen `machine` and `time` modules
//! from micropython-esp32/modules run unchanged. EXPERIMENTAL: pins, time,
//! reset, the LEDs, unique_id, lscpu/bench (no ADC, PWM, I2C, SPI, files,
//! radio or USB HS yet).

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Returns};
use nrf_pac as pac;

use crate::clock;
use crate::gpio::{self, PinId};

pub const PWRON_RESET: i64 = 1;
pub const HARD_RESET: i64 = 2;
pub const WDT_RESET: i64 = 3;
pub const DEEPSLEEP_RESET: i64 = 4;
pub const SOFT_RESET: i64 = 5;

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
        "mode: OUT, IN, IN_PULLUP, IN_PULLDOWN, OUT_OD, OUT_OD_PULLUP (P1.08 = 40, ...)",
    ),
    HwFn::new("pin_write", "pin, value", "Set an output pin to 0 or 1"),
    HwFn::new("pin_read", "pin", "Read a pin: 0 or 1"),
    HwFn::new("pin_toggle", "pin", "Invert an output pin"),
    HwFn::new("led_on", "", "The blue LED on (P1.23, lit when low)"),
    HwFn::new("led_off", "", "The green LED off"),
    HwFn::new("reset", "", "Restart the chip (a software reset)"),
    HwFn::new(
        "reset_cause",
        "",
        "PWRON_RESET, HARD_RESET, WDT_RESET, SOFT_RESET, ...",
    ),
    HwFn::new(
        "unique_id",
        "",
        "The chip's 64-bit device ID (FICR, 8 bytes)",
    )
    .returning_bytes(),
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

const BASE_CONSTANTS: &[(&str, i64)] = &[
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
];

/// The constants: the shared ones, then the pin names (PA0 ... PB23).
const N_CONSTANTS: usize = BASE_CONSTANTS.len() + gpio::LABELS.len();
const CONSTANTS: [(&str, i64); N_CONSTANTS] = {
    let mut all = [("", 0); N_CONSTANTS];
    let mut i = 0;
    while i < BASE_CONSTANTS.len() {
        all[i] = BASE_CONSTANTS[i];
        i += 1;
    }
    let j = 0;
    let mut k = 0;
    while k < gpio::LABELS.len() {
        all[i + j + k] = gpio::LABELS[k];
        k += 1;
    }
    all
};

/// Python modules built into the firmware: micropython-esp32's `machine`
/// and `time`, on the same functions.
pub static FROZEN_MODULES: &[(&str, &str)] = &[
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

// ---- reset: RESET.RESETREAS ------------------------------------------------------

/// Why the chip started, and RESETREAS as it was (lscpu).
fn reset_cause() -> (i64, u32) {
    let r = pac::RESET_S.resetreas().read();
    // Its bits stay until written back as 1s
    pac::RESET_S.resetreas().write_value(r);
    let cause = if r.dog0() || r.dog1() {
        WDT_RESET
    } else if r.off() {
        DEEPSLEEP_RESET
    } else if r.resetpin() {
        HARD_RESET
    } else if r.sreq() || r.lockup() {
        SOFT_RESET
    } else {
        PWRON_RESET
    };
    (cause, r.0)
}

/// The blue LED: P1.23, lit when low (red and green: Pin(RED), Pin(GREEN)).
pub fn led(on: bool) {
    let _ = gpio::output(gpio::BLUE, !on);
}

/// FICR.INFO.DEVICEID: 64 bits.
fn device_id() -> [u8; 8] {
    let mut id = [0u8; 8];
    id[..4].copy_from_slice(&pac::FICR_NS.info().deviceid(0).read().to_le_bytes());
    id[4..].copy_from_slice(&pac::FICR_NS.info().deviceid(1).read().to_le_bytes());
    id
}

pub struct Board {
    reset_cause: i64,
    resetreas: u32,
    crashed: bool,
}

impl Board {
    pub fn new(crashed: bool) -> Self {
        let (reset_cause, resetreas) = reset_cause();
        Self {
            reset_cause: if crashed { HARD_RESET } else { reset_cause },
            resetreas,
            crashed,
        }
    }

    fn sleep_ms(&mut self, ms: i64) -> Result<(), Error> {
        self.sleep_for_us(non_negative(ms)?.saturating_mul(1000) as u64)
    }

    /// Waits `us`, polling the time: Ctrl-C on the console stops it.
    fn sleep_for_us(&mut self, us: u64) -> Result<(), Error> {
        let until = clock::now_us().saturating_add(us);
        loop {
            if micropython_port::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            if clock::now_us() >= until {
                return Ok(());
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
                led(name == "led_on");
                Ok(None)
            }
            "reset" => {
                crate::uart::flush(50);
                cortex_m::peripheral::SCB::sys_reset()
            }
            "reset_cause" => Ok(Some(self.reset_cause)),
            "cpu_freq" => Ok(Some(crate::cpu_hz() as i64)),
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

    fn call_bytes(
        &mut self,
        name: &str,
        _args: &[Arg<'_>],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        match name {
            "unique_id" => {
                out[..8].copy_from_slice(&device_id());
                Ok(8)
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
            (None, "cpu_info") => cpu_info(self, out),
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

    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }

    fn modules(&self) -> &[Module] {
        &[TIME_MODULE]
    }

    fn constants(&self) -> &[(&'static str, i64)] {
        &CONSTANTS
    }
}

/// `cpu_info()`: what `machine.lscpu()` shows, with the other boards' keys
/// (sizes in bytes); `machine.py` fills in the Python heap.
fn cpu_info(board: &Board, out: &mut Returns<'_>) -> Result<(), Error> {
    use core::fmt::Write;
    let mut id = Text::<20>::new();
    for b in device_id().iter().rev() {
        let _ = write!(id, "{:02x}", b);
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
    let reset = match board.reset_cause {
        _ if board.crashed => "crash (lscpu()['Last crash'] says what)",
        PWRON_RESET => "power on",
        WDT_RESET => "watchdog",
        DEEPSLEEP_RESET => "wake from System OFF",
        SOFT_RESET => "soft reset",
        _ => "reset pin",
    };
    let text = |out: &mut Returns<'_>, key: &str, value: &str| -> Result<(), Error> {
        out.str(key)?;
        out.str(value)
    };
    let int = |out: &mut Returns<'_>, key: &str, value: i64| -> Result<(), Error> {
        out.str(key)?;
        out.int(value)
    };
    out.begin_dict()?;
    text(out, "Architecture", "armv8-m.main")?;
    text(out, "Byte Order", "Little Endian")?;
    int(out, "CPU(s)", 1)?;
    text(out, "Vendor ID", "Nordic Semiconductor")?;
    text(out, "Model name", "nRF54LM20A")?;
    text(
        out,
        "CPU core",
        "Arm Cortex-M33 (and a RISC-V coprocessor, FLPR, unused)",
    )?;
    int(out, "CPU MHz", (crate::cpu_hz() / 1_000_000) as i64)?;
    int(out, "CPU max MHz", 128)?;
    text(
        out,
        "Clock source",
        "HFINT, PLL (OSCILLATORS.PLL.CURRENTFREQ)",
    )?;
    text(out, "Flags", "fpu dsp ble 802.15.4 usbhs nfc trustzone")?;
    int(out, "Flash size", 2036 * 1024)?;
    int(out, "SRAM size", 511 * 1024)?;
    int(out, "PSRAM size", 0)?;
    int(out, "Stack size", crate::stack_size() as i64)?;
    for key in ["Python heap size", "Python heap free"] {
        out.str(key)?;
        out.none()?;
    }
    text(out, "Device ID", id.as_str())?;
    text(
        out,
        "Board",
        "Seeed XIAO nRF54LM20A (EXPERIMENTAL port, untested on hardware)",
    )?;
    text(
        out,
        "Console",
        "UARTE20 (P1.11 TX, P1.10 RX) through the SAMD11's USB",
    )?;
    text(out, "Firmware", crate::VERSION)?;
    text(out, "Commit", crate::COMMIT)?;
    text(out, "Build", build.as_str())?;
    int(out, "Uptime (ms)", clock::now_ms() as i64)?;
    text(out, "Reset cause", reset)?;
    int(out, "Reset register (RESETREAS)", board.resetreas as i64)?;
    text(
        out,
        "Last crash",
        crate::last_crash_text().unwrap_or("none"),
    )?;
    int(out, "Console bytes lost", crate::uart::lost() as i64)?;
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
