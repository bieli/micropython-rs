//! The CH585's functions for scripts (`HardwareBridge`): the same names,
//! arguments and constants as the other boards' (pin_mode, sleep_ms,
//! cpu_info, ...), so the frozen `machine` and `time` modules from
//! micropython-esp32/modules run unchanged. EXPERIMENTAL: pins, time,
//! reset and lscpu/bench only (no ADC, PWM, I2C, SPI, files or radio yet).

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Returns};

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
        "mode: OUT, IN, IN_PULLUP, IN_PULLDOWN (PA0-15 = 0-15, PB0-23 = 16-39)",
    ),
    HwFn::new("pin_write", "pin, value", "Set an output pin to 0 or 1"),
    HwFn::new("pin_read", "pin", "Read a pin: 0 or 1"),
    HwFn::new("pin_toggle", "pin", "Invert an output pin"),
    HwFn::new("reset", "", "Restart the chip (a software reset)"),
    HwFn::new(
        "reset_cause",
        "",
        "PWRON_RESET, HARD_RESET, WDT_RESET, SOFT_RESET, ...",
    ),
    HwFn::new(
        "unique_id",
        "",
        "NotImplementedError: the chip's ID (its MAC) is read through WCH's closed ROM library",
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
const CONSTANTS: [(&str, i64); BASE_CONSTANTS.len() + gpio::NAMES.len()] = {
    let mut all = [("", 0); BASE_CONSTANTS.len() + gpio::NAMES.len()];
    let mut i = 0;
    while i < BASE_CONSTANTS.len() {
        all[i] = BASE_CONSTANTS[i];
        i += 1;
    }
    let mut j = 0;
    while j < gpio::NAMES.len() {
        all[i + j] = gpio::NAMES[j];
        j += 1;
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

// ---- reset: R8_RESET_STATUS and a mark kept over the reset ------------------

const R8_RESET_STATUS: *const u8 = 0x4000_1044 as *const u8;
/// R8_GLOB_RESET_KEEP: "value keeper during global reset" (0 after a power
/// on): what started the software reset.
const R8_GLOB_RESET_KEEP: *mut u8 = 0x4000_1047 as *mut u8;
pub const KEEP_SOFT: u8 = 0x50;
pub const KEEP_CRASH: u8 = 0xCD;

/// A software reset (WCH's `SYS_ResetExecute`, without its ROM call
/// `FLASH_ROM_SW_RESET`: this firmware doesn't program the flash), with
/// `mark` in R8_GLOB_RESET_KEEP for the next boot.
pub fn software_reset(mark: u8) -> ! {
    // SAFETY: the safe-access sequence (R8_SAFE_ACCESS_SIG 0x57, 0xA8), then
    // RB_SOFTWARE_RESET in R8_RST_WDOG_CTRL; interrupts off, nothing after
    unsafe {
        core::arch::asm!("csrci mstatus, 8");
        R8_GLOB_RESET_KEEP.write_volatile(mark);
        let sig = 0x4000_1040 as *mut u8;
        core::arch::asm!("fence.i");
        sig.write_volatile(0x57);
        sig.write_volatile(0xA8);
        core::arch::asm!("fence.i");
        let ctrl = 0x4000_1046 as *mut u8;
        ctrl.write_volatile(ctrl.read_volatile() | 0x01);
    }
    loop {
        // The reset takes effect within a few cycles
        // SAFETY: wfi only waits
        unsafe { core::arch::asm!("wfi") };
    }
}

/// Why the chip started, and the raw flags for lscpu.
fn reset_cause() -> (i64, bool, u8) {
    // SAFETY: reads of R8_RESET_STATUS and R8_GLOB_RESET_KEEP, then the
    // mark cleared (a plain RW register)
    let (flag, keep) = unsafe {
        let r = (
            R8_RESET_STATUS.read_volatile() & 0x07,
            R8_GLOB_RESET_KEEP.read_volatile(),
        );
        R8_GLOB_RESET_KEEP.write_volatile(0);
        r
    };
    // RB_RESET_FLAG: 0 software, 1 power on, 2 watchdog, 3 the RST pin,
    // 5 a wake from shutdown, 4/6/7 a power on during sleep
    let cause = match flag {
        0 => match keep {
            KEEP_CRASH => HARD_RESET,
            _ => SOFT_RESET,
        },
        1 | 4 | 6 | 7 => PWRON_RESET,
        2 => WDT_RESET,
        5 => DEEPSLEEP_RESET,
        _ => HARD_RESET,
    };
    (cause, flag == 0 && keep == KEEP_CRASH, flag)
}

pub struct Board {
    reset_cause: i64,
    crashed: bool,
    reset_flag: u8,
}

impl Board {
    pub fn new() -> Self {
        let (reset_cause, crashed, reset_flag) = reset_cause();
        Self {
            reset_cause,
            crashed,
            reset_flag,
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
            "reset" => {
                crate::uart::flush(50);
                software_reset(KEEP_SOFT)
            }
            "reset_cause" => Ok(Some(self.reset_cause)),
            "cpu_freq" => Ok(Some(clock::CPU_HZ as i64)),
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
        _out: &mut [u8],
    ) -> Result<usize, Error> {
        match name {
            // ROM_CFG_MAC_ADDR (0x7F018) is read with FLASH_EEPROM_CMD in
            // WCH's libISP585.a: not linked here
            "unique_id" => Err(Error::NotEnabled),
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
    // R8_CHIP_ID: 0x93 CH585, 0x92 CH584, 0x90 CH585C (CH585SFR.h)
    // SAFETY: a read of R8_CHIP_ID
    let id = unsafe { (0x4000_1041 as *const u8).read_volatile() };
    let mut model = Text::<32>::new();
    let name = match id {
        0x93 => "CH585",
        0x92 => "CH584",
        0x90 => "CH585C",
        _ => "CH58x?",
    };
    let _ = write!(model, "{} (chip ID {:#04x})", name, id);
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
        _ if board.crashed => "crash (software reset after a fault or panic)",
        PWRON_RESET => "power on",
        WDT_RESET => "watchdog",
        DEEPSLEEP_RESET => "wake from shutdown",
        SOFT_RESET => "soft reset",
        _ => "RST pin",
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
    text(out, "Architecture", "riscv32imc (RV32IMBC)")?;
    text(out, "Byte Order", "Little Endian")?;
    int(out, "CPU(s)", 1)?;
    text(out, "Vendor ID", "WCH (Nanjing Qinheng)")?;
    text(out, "Model name", model.as_str())?;
    text(out, "CPU core", "QingKe V3C")?;
    int(out, "CPU MHz", (clock::CPU_HZ / 1_000_000) as i64)?;
    int(out, "CPU max MHz", 78)?;
    text(
        out,
        "Clock source",
        "internal 16 MHz HSI, PLL 624 MHz / 2 / 5",
    )?;
    text(out, "Flags", "ble usb usbhs nfc (none used yet)")?;
    int(out, "Flash size", 448 * 1024)?;
    int(out, "SRAM size", 128 * 1024)?;
    int(out, "PSRAM size", 0)?;
    int(out, "Stack size", crate::stack_size() as i64)?;
    for key in ["Python heap size", "Python heap free"] {
        out.str(key)?;
        out.none()?;
    }
    text(
        out,
        "Board",
        "CH585 (EXPERIMENTAL port, untested on hardware)",
    )?;
    text(out, "Console", "UART1: PA9 TX, PA8 RX, 115200 8N1")?;
    text(out, "Firmware", crate::VERSION)?;
    text(out, "Commit", crate::COMMIT)?;
    text(out, "Build", build.as_str())?;
    int(out, "Uptime (ms)", clock::now_ms() as i64)?;
    text(out, "Reset cause", reset)?;
    int(out, "Reset flag", board.reset_flag as i64)?;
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
