//! The ESP8266's functions for scripts (`HardwareBridge`): the same names,
//! arguments and constants as the other boards' (pin_mode, adc_read,
//! i2c_scan, cpu_info, ...), so the frozen `machine` and `time` modules from
//! micropython-esp32/modules run unchanged and scripts move between boards.
//! The peripherals are the SDK's drivers, through `sys` (sdk/main/hw.c).
//!
//! What's different on this chip: GPIO0-15 have pull-ups and no pull-downs,
//! GPIO16 (D0) the other way round and no interrupt; the ADC is A0 alone
//! (`adc_read(0)`, as MicroPython's `ADC(0)`); PWM pins share one frequency;
//! SPI is in software; UART1 only transmits, on GPIO2 (D4, the LED).

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Returns};

use crate::sys;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

pub const PWRON_RESET: i64 = 1;
pub const HARD_RESET: i64 = 2;
pub const WDT_RESET: i64 = 3;
pub const DEEPSLEEP_RESET: i64 = 4;
pub const SOFT_RESET: i64 = 5;

/// The blue LED on the ESP-12 module: GPIO2 (D4), lit when low.
pub const LED_PIN: i64 = 2;
/// The default I2C bus: D2 (GPIO4) SDA, D1 (GPIO5) SCL, as on most NodeMCU
/// shields.
pub const I2C_SDA: i64 = 4;
pub const I2C_SCL: i64 = 5;
/// UART1's only pin: TX on GPIO2.
const UART1_TX: i64 = 2;
/// The ADC's full scale at the chip's TOUT pin, mV (NodeMCU boards divide
/// A0 by 3.2 before it: 0-3.2 V there).
const ADC_FULL_MV: i64 = 1000;

/// Event number of timer 0 (timer `i` is `TIMER_EVENT + i`); a pin's event
/// is its number.
const TIMER_EVENT: i64 = 100;
const TIMERS: usize = 5;

/// The board's functions, and with the `wifi` feature the wifi_* ones.
#[cfg(not(feature = "wifi"))]
const FUNCTIONS: &[HwFn] = BOARD_FUNCTIONS;
#[cfg(feature = "wifi")]
const FUNCTIONS: &[HwFn] = &concat::<{ BOARD_FUNCTIONS.len() + crate::wifi::FUNCTIONS.len() }>(
    BOARD_FUNCTIONS,
    crate::wifi::FUNCTIONS,
);

/// `a` then `b`, as one array (for a table built from two at compile time).
#[cfg(feature = "wifi")]
const fn concat<const N: usize>(a: &[HwFn], b: &[HwFn]) -> [HwFn; N] {
    let mut out = [a[0]; N];
    let mut i = 0;
    while i < a.len() {
        out[i] = a[i];
        i += 1;
    }
    let mut j = 0;
    while j < b.len() {
        out[a.len() + j] = b[j];
        j += 1;
    }
    out
}

