//! What a PC gives scripts on top of the interpreter: the native `utime`
//! under the boards' frozen `time.py` (the OS clock, the local time zone),
//! `input()`, the output on stdout, the TTGO T-Display's `display` and
//! `buttons` (`ttgo`, in a window), its analog inputs simulated (`analog`),
//! `network`'s Wi-Fi scan (`wifi`), and the PC's own GPIO lines, I2C and SPI
//! devices and serial ports for `machine` (`devices`, the `_hw` module),
//! sockets (`net`, `_net`) and `json`.
//!
//! The clock follows MicroPython's unix port (and CPython) rather than the
//! boards: `time()` is a float counting seconds since 1970-01-01 UTC, and
//! `localtime()`/`mktime()` use the PC's time zone. Ticks count from the
//! start of the program and don't wrap.

use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Local, Offset, TimeZone, Timelike};
use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Output, Returns};

use crate::analog;
use crate::devices::{Devices, HW_MODULE};
use crate::net::{Net, NET_MODULE};
use crate::ttgo::{self, Ttgo, BUTTONS_MODULE, DISPLAY_MODULE};
use crate::wifi::{self, ScanError};

/// Set by Ctrl-C (`ctrlc`'s handler, or the REPL's reader): stops the
/// running script with `KeyboardInterrupt`.
pub static ABORT: AtomicBool = AtomicBool::new(false);

/// Seconds from 1970-01-01 (the PC's epoch) to 2000-01-01 (the boards' and
/// `micropython_rs::calendar`'s).
const EPOCH_2000: i64 = 946_684_800;

/// The output: stdout, flushed as it goes (a prompt shows before `input()`).
/// A closed pipe (`mpy-cli x.py | head`) ends the program quietly, with the
/// status a shell gives a process stopped by SIGPIPE.
pub struct Stdout;

impl Output for Stdout {
    fn write_str(&mut self, s: &str) {
        let mut out = std::io::stdout().lock();
        if out
            .write_all(s.as_bytes())
            .and_then(|()| out.flush())
            .is_err()
        {
            std::process::exit(141);
        }
    }
}

/// Errors and tracebacks: stderr.
pub struct Stderr;

impl Output for Stderr {
    fn write_str(&mut self, s: &str) {
        let _ = std::io::stderr().lock().write_all(s.as_bytes());
    }
}

/// The native module under `time.py` (micropython-esp32/modules), as the
/// boards have it.
const UTIME: Module = Module {
    name: "utime",
    doc: "The PC's clock: sleeps, ticks, time(), gmtime(), localtime()",
    functions: &[
        HwFn::new("sleep", "s", "Wait s seconds (a float too)"),
        HwFn::new("sleep_ms", "ms", "Wait ms milliseconds"),
        HwFn::new("sleep_us", "us", "Wait us microseconds"),
        HwFn::new("ticks_ms", "", "Milliseconds since the program started"),
        HwFn::new("ticks_us", "", "Microseconds since the program started"),
        HwFn::new("ticks_diff", "new, old", "new - old"),
        HwFn::new("ticks_add", "ticks, delta", "ticks + delta"),
        HwFn::new("time", "", "Seconds since 1970-01-01 UTC (a float)").returning_values(),
        HwFn::new("time_ns", "", "Nanoseconds since 1970-01-01 UTC"),
        HwFn::with_args("gmtime", 0, 1, "[secs]", "A UTC time tuple").returning_values(),
        HwFn::with_args("localtime", 0, 1, "[secs]", "A local time tuple").returning_values(),
        HwFn::new(
            "_mktime",
            "year, month, mday, hour, minute, second",
            "Seconds since 1970 of a local time",
        ),
    ],
    constants: &[],
};

const FUNCTIONS: &[HwFn] = &[
    HwFn::with_args(
        "input",
        0,
        1,
        "[prompt]",
        "A line from stdin, without its line ending",
    )
    .returning_values(),
    HwFn::new(
        "adc_read",
        "pin",
        "Raw 12-bit ADC value (pins 34, 36, 39), simulated",
    ),
    HwFn::with_args(
        "adc_mv",
        1,
        2,
        "pin, [samples]",
        "Millivolts, averaged (default 16 samples), simulated",
    ),
    HwFn::new("adc_vref", "", "ADC reference voltage, mV"),
    HwFn::with_args(
        "battery_mv",
        0,
        1,
        "[samples]",
        "Battery voltage in mV (GPIO34 divider), simulated",
    ),
    HwFn::new(
        "wifi_scan",
        "",
        "Access points: [(ssid, bssid, channel, RSSI, security, hidden)]",
    )
    .returning_values(),
];

