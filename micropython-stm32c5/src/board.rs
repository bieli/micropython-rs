//! The XIAO STM32C5's functions for scripts (`HardwareBridge`): the same
//! names, arguments and constants as the other boards' (pin_mode,
//! sleep_ms, cpu_info, ...), so the frozen `machine` and `time` modules
//! from micropython-esp32/modules run unchanged; and CAN (`can_*`, under
//! the frozen `can` module). EXPERIMENTAL: pins, time, reset, the LED,
//! CAN, lscpu/bench (no ADC, PWM, I2C, SPI, files or USB yet).

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Returns};

use crate::can;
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
        "mode: OUT, IN, IN_PULLUP, IN_PULLDOWN, OUT_OD, OUT_OD_PULLUP (PA0 = 0, PB0 = 16, ...)",
    ),
    HwFn::new("pin_write", "pin, value", "Set an output pin to 0 or 1"),
    HwFn::new("pin_read", "pin", "Read a pin: 0 or 1"),
    HwFn::new("pin_toggle", "pin", "Invert an output pin"),
    HwFn::new("led_on", "", "The green LED on (PB12, lit when low)"),
    HwFn::new("led_off", "", "The green LED off"),
    HwFn::new("reset", "", "Restart the chip (a software reset)"),
    HwFn::new(
        "reset_cause",
        "",
        "PWRON_RESET, HARD_RESET, WDT_RESET, SOFT_RESET, ...",
    ),
    HwFn::new("unique_id", "", "The chip's 96-bit unique ID (12 bytes)").returning_bytes(),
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
    HwFn::new(
        "can_init",
        "bus, mode, bitrate, data_bitrate",
        "Start CAN bus 1 (D11/D12) or 2 (the transceiver); data_bitrate 0: classic CAN",
    ),
    HwFn::new(
        "can_deinit",
        "bus",
        "Stop a CAN bus (the transceiver to standby)",
    ),
    HwFn::new(
        "can_send",
        "bus, id, data, flags, timeout_ms",
        "Send a frame (flags: 1 extended id, 2 remote, 4 CAN FD, 8 bit rate switch)",
    ),
    HwFn::new(
        "can_recv",
        "bus, timeout_ms",
        "The next frame: (id, extended, remote, filter, data)",
    )
    .returning_values(),
    HwFn::new("can_any", "bus", "Frames waiting in the receive FIFO"),
    HwFn::new(
        "can_state",
        "bus",
        "(state, TEC, REC, last error code, frames pending to send, frames lost)",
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
const N_CONSTANTS: usize = BASE_CONSTANTS.len() + gpio::NAMES.len() + gpio::LABELS.len();
const CONSTANTS: [(&str, i64); N_CONSTANTS] = {
    let mut all = [("", 0); N_CONSTANTS];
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
    let mut k = 0;
    while k < gpio::LABELS.len() {
        all[i + j + k] = gpio::LABELS[k];
        k += 1;
    }
    all
};

/// Python modules built into the firmware: micropython-esp32's `machine`
/// and `time`, on the same functions, and `can`.
pub static FROZEN_MODULES: &[(&str, &str)] = &[
    ("can", include_str!("../modules/can.py")),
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

// ---- reset: RCC_RSR ------------------------------------------------------------

/// RCC_RSR (RCC 0x44020C00 + 0xF4): the reset flags, kept until RMVF.
const RCC_RSR: *mut u32 = 0x4402_0CF4 as *mut u32;

/// Why the chip started, and RCC_RSR as it was (lscpu).
fn reset_cause() -> (i64, u32) {
    // SAFETY: a read of RCC_RSR, then RMVF (bit 23) to clear its flags
    let rsr = unsafe {
        let v = RCC_RSR.read_volatile();
        RCC_RSR.write_volatile(v | 1 << 23);
        v
    };
    // LPWR 31, WWDG 30, IWDG 29, SFT 28, BOR 27 (a power on sets it, with
    // PIN), PIN 26. (Whether TinyUF2, which runs first, clears them is
    // unknown.)
    let cause = if rsr & (1 << 29 | 1 << 30) != 0 {
        WDT_RESET
    } else if rsr & 1 << 27 != 0 {
        PWRON_RESET
    } else if rsr & 1 << 28 != 0 {
        SOFT_RESET
    } else if rsr & 1 << 31 != 0 {
        DEEPSLEEP_RESET
    } else {
        HARD_RESET
    };
    (cause, rsr)
}

/// The LED: PB12, lit when low.
pub fn led(on: bool) {
    let _ = gpio::output(28, !on);
}

/// UID: 96 bits at 0x08FFF800 (UID_BASE), flash size in KB at 0x08FFF80C.
fn unique_id() -> [u8; 12] {
    let mut id = [0u8; 12];
    for w in 0..3 {
        // SAFETY: reads of the factory UID words (read-only system memory)
        let v = unsafe { ((0x08FF_F800 + 4 * w) as *const u32).read_volatile() };
        id[4 * w..4 * w + 4].copy_from_slice(&v.to_le_bytes());
    }
    id
}

pub struct Board {
    reset_cause: i64,
    rsr: u32,
    crashed: bool,
}

impl Board {
    pub fn new(crashed: bool) -> Self {
        let (reset_cause, rsr) = reset_cause();
        Self {
            reset_cause: if crashed { HARD_RESET } else { reset_cause },
            rsr,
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
            "can_init" => {
                let rate = |i: usize| u32::try_from(int(i)?).map_err(|_| Error::ValueError);
                can::init(int(0)?, int(1)?, rate(2)?, rate(3)?).map(|()| None)
            }
            "can_deinit" => can::deinit(int(0)?).map(|()| None),
            "can_send" => {
                let id = u32::try_from(int(1)?).map_err(|_| Error::ValueError)?;
                let timeout = non_negative(int(4)?)? as u64;
                can::send(int(0)?, id, args[2].bytes()?, int(3)?, timeout).map(|()| None)
            }
            "can_any" => can::any(int(0)?).map(|n| Some(n as i64)),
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
        out: &mut [u8],
    ) -> Result<usize, Error> {
        match name {
            "unique_id" => {
                out[..12].copy_from_slice(&unique_id());
                Ok(12)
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
            (None, "can_recv") => {
                let timeout = non_negative(args[1].int()?)? as u64;
                let mut data = [0u8; 64];
                let f = can::recv(args[0].int()?, &mut data, timeout)?;
                out.begin_tuple()?;
                out.int(f.id as i64)?;
                out.bool(f.flags & can::EXT != 0)?;
                out.bool(f.flags & can::RTR != 0)?;
                out.int(f.filter as i64)?;
                out.bytes(&data[..f.len])?;
                out.end()
            }
            (None, "can_state") => {
                out.begin_tuple()?;
                for v in can::state(args[0].int()?)? {
                    out.int(v)?;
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
    // DBGMCU_IDCODE (0x44024000): DEV_ID (bits 0-11), REV_ID (16-31)
    // SAFETY: reads of DBGMCU_IDCODE and the flash size word (system memory)
    let (idcode, flash_kb) = unsafe {
        (
            (0x4402_4000 as *const u32).read_volatile(),
            (0x08FF_F80C as *const u16).read_volatile(),
        )
    };
    let mut model = Text::<40>::new();
    let _ = write!(
        model,
        "STM32C5A3CG (DEV_ID {:#05x}, rev {:#06x})",
        idcode & 0xFFF,
        idcode >> 16
    );
    let mut uid = Text::<28>::new();
    for b in unique_id().iter().rev() {
        let _ = write!(uid, "{:02x}", b);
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
        DEEPSLEEP_RESET => "low-power reset",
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
    text(out, "Vendor ID", "STMicroelectronics")?;
    text(out, "Model name", model.as_str())?;
    text(out, "CPU core", "Arm Cortex-M33")?;
    int(out, "CPU MHz", (clock::CPU_HZ / 1_000_000) as i64)?;
    int(out, "CPU max MHz", 144)?;
    text(
        out,
        "Clock source",
        "HSIDIV3 (the 144 MHz HSI / 3), the reset clock",
    )?;
    text(out, "Flags", "fpu dsp fdcan(2) usb (fdcan used)")?;
    int(out, "Flash size", flash_kb as i64 * 1024)?;
    int(out, "SRAM size", 256 * 1024)?;
    int(out, "PSRAM size", 0)?;
    int(out, "Stack size", crate::stack_size() as i64)?;
    for key in ["Python heap size", "Python heap free"] {
        out.str(key)?;
        out.none()?;
    }
    text(out, "Unique ID", uid.as_str())?;
    text(
        out,
        "Board",
        "Seeed XIAO STM32C5 (EXPERIMENTAL port, untested on hardware)",
    )?;
    text(
        out,
        "Console",
        "USART1: D6 (PA9) TX, D7 (PA10) RX, 115200 8N1",
    )?;
    text(out, "Firmware", crate::VERSION)?;
    text(out, "Commit", crate::COMMIT)?;
    text(out, "Build", build.as_str())?;
    int(out, "Uptime (ms)", clock::now_ms() as i64)?;
    text(out, "Reset cause", reset)?;
    int(out, "Reset flags (RCC_RSR)", board.rsr as i64)?;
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