const BOARD_FUNCTIONS: &[HwFn] = &[
    HwFn::new("sleep_ms", "ms", "Wait ms milliseconds"),
    HwFn::new("sleep_us", "us", "Wait us microseconds"),
    HwFn::new("delay_ms", "ms", "Same as sleep_ms"),
    HwFn::new("ticks_ms", "", "Milliseconds since boot"),
    HwFn::new("ticks_us", "", "Microseconds since boot"),
    HwFn::new("ticks_diff", "new, old", "new - old"),
    HwFn::new(
        "pin_mode",
        "pin, mode",
        "mode: OUT, IN, IN_PULLUP (GPIO0-15), IN_PULLDOWN (GPIO16), OUT_OD, OUT_OD_PULLUP",
    ),
    HwFn::new("pin_write", "pin, value", "Set an output pin to 0 or 1"),
    HwFn::new("pin_read", "pin", "Read a pin: 0 or 1"),
    HwFn::new("pin_toggle", "pin", "Invert an output pin"),
    HwFn::new("led_on", "", "The blue LED on (GPIO2, D4)"),
    HwFn::new("led_off", "", "The blue LED off"),
    HwFn::new(
        "adc_read",
        "pin",
        "A0's raw value as 12 bits, 0-4095 for 0-1.0 V at the chip (pin 0: A0, as ADC(0))",
    ),
    HwFn::with_args(
        "adc_mv",
        1,
        2,
        "pin, [samples]",
        "A0 in millivolts at the chip, 0-1000, averaged (default 16 samples; NodeMCU's A0 is 3.2 times that)",
    ),
    HwFn::new("adc_vref", "", "The ADC's full scale at the chip: 1000 mV"),
    HwFn::new("pwm", "pin, freq, duty", "PWM output, duty in percent (0-100)"),
    HwFn::new(
        "pwm_u16",
        "pin, freq, duty",
        "PWM output, duty 0-65535 (up to 8 pins, one frequency for all: 10 Hz-50 kHz)",
    ),
    HwFn::new("pwm_stop", "pin", "Stop PWM on a pin"),
    HwFn::with_args(
        "i2c_init",
        2,
        3,
        "sda, scl, [freq]",
        "Move the I2C bus (default D2 SDA, D1 SCL; about 100 kHz whatever freq says)",
    ),
    HwFn::new("i2c_probe", "addr", "True if a device answers at addr"),
    HwFn::new("i2c_scan", "", "Addresses of the devices on the bus (bytes)").returning_bytes(),
    HwFn::new("i2c_write", "addr, data", "Send bytes; returns how many"),
    HwFn::new("i2c_read", "addr, n", "Receive n bytes").returning_bytes(),
    HwFn::new(
        "i2c_write_read",
        "addr, data, n",
        "Send, then receive n bytes (e.g. a register)",
    )
    .returning_bytes(),
    HwFn::new("i2c_read_reg", "addr, reg", "Read one register byte"),
    HwFn::new("i2c_read_reg16", "addr, reg", "Read a big-endian 16-bit register"),
    HwFn::new("i2c_write_reg", "addr, reg, value", "Write one register byte"),
    HwFn::new(
        "pin_irq",
        "pin, trigger",
        "Pin interrupt events: 1 rising, 2 falling, 3 both, 0 off (use Pin.irq; not GPIO16)",
    ),
    HwFn::new("timer_init", "id, period_us, periodic", "Timer events (use machine.Timer)"),
    HwFn::new("timer_deinit", "id", "Stop a timer"),
    HwFn::new("wdt_enable", "timeout_ms", "Reset the board unless fed in time"),
    HwFn::new("wdt_feed", "", "Feed the watchdog"),
    HwFn::new("wdt_disable", "", "Turn the watchdog off"),
    HwFn::with_args(
        "uart_init",
        2,
        3,
        "tx, rx, [baud]",
        "UART1: transmit only, tx 2 (D4), rx -1 (none; default 115200 baud)",
    ),
    HwFn::new("uart_write", "data", "Send bytes or a str; returns how many"),
    HwFn::with_args(
        "uart_read",
        0,
        2,
        "[n], [timeout_ms]",
        "Nothing: UART1 has no receiver (b'')",
    )
    .returning_bytes(),
    HwFn::new("uart_any", "", "Received bytes waiting: always 0 (UART1 has no receiver)"),
    HwFn::with_args(
        "spi_init",
        3,
        5,
        "sck, mosi, miso, [khz], [mode]",
        "SPI main in software, any pins (default D5 SCK, D7 MOSI, D6 MISO; 1000 kHz, mode 0); CS: any pin_write",
    ),
    HwFn::new("spi_write", "data", "Send bytes"),
    HwFn::new("spi_transfer", "data", "Send bytes, return the bytes received meanwhile").returning_bytes(),
    HwFn::with_args("spi_read", 1, 2, "n, [fill]", "Receive n bytes (sending fill, default 0)").returning_bytes(),
    HwFn::new("reset", "", "Restart the board"),
    HwFn::new("reset_cause", "", "PWRON_RESET, HARD_RESET, WDT_RESET, SOFT_RESET, ..."),
    HwFn::new("unique_id", "", "The chip's station MAC address (6 bytes)").returning_bytes(),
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
    HwFn::new(
        "mem_info",
        "",
        "Free DRAM and the interpreter's lowest free stack, bytes (packed: dram << 32 | stack)",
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
    ("OUT", OUT),
    ("IN", IN),
    ("IN_PULLUP", IN_PULLUP),
    ("IN_PULLDOWN", IN_PULLDOWN),
    ("OUT_OD", OUT_OD),
    ("OUT_OD_PULLUP", OUT_OD_PULLUP),
    ("HIGH", 1),
    ("LOW", 0),
    ("PWRON_RESET", PWRON_RESET),
    ("HARD_RESET", HARD_RESET),
    ("WDT_RESET", WDT_RESET),
    ("DEEPSLEEP_RESET", DEEPSLEEP_RESET),
    ("SOFT_RESET", SOFT_RESET),
    // NodeMCU's labels
    ("D0", 16),
    ("D1", 5),
    ("D2", 4),
    ("D3", 0),
    ("D4", 2),
    ("D5", 14),
    ("D6", 12),
    ("D7", 13),
    ("D8", 15),
    ("A0", 0),
    ("LED", LED_PIN),
    ("I2C_SDA", I2C_SDA),
    ("I2C_SCL", I2C_SCL),
];

/// Python modules built into the firmware: micropython-esp32's `machine`
/// and `time`, on the same functions. The experimental Wi-Fi build has only
/// `time`: importing `machine` (or `network`) needs more stack than it has.
#[cfg(not(feature = "wifi"))]
pub static FROZEN_MODULES: &[(&str, &str)] = &[
    (
        "machine",
        include_str!("../../../micropython-esp32/modules/machine.py"),
    ),
    (
        "time",
        include_str!("../../../micropython-esp32/modules/time.py"),
    ),
];
#[cfg(feature = "wifi")]
pub static FROZEN_MODULES: &[(&str, &str)] = &[(
    "time",
    include_str!("../../../micropython-esp32/modules/time.py"),
)];

/// The longest frozen module's text (in flash): `bench`'s flash read test.
pub fn frozen_text() -> &'static str {
    FROZEN_MODULES
        .iter()
        .map(|&(_, text)| text)
        .max_by_key(|text| text.len())
        .unwrap_or("")
}