/// What is typed: stdin's bytes, from a thread reading it, so a waiting
/// `input()` or `sys.stdin.read()` still sees Ctrl-C. One queue for the
/// program: `input()`, `sys.stdin` (`console_read`) and the REPL take from it.
static CONSOLE: Mutex<Option<Receiver<u8>>> = Mutex::new(None);
/// stdin has ended and every byte of it was taken.
static CONSOLE_ENDED: AtomicBool = AtomicBool::new(false);

/// For the REPL, which reads stdin itself (Ctrl-C there is the abort flag):
/// its bytes become the queue.
pub fn share_console(rx: Receiver<u8>) {
    *CONSOLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(rx);
}

/// Waits up to `wait` for the next byte; `None` when none came (or stdin
/// has ended: `CONSOLE_ENDED`). A script's stdin is read (by a thread
/// started then) from the first use.
fn console_byte(wait: Duration) -> Option<u8> {
    let mut console = CONSOLE.lock().unwrap_or_else(|e| e.into_inner());
    let rx = console.get_or_insert_with(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin().lock();
            while let Ok(buf) = stdin.fill_buf() {
                if buf.is_empty() {
                    break;
                }
                let n = buf.len();
                if buf.iter().any(|&b| tx.send(b).is_err()) {
                    break;
                }
                stdin.consume(n);
            }
        });
        rx
    });
    match rx.recv_timeout(wait) {
        Ok(b) => Some(b),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => {
            CONSOLE_ENDED.store(true, Ordering::Relaxed);
            None
        }
    }
}

/// The REPL's next byte, waiting for it; `None` once stdin has ended.
pub fn console_wait() -> Option<u8> {
    loop {
        if let Some(b) = console_byte(Duration::from_secs(1)) {
            return Some(b);
        }
        if CONSOLE_ENDED.load(Ordering::Relaxed) {
            return None;
        }
    }
}

/// For `sys.stdin` (`Interpreter::set_console_input`): the next byte, or
/// `None` after 2 ms (the interpreter asks again while it waits: this keeps
/// that loop from spinning a core).
pub fn console_read() -> Option<u8> {
    console_byte(Duration::from_millis(2))
}

/// For `sys.stdin` (`Interpreter::set_console_end`): stdin has ended (a pipe
/// or a file, all read; Ctrl-D at a terminal's line start).
pub fn console_ended() -> bool {
    CONSOLE_ENDED.load(Ordering::Relaxed)
}

/// Where `input()` reads: the console's queue.
pub struct Input {
    /// The REPL's terminal: echo what's typed, and Enter is `\r`
    echo: bool,
}

impl Input {
    /// For a script.
    pub fn stdin() -> Self {
        Input { echo: false }
    }

    /// For the REPL (`share_console`).
    pub fn shared() -> Self {
        Input { echo: true }
    }

    /// The next line (`EndOfFile` when stdin ended before any of it).
    fn line(&mut self) -> Result<String, Error> {
        let mut line = Vec::new();
        loop {
            if ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            match console_byte(Duration::from_millis(20)) {
                Some(b'\n') => break,
                Some(b'\r') if self.echo => break,
                Some(b'\r') => {}
                Some(byte) => {
                    line.push(byte);
                    if self.echo {
                        Stdout.write_str(&String::from_utf8_lossy(&[byte]));
                    }
                }
                None if !console_ended() => {}
                None if line.is_empty() => return Err(Error::EndOfFile),
                None => break,
            }
        }
        if self.echo {
            Stdout.write_str("\r\n");
        }
        String::from_utf8(line).map_err(|_| Error::ValueError)
    }
}

pub struct PcBridge {
    start: Instant,
    input: Input,
    ttgo: Ttgo,
    devices: Devices,
    net: Net,
    /// Sleeps may stop for events (the script has a handler)
    events: bool,
}

impl PcBridge {
    pub fn new(input: Input) -> Self {
        PcBridge {
            start: Instant::now(),
            input,
            ttgo: Ttgo::default(),
            devices: Devices::default(),
            net: Net::default(),
            events: false,
        }
    }