/// A software timer: `Timer.init(period=..., mode=...)`.
#[derive(Clone, Copy)]
struct SoftTimer {
    /// Microseconds since boot when it fires next.
    next_us: u64,
    period_us: u64,
    periodic: bool,
}

pub struct Board {
    timers: [Option<SoftTimer>; TIMERS],
    /// The interpreter has a handler and isn't running it (`set_events`).
    events_on: bool,
    /// Pins whose interrupt fired, not handed to the interpreter yet.
    pending_pins: u32,
    /// The wall clock: microseconds since 2000-01-01 at boot (`rtc_set`).
    wall_offset_us: i64,
    uart_on: bool,
    i2c_on: bool,
    /// The end of a sleep an event stopped (`resume_sleep` goes on to it:
    /// the callbacks' time counts, as in MicroPython).
    sleep_until: Option<u64>,
}

impl Board {
    pub const fn new() -> Self {
        Self {
            timers: [None; TIMERS],
            events_on: false,
            pending_pins: 0,
            wall_offset_us: 0,
            uart_on: false,
            i2c_on: false,
            sleep_until: None,
        }
    }

    fn wall_us(&self) -> i64 {
        self.wall_offset_us + sys::ticks_us() as i64
    }

    /// An event is due: a pin interrupt or a timer.
    fn event_waiting(&self, now_us: u64) -> bool {
        self.pending_pins != 0
            || sys::pin_irq_waiting()
            || self.timers.iter().flatten().any(|t| now_us >= t.next_us)
    }

    /// When the next timer fires (microseconds since boot), if any.
    fn next_timer_us(&self) -> Option<u64> {
        self.timers.iter().flatten().map(|t| t.next_us).min()
    }

    /// Waits `us`: Ctrl-C stops it, an event that's due (a pin interrupt, a
    /// timer) stops it with `Error::Pending` (the interpreter runs the
    /// callback and resumes the sleep). It gives the CPU away in whole
    /// ticks (10 ms) while that's not too long, and waits busily for the rest.
    fn sleep_for_us(&mut self, us: u64) -> Result<(), Error> {
        self.sleep_until_us(sys::ticks_us().saturating_add(us))
    }

    /// `sleep_for_us` up to a time (microseconds since boot).
    fn sleep_until_us(&mut self, until: u64) -> Result<(), Error> {
        self.sleep_until = None;
        loop {
            if micropython_port::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            let now = sys::ticks_us();
            if now >= until {
                return Ok(());
            }
            if self.events_on && self.event_waiting(now) {
                self.sleep_until = Some(until);
                let left_ms = (until - now).div_ceil(1000);
                return Err(Error::Pending(left_ms.min(u32::MAX as u64) as u32));
            }
            let mut wake = until;
            if self.events_on {
                if let Some(t) = self.next_timer_us() {
                    wake = wake.min(t);
                }
            }
            if wake.saturating_sub(now) >= 12_000 {
                sys::delay_ms(10);
            }
        }
    }

    fn sleep_ms(&mut self, ms: i64) -> Result<(), Error> {
        self.sleep_for_us(non_negative(ms)?.saturating_mul(1000))
    }

    fn i2c(&mut self) -> Result<(), Error> {
        if !self.i2c_on {
            sys::i2c_init(I2C_SDA as i32, I2C_SCL as i32)?;
            self.i2c_on = true;
        }
        Ok(())
    }

    fn adc_pin(v: i64) -> Result<(), Error> {
        if v != 0 {
            return Err(Error::ValueError); // only A0
        }
        Ok(())
    }
}

fn non_negative(v: i64) -> Result<u64, Error> {
    u64::try_from(v).map_err(|_| Error::ValueError)
}

fn i2c_addr(v: i64) -> Result<u8, Error> {
    u8::try_from(v)
        .ok()
        .filter(|a| *a < 0x80)
        .ok_or(Error::ValueError)
}

fn byte(v: i64) -> Result<u8, Error> {
    u8::try_from(v).map_err(|_| Error::ValueError)
}

/// MicroPython's timer ids: 0-3 and -1 (slot 4), as on the ESP32 boards.
fn timer_slot(id: i64) -> Result<usize, Error> {
    match id {
        0..=3 => Ok(id as usize),
        -1 => Ok(4),
        _ => Err(Error::ValueError),
    }
}