    /// Waits, in slices, so Ctrl-C stops a long sleep; with `Pin.irq()`
    /// set, an edge stops it (`Error::Pending`: its callback runs, then the
    /// sleep goes on).
    fn sleep(&mut self, total: Duration) -> Result<(), Error> {
        let end = Instant::now() + total;
        loop {
            if ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            let slice = left.min(Duration::from_millis(20));
            if self.events && self.devices.has_edges() {
                if self.devices.wait_edge(slice) {
                    let left = end.saturating_duration_since(Instant::now());
                    return Err(Error::Pending(left.as_millis().min(u32::MAX as u128) as u32));
                }
            } else {
                std::thread::sleep(slice);
            }
        }
    }
}

/// Seconds (and the fraction) since 1970-01-01 UTC.
fn now_since_1970() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
}

/// A time tuple: (year, month, mday, hour, minute, second, weekday, yearday),
/// weekday 0 being Monday.
fn time_tuple(out: &mut Returns<'_>, t: [i64; 8]) -> Result<(), Error> {
    out.begin_tuple()?;
    for v in t {
        out.int(v)?;
    }
    out.end()
}

/// UTC, from the boards' calendar (which counts from 2000).
fn gmtime(secs: i64) -> [i64; 8] {
    let t = micropython_rs::calendar::gmtime(secs - EPOCH_2000);
    [
        t.year, t.month, t.mday, t.hour, t.minute, t.second, t.weekday, t.yearday,
    ]
}

/// The PC's time zone (UTC for a moment chrono can't place).
fn localtime(secs: i64) -> [i64; 8] {
    match Local.timestamp_opt(secs, 0).earliest() {
        Some(t) => [
            t.year() as i64,
            t.month() as i64,
            t.day() as i64,
            t.hour() as i64,
            t.minute() as i64,
            t.second() as i64,
            t.weekday().num_days_from_monday() as i64,
            t.ordinal() as i64,
        ],
        None => gmtime(secs),
    }
}

/// Seconds since 1970 of a local time; fields out of range carry over (a
/// month 13 is January of the next year), as on MicroPython.
fn mktime(f: [i64; 6]) -> i64 {
    let as_utc = micropython_rs::calendar::mktime(f[0], f[1], f[2], f[3], f[4], f[5]) + EPOCH_2000;
    // The zone's offset at that moment (near enough across a DST change)
    let offset = Local
        .timestamp_opt(as_utc, 0)
        .earliest()
        .map_or(0, |t| t.offset().fix().local_minus_utc() as i64);
    as_utc - offset
}