impl HardwareBridge for Board {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        #[cfg(feature = "wifi")]
        if let Some(r) = crate::wifi::call_args(name, args) {
            return r;
        }
        let int = |i: usize| args[i].int();
        match name {
            "sleep_ms" | "delay_ms" => self.sleep_ms(int(0)?).map(|()| None),
            "sleep_us" => {
                let us = non_negative(int(0)?)?;
                // Short ones busily, without the event checks of a sleep
                if us < 10_000 {
                    let until = sys::ticks_us() + us;
                    while sys::ticks_us() < until {}
                    return Ok(None);
                }
                self.sleep_for_us(us).map(|()| None)
            }
            "ticks_ms" => Ok(Some((sys::ticks_us() / 1000) as i64)),
            "ticks_us" => Ok(Some(sys::ticks_us() as i64)),
            "ticks_diff" => Ok(Some(int(0)?.wrapping_sub(int(1)?))),
            "pin_mode" => sys::pin_mode(sys::pin(int(0)?)?, int(1)?).map(|()| None),
            "pin_write" => {
                sys::pin_write(sys::pin(int(0)?)?, int(1)? != 0);
                Ok(None)
            }
            "pin_read" => Ok(Some(sys::pin_read(sys::pin(int(0)?)?) as i64)),
            "pin_toggle" => {
                let p = sys::pin(int(0)?)?;
                sys::pin_write(p, !sys::pin_read(p));
                Ok(None)
            }
            "led_on" | "led_off" => {
                sys::pin_mode(LED_PIN as i32, OUT)?;
                sys::led(name == "led_on");
                Ok(None)
            }
            "adc_read" => {
                Self::adc_pin(int(0)?)?;
                let raw = sys::adc_read()? as i64;
                Ok(Some((raw * 4095 + 511) / 1023))
            }
            "adc_mv" => {
                Self::adc_pin(int(0)?)?;
                let samples = match args.get(1) {
                    Some(n) => n.int()?,
                    None => 16,
                };
                if !(1..=1024).contains(&samples) {
                    return Err(Error::ValueError);
                }
                let mut sum = 0i64;
                for _ in 0..samples {
                    sum += sys::adc_read()? as i64;
                }
                Ok(Some(
                    (sum * ADC_FULL_MV + samples * 1023 / 2) / (samples * 1023),
                ))
            }
            "adc_vref" => Ok(Some(ADC_FULL_MV)),
            "pwm" | "pwm_u16" => {
                let p = sys::pin(int(0)?)?;
                let duty = int(2)?;
                let duty_u16 = if name == "pwm" {
                    if !(0..=100).contains(&duty) {
                        return Err(Error::ValueError);
                    }
                    duty * 65535 / 100
                } else {
                    duty
                };
                sys::pwm_set(p, int(1)?, duty_u16).map(|()| None)
            }
            "pwm_stop" => sys::pwm_stop(sys::pin(int(0)?)?).map(|()| None),
            "i2c_init" => {
                // (the SDK's master has one speed: freq is accepted, not used)
                let (sda, scl) = (sys::pin(int(0)?)?, sys::pin(int(1)?)?);
                self.i2c_on = false;
                sys::i2c_init(sda, scl)?;
                self.i2c_on = true;
                Ok(None)
            }
            "i2c_probe" => {
                let addr = i2c_addr(int(0)?)?;
                self.i2c()?;
                Ok(Some(sys::i2c_xfer(addr, &[], &mut []).is_ok() as i64))
            }
            "i2c_write" => {
                let (addr, data) = (i2c_addr(int(0)?)?, args[1].bytes()?);
                self.i2c()?;
                sys::i2c_xfer(addr, data, &mut [])?;
                Ok(Some(data.len() as i64))
            }
            "i2c_read_reg" => {
                let (addr, reg) = (i2c_addr(int(0)?)?, byte(int(1)?)?);
                self.i2c()?;
                let mut b = [0u8];
                sys::i2c_xfer(addr, &[reg], &mut b)?;
                Ok(Some(b[0] as i64))
            }
            "i2c_read_reg16" => {
                let (addr, reg) = (i2c_addr(int(0)?)?, byte(int(1)?)?);
                self.i2c()?;
                let mut b = [0u8; 2];
                sys::i2c_xfer(addr, &[reg], &mut b)?;
                Ok(Some(u16::from_be_bytes(b) as i64))
            }
            "i2c_write_reg" => {
                let (addr, reg, value) = (i2c_addr(int(0)?)?, byte(int(1)?)?, byte(int(2)?)?);
                self.i2c()?;
                sys::i2c_xfer(addr, &[reg, value], &mut [])?;
                Ok(None)
            }
            "pin_irq" => {
                let p = sys::pin(int(0)?)?;
                sys::pin_irq(p, int(1)?)?;
                self.pending_pins &= !(1 << p);
                Ok(None)
            }
            "timer_init" => {
                let slot = timer_slot(int(0)?)?;
                let period_us = non_negative(int(1)?)?.max(1);
                self.timers[slot] = Some(SoftTimer {
                    next_us: sys::ticks_us() + period_us,
                    period_us,
                    periodic: int(2)? != 0,
                });
                Ok(None)
            }
            "timer_deinit" => {
                self.timers[timer_slot(int(0)?)?] = None;
                Ok(None)
            }
            "wdt_enable" => {
                let ms = u32::try_from(int(0)?)
                    .ok()
                    .filter(|ms| *ms >= 1)
                    .ok_or(Error::ValueError)?;
                sys::wdt_enable(ms);
                Ok(None)
            }
            "wdt_feed" => {
                sys::wdt_feed();
                Ok(None)
            }
            "wdt_disable" => {
                sys::wdt_disable();
                Ok(None)
            }
            "uart_init" => {
                let (tx, rx) = (int(0)?, int(1)?);
                if tx != UART1_TX || rx != -1 {
                    return Err(Error::ValueError); // UART1: TX on GPIO2 only, no RX
                }
                let baud = match args.get(2) {
                    Some(b) => b.int()?,
                    None => 115_200,
                };
                sys::uart1_init(baud)?;
                self.uart_on = true;
                Ok(None)
            }
            "uart_write" => {
                if !self.uart_on {
                    return Err(Error::IoError);
                }
                Ok(Some(sys::uart1_write(args[0].bytes()?)? as i64))
            }
            "uart_any" => Ok(Some(0)),
            "spi_init" => {
                let (sck, mosi) = (sys::pin(int(0)?)?, sys::pin(int(1)?)?);
                let miso = match int(2)? {
                    -1 => -1,
                    m => sys::pin(m)?,
                };
                let khz = match args.get(3) {
                    Some(k) => k.int()?,
                    None => 1000,
                };
                let mode = match args.get(4) {
                    Some(m) => m.int()?,
                    None => 0,
                };
                sys::spi_init(sck, mosi, miso, khz, mode).map(|()| None)
            }
            "spi_write" => {
                let data = args[0].bytes()?;
                sys::spi_xfer(Some(data), None, data.len(), 0).map(|()| None)
            }
            // (mp_restart lets the console send its last bytes first)
            "reset" => sys::restart(),
            "reset_cause" => Ok(Some(sys::reset_cause())),
            "cpu_freq" => Ok(Some(sys::cpu_mhz() as i64 * 1_000_000)),
            "rtc_set" => {
                let us = match args.get(1) {
                    Some(us) => us.int()?,
                    None => 0,
                };
                let wall = int(0)?
                    .checked_mul(1_000_000)
                    .and_then(|s| s.checked_add(us))
                    .ok_or(Error::ValueError)?;
                self.wall_offset_us = wall - sys::ticks_us() as i64;
                Ok(None)
            }
            "cpu_bench" => {
                let test = args[0].str()?;
                if test.starts_with("gpio") {
                    let n = args.get(1).ok_or(Error::TypeError)?.int()?;
                    let p = sys::pin(n)?;
                    sys::pin_mode(p, OUT)?;
                    let r = crate::bench::gpio(n, test).ok_or(Error::ValueError);
                    sys::pin_write(p, false); // it ends low
                    return r.map(Some);
                }
                crate::bench::run(test).map(Some).ok_or(Error::ValueError)
            }
            "mem_info" => Ok(Some(
                (sys::free_heap() as i64) << 32 | sys::stack_low_water() as i64,
            )),
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_bytes(&mut self, name: &str, args: &[Arg<'_>], out: &mut [u8]) -> Result<usize, Error> {
        #[cfg(feature = "wifi")]
        if let Some(r) = crate::wifi::call_bytes(name, out) {
            return r;
        }
        let int = |i: usize| args[i].int();
        match name {
            "unique_id" => {
                out[..6].copy_from_slice(&sys::mac());
                Ok(6)
            }
            "uart_read" => {
                if !self.uart_on {
                    return Err(Error::IoError);
                }
                Ok(0)
            }
            "spi_transfer" => {
                let data = args[0].bytes()?;
                let n = data.len().min(out.len());
                sys::spi_xfer(Some(&data[..n]), Some(&mut out[..n]), n, 0)?;
                Ok(n)
            }
            "spi_read" => {
                let n = (non_negative(int(0)?)? as usize).min(out.len());
                let fill = match args.get(1) {
                    Some(f) => byte(f.int()?)?,
                    None => 0,
                };
                sys::spi_xfer(None, Some(&mut out[..n]), n, fill)?;
                Ok(n)
            }
            "i2c_scan" => {
                self.i2c()?;
                let mut n = 0;
                for addr in 0x08..0x78u8 {
                    if n < out.len() && sys::i2c_xfer(addr, &[], &mut []).is_ok() {
                        out[n] = addr;
                        n += 1;
                    }
                }
                Ok(n)
            }
            "i2c_read" => {
                let addr = i2c_addr(int(0)?)?;
                let n = (non_negative(int(1)?)? as usize).min(out.len());
                self.i2c()?;
                sys::i2c_xfer(addr, &[], &mut out[..n])?;
                Ok(n)
            }
            "i2c_write_read" => {
                let (addr, data) = (i2c_addr(int(0)?)?, args[1].bytes()?);
                let n = (non_negative(int(2)?)? as usize).min(out.len());
                self.i2c()?;
                sys::i2c_xfer(addr, data, &mut out[..n])?;
                Ok(n)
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
        #[cfg(feature = "wifi")]
        if module.is_none() {
            if let Some(r) = crate::wifi::call_values(name, out) {
                return r;
            }
        }
        match (module, name) {
            (None, "cpu_info") => cpu_info(out),
            (Some("utime"), "gmtime" | "localtime") => {
                let secs = match args.first() {
                    Some(arg) => arg.int()?,
                    None => self.wall_us().div_euclid(1_000_000),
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
            "time" => Ok(Some(self.wall_us().div_euclid(1_000_000))),
            "time_ns" => Ok(Some(self.wall_us().saturating_mul(1000))),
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

    /// The next event: a pin first, then a timer that's due (a periodic one
    /// is set to fire again; one that fell behind skips the missed periods
    /// instead of firing them all at once).
    fn poll_event(&mut self) -> Option<i64> {
        self.pending_pins |= sys::pin_irq_take();
        if self.pending_pins != 0 {
            let pin = self.pending_pins.trailing_zeros();
            self.pending_pins &= !(1 << pin);
            return Some(pin as i64);
        }
        let now = sys::ticks_us();
        for (i, slot) in self.timers.iter_mut().enumerate() {
            let Some(timer) = slot else { continue };
            if now < timer.next_us {
                continue;
            }
            if timer.periodic {
                timer.next_us += timer.period_us;
                if timer.next_us <= now {
                    timer.next_us = now + timer.period_us;
                }
            } else {
                *slot = None;
            }
            return Some(TIMER_EVENT + i as i64);
        }
        None
    }

    fn set_events(&mut self, on: bool) {
        self.events_on = on;
    }

    /// Goes on to the end of the sleep the event stopped (the interpreter's
    /// `remaining_ms`, counted from before the callbacks, only if that's
    /// unknown): a 10 ms timer then fires 50 times in `sleep_ms(500)`, not 70.
    fn resume_sleep(&mut self, remaining_ms: u32) -> Result<(), Error> {
        match self.sleep_until.take() {
            Some(until) => self.sleep_until_us(until),
            None => self.sleep_for_us(remaining_ms as u64 * 1000),
        }
    }

    /// A soft reset: no more pin interrupts, timers, buses and PWM outputs
    /// from the last session (the watchdog keeps running, as in MicroPython).
    fn soft_reset(&mut self) {
        sys::hw_reset();
        self.timers = [None; TIMERS];
        self.events_on = false;
        self.pending_pins = 0;
        self.uart_on = false;
        self.i2c_on = false;
        self.sleep_until = None;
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

/// `cpu_info()`: what `machine.lscpu()` shows, with the other boards' keys
/// (sizes in bytes); `machine.py` fills in the Python heap.
fn cpu_info(out: &mut Returns<'_>) -> Result<(), Error> {
    use core::fmt::Write;
    let mut mac = Text::<24>::new();
    for (i, b) in sys::mac().iter().enumerate() {
        let _ = write!(mac, "{}{:02x}", if i == 0 { "" } else { ":" }, b);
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
    let text = |out: &mut Returns<'_>, key: &str, value: &str| -> Result<(), Error> {
        out.str(key)?;
        out.str(value)
    };
    let int = |out: &mut Returns<'_>, key: &str, value: i64| -> Result<(), Error> {
        out.str(key)?;
        out.int(value)
    };
    out.begin_dict()?;
    text(out, "Architecture", "xtensa-lx106")?;
    text(out, "Byte Order", "Little Endian")?;
    int(out, "CPU(s)", 1)?;
    text(out, "Vendor ID", "Espressif")?;
    text(out, "Model name", "ESP8266EX")?;
    text(out, "CPU core", "Tensilica Xtensa LX106")?;
    int(out, "CPU MHz", sys::cpu_mhz() as i64)?;
    int(out, "CPU max MHz", 160)?;
    text(out, "Clock source", "26 MHz crystal")?;
    text(out, "Flags", "wifi (no FPU, no divider)")?;
    int(out, "Flash size", sys::flash_size() as i64)?;
    text(out, "Flash mode", "QIO, 80 MHz (16 KB cache)")?;
    // 96 KB DRAM, 64 KB IRAM (of which 32 KB code, 16 KB cache, the rest heap)
    int(out, "SRAM size", 160 * 1024)?;
    int(out, "PSRAM size", 0)?;
    int(out, "Stack size", crate::stack_size() as i64)?;
    int(out, "Free DRAM", sys::free_heap() as i64)?;
    for key in ["Python heap size", "Python heap free"] {
        out.str(key)?;
        out.none()?;
    }
    text(out, "MAC address", mac.as_str())?;
    text(out, "Board", "NodeMCU V3 (ESP-12, CH340)")?;
    text(out, "SDK", "ESP8266_RTOS_SDK v3.4")?;
    text(out, "Firmware", crate::VERSION)?;
    text(out, "Commit", crate::COMMIT)?;
    text(out, "Build", build.as_str())?;
    int(out, "Uptime (ms)", (sys::ticks_us() / 1000) as i64)?;
    text(out, "Reset cause", sys::reset_text())?;
    int(
        out,
        "Console bytes lost",
        crate::console::DROPPED.load(Ordering::Relaxed) as i64,
    )?;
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