impl HardwareBridge for PcBridge {
    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }

    /// The simulated analog inputs (`analog`); reading one opens the window,
    /// where its signal is set.
    fn call(&mut self, name: &str, args: &[i64]) -> Result<Option<i64>, Error> {
        let value = match name {
            "adc_read" => analog::adc_read(args[0])?,
            "adc_mv" => analog::adc_mv(args[0], args.get(1).copied().unwrap_or(16))?,
            "battery_mv" => analog::battery_mv(args.first().copied().unwrap_or(16))?,
            "adc_vref" => return Ok(Some(analog::adc_vref())),
            _ => return Err(Error::UnknownIdentifier),
        };
        ttgo::show();
        Ok(Some(value))
    }

    fn modules(&self) -> &[Module] {
        &[UTIME, DISPLAY_MODULE, BUTTONS_MODULE, HW_MODULE, NET_MODULE]
    }

    fn call_module(
        &mut self,
        module: &str,
        name: &str,
        args: &[Arg<'_>],
    ) -> Result<Option<i64>, Error> {
        match module {
            "display" => return self.ttgo.display(name, args),
            "buttons" => return self.ttgo.buttons(name, args),
            "_hw" => return self.devices.call(name, args),
            "_net" => return self.net.call(name, args),
            _ => {}
        }
        let int = |i: usize| args[i].int();
        match name {
            "sleep" => {
                let secs = match args[0] {
                    Arg::Float(f) => f,
                    _ => int(0)? as f64,
                };
                // (NaN too)
                if secs.is_nan() || secs < 0.0 {
                    return Err(Error::ValueError);
                }
                self.sleep(Duration::from_secs_f64(secs.min(1e9)))
                    .map(|()| None)
            }
            "sleep_ms" => self
                .sleep(Duration::from_millis(int(0)?.max(0) as u64))
                .map(|()| None),
            "sleep_us" => self
                .sleep(Duration::from_micros(int(0)?.max(0) as u64))
                .map(|()| None),
            "ticks_ms" => Ok(Some(self.start.elapsed().as_millis() as i64)),
            "ticks_us" => Ok(Some(self.start.elapsed().as_micros() as i64)),
            "ticks_diff" => Ok(Some(int(0)?.wrapping_sub(int(1)?))),
            "ticks_add" => Ok(Some(int(0)?.wrapping_add(int(1)?))),
            "time_ns" => Ok(Some(now_since_1970().as_nanos() as i64)),
            "_mktime" => Ok(Some(mktime([
                int(0)?,
                int(1)?,
                int(2)?,
                int(3)?,
                int(4)?,
                int(5)?,
            ]))),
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
        let secs = || match args.first() {
            Some(Arg::Float(f)) => Ok(f.floor() as i64),
            Some(arg) => arg.int(),
            None => Ok(now_since_1970().as_secs() as i64),
        };
        match (module, name) {
            (Some("utime"), "time") => out.float(now_since_1970().as_secs_f64()),
            (Some("utime"), "gmtime") => time_tuple(out, gmtime(secs()?)),
            (Some("utime"), "localtime") => time_tuple(out, localtime(secs()?)),
            (Some("_hw"), _) => self.devices.call_values(name, args, out),
            (Some("_net"), _) => self.net.call_values(name, args, out),
            (None, "input") => {
                match args.first() {
                    Some(Arg::Str(prompt)) => Stdout.write_str(prompt),
                    Some(Arg::Int(n)) => Stdout.write_str(&n.to_string()),
                    Some(Arg::Float(f)) => Stdout.write_str(&f.to_string()),
                    Some(Arg::Bytes(_)) => return Err(Error::TypeError),
                    None => {}
                }
                let line = self.input.line()?;
                out.str(&line)
            }
            (None, "wifi_scan") => {
                let found = wifi::scan().map_err(|err| match err {
                    ScanError::Interrupted => Error::Interrupted,
                    ScanError::Failed(why) => {
                        Stderr.write_str(&format!("wifi scan: {why}\n"));
                        Error::IoError
                    }
                })?;
                out.begin_list()?;
                for ap in found {
                    out.begin_tuple()?;
                    out.bytes(&ap.ssid)?;
                    out.bytes(&ap.bssid)?;
                    out.int(ap.channel)?;
                    out.int(ap.rssi)?;
                    out.int(ap.auth)?;
                    out.bool(ap.ssid.is_empty())?;
                    out.end()?;
                }
                out.end()
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    /// Edges of the lines with `Pin.irq()`.
    fn poll_event(&mut self) -> Option<i64> {
        self.devices.poll_event()
    }

    fn set_events(&mut self, on: bool) {
        self.events = on;
    }

    fn resume_sleep(&mut self, remaining_ms: u32) -> Result<(), Error> {
        self.sleep(Duration::from_millis(remaining_ms.into()))
    }

    /// The last session's devices and sockets go.
    fn soft_reset(&mut self) {
        self.devices.close_all();
        self.net.close_all();
    }
}

/// `sys.platform` as CPython and MicroPython's unix port name it.
pub fn platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// The frozen modules: the boards' `time.py` over the `utime` above,
/// `network` over `wifi_scan`, `machine` over `_hw` (`devices`) and the
/// analog inputs (its `ADC`), `socket` over `_net` (`net`) with `select`, and the
/// RP2040 port's `json` (pure Python). `u`-names as MicroPython has them.
pub const FROZEN: &[(&str, &str)] = &[
    (
        "time",
        include_str!("../../micropython-esp32/modules/time.py"),
    ),
    ("network", include_str!("../modules/network.py")),
    ("machine", include_str!("../modules/machine.py")),
    ("socket", include_str!("../modules/socket.py")),
    ("usocket", include_str!("../modules/socket.py")),
    ("ssl", include_str!("../modules/ssl.py")),
    ("ussl", include_str!("../modules/ssl.py")),
    ("tls", include_str!("../modules/ssl.py")),
    ("urequests", include_str!("../modules/urequests.py")),
    ("requests", include_str!("../modules/urequests.py")),
    // MQTT (the boards' client, micropython-lib's API)
    (
        "umqtt.simple",
        include_str!("../../micropython-esp32/modules/umqtt_simple.py"),
    ),
    (
        "select",
        include_str!("../../micropython-esp32/modules/select.py"),
    ),
    (
        "uselect",
        include_str!("../../micropython-esp32/modules/select.py"),
    ),
    (
        "ssd1306",
        include_str!("../../micropython-esp32/modules/ssd1306.py"),
    ),
    (
        "json",
        include_str!("../../micropython-rp2040/modules/json.py"),
    ),
    (
        "ujson",
        include_str!("../../micropython-rp2040/modules/json.py"),
    ),
];
