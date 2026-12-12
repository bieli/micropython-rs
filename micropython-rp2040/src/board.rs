//! The RP2040's functions for scripts (`HardwareBridge`): the same names,
//! arguments and constants as the other boards' (pin_mode, adc_read,
//! i2c_scan, cpu_info, ...), so the frozen `machine` and `time` modules from
//! micropython-esp32/modules run unchanged and scripts move between boards.
//! The peripherals are in `hw` (registers); this file checks the arguments,
//! keeps the timers and events, and the clock.

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module, Returns};
use rp2040_hal::fugit::ExtU32;
use rp2040_hal::Watchdog;

use crate::clock;
use crate::hw::{self, SoftI2c, SoftSpi};
use crate::modbus::Modbus;
use crate::w5500::{self, W5500};

/// The default I2C pins (the Pico's I2C0: GP4 SDA, GP5 SCL).
pub const I2C_SDA: i64 = 4;
pub const I2C_SCL: i64 = 5;
const I2C_DEFAULT_HZ: u32 = 100_000;
/// The ADC's reference (the board's 3.3 V supply), mV.
const ADC_REF_MV: i64 = 3300;
/// The watchdog's longest timeout: its 24-bit counter counts down twice per
/// microsecond (erratum RP2040-E1), as rp2040-hal handles it.
const WDT_MAX_MS: i64 = 8_300;

/// Event number of timer 0 (timer `i` is `TIMER_EVENT + i`); a pin's event
/// is its number.
const TIMER_EVENT: i64 = 100;
const TIMERS: usize = 5;

/// Where the lan_* functions start (they're the table's last).
const fn first_lan() -> usize {
    let mut i = 0;
    while i < FUNCTIONS.len() {
        let n = FUNCTIONS[i].name.as_bytes();
        if n.len() > 4 && n[0] == b'l' && n[1] == b'a' && n[2] == b'n' && n[3] == b'_' {
            return i;
        }
        i += 1;
    }
    FUNCTIONS.len()
}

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
        "mode: OUT, IN, IN_PULLUP, IN_PULLDOWN, OUT_OD, OUT_OD_PULLUP (GP0-15, 20-22, 25-28)",
    ),
    HwFn::new("pin_write", "pin, value", "Set an output pin to 0 or 1"),
    HwFn::new("pin_read", "pin", "Read a pin: 0 or 1"),
    HwFn::new("pin_toggle", "pin", "Invert an output pin"),
    HwFn::new("led_on", "", "The green LED on (GP25)"),
    HwFn::new("led_off", "", "The green LED off"),
    HwFn::new(
        "adc_read",
        "pin",
        "Raw 12-bit ADC value, 0-4095 for 0-3.3 V (GP26-29; 0-4 as ADC(0)-ADC(4), 4: the temperature sensor)",
    ),
    HwFn::with_args(
        "adc_mv",
        1,
        2,
        "pin, [samples]",
        "Millivolts, averaged (default 16 samples)",
    ),
    HwFn::new("adc_vref", "", "The ADC's reference, mV (the 3.3 V supply)"),
    HwFn::new("cpu_temp", "", "The chip's temperature sensor, tenths of a degree C"),
    HwFn::new("pwm", "pin, freq, duty", "PWM output, duty in percent (0-100)"),
    HwFn::new(
        "pwm_u16",
        "pin, freq, duty",
        "PWM output, duty 0-65535 (the two pins of a slice, n and n+1, share the frequency)",
    ),
    HwFn::new("pwm_stop", "pin", "Stop PWM on a pin"),
    HwFn::with_args(
        "i2c_init",
        2,
        3,
        "sda, scl, [freq]",
        "Move the I2C bus (in software, any pins; default GP4 SDA, GP5 SCL at 100 kHz)",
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
        "Pin interrupt events: 1 rising, 2 falling, 3 both, 0 off (use Pin.irq)",
    ),
    HwFn::new("timer_init", "id, period_us, periodic", "Timer events (use machine.Timer)"),
    HwFn::new("timer_deinit", "id", "Stop a timer"),
    HwFn::new("wdt_enable", "timeout_ms", "Reset the board unless fed in time (up to 8.3 s)"),
    HwFn::new("wdt_feed", "", "Feed the watchdog"),
    HwFn::new("wdt_disable", "", "Turn the watchdog off"),
    HwFn::with_args(
        "uart_init",
        2,
        3,
        "tx, rx, [baud]",
        "UART0 (TX GP0, 12 or 28) or UART1 (TX GP4 or 8), RX the next pin or -1 (default 115200 baud)",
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
        "spi_init",
        3,
        5,
        "sck, mosi, miso, [khz], [mode]",
        "SPI main in software on any free pins (machine.SPI(1): GP14 SCK, GP13 MOSI, GP12 MISO; 1000 kHz, mode 0); miso -1: none; CS: any pin_write",
    ),
    HwFn::new("spi_write", "data", "Send bytes"),
    HwFn::new("spi_transfer", "data", "Send bytes, return the bytes received meanwhile").returning_bytes(),
    HwFn::with_args("spi_read", 1, 2, "n, [fill]", "Receive n bytes (sending fill, default 0)").returning_bytes(),
    HwFn::new("reset", "", "Restart the board"),
    HwFn::new(
        "bootloader",
        "",
        "Restart into BOOTSEL (the boot ROM's USB drive and picotool, for make flash)",
    ),
    HwFn::new("reset_cause", "", "PWRON_RESET, HARD_RESET, WDT_RESET, SOFT_RESET"),
    HwFn::new("unique_id", "", "The flash chip's 64-bit unique ID (8 bytes)").returning_bytes(),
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
        "ws2812_write",
        "pin, grb",
        "Send bytes (green, red, blue per LED) to WS2812 LEDs on a pin (PIO0; use neopixel)",
    ),
    HwFn::with_args(
        "cpu_bench",
        1,
        2,
        "name, [pin]",
        "A native speed test: operations, bytes or toggles per second (use machine.bench())",
    ),
    // Ethernet: the W5500 (use network.WIZNET5K, ntptime, urequests)
    HwFn::with_args("lan_active", 0, 1, "[on]", "The W5500 on/off; returns whether it's on"),
    HwFn::new("lan_dhcp", "", "Get an address from a DHCP server (OSError if none answers)"),
    HwFn::new("lan_ifconfig", "", "(IP, netmask, gateway, DNS)").returning_values(),
    HwFn::new("lan_set_ifconfig", "ip, netmask, gateway, dns", "Static addresses"),
    HwFn::new("lan_link", "", "The cable: 0 no link, else 10 or 100 (Mb/s)"),
    HwFn::new("lan_mac", "", "The W5500's MAC address (6 bytes, from the flash's unique ID)").returning_bytes(),
    HwFn::new("lan_resolve", "host", "A name's IPv4 address, as a str (DNS)").returning_values(),
    HwFn::with_args(
        "lan_ntp",
        1,
        2,
        "host, [timeout_ms]",
        "Time from an NTP server (3 tries): microseconds since 2000-01-01 (use ntptime)",
    ),
    HwFn::with_args(
        "lan_tcp_open",
        2,
        3,
        "host, port, [timeout_ms]",
        "A TCP connection (5 sockets for scripts, TCP and UDP): its number",
    ),
    HwFn::new("lan_tcp_send", "sock, data", "Send bytes or a str; returns how many"),
    HwFn::with_args(
        "lan_tcp_recv",
        1,
        3,
        "sock, [n], [timeout_ms]",
        "Up to n received bytes (default 512); b'' when the peer has closed",
    )
    .returning_bytes(),
    HwFn::new("lan_tcp_close", "sock", "Close a TCP connection"),
    HwFn::new("lan_close", "sock", "Close a socket (TCP or UDP)"),
    HwFn::new(
        "lan_bench_send",
        "sock, nbytes",
        "Throughput test: send nbytes (a pattern) natively; returns the microseconds taken",
    ),
    HwFn::new(
        "lan_bench_recv",
        "sock, nbytes, timeout_ms",
        "Throughput test: receive nbytes natively (discarded); microseconds from the first byte",
    ),
    HwFn::with_args(
        "lan_tls_wrap",
        2,
        3,
        "sock, server_hostname, [timeout_ms]",
        "Start TLS 1.3 on a connected TCP socket (one at a time; the certificate isn't verified)",
    ),
    HwFn::new("lan_tls_send", "sock, data", "Send bytes over TLS; returns how many"),
    HwFn::with_args(
        "lan_tls_recv",
        1,
        3,
        "sock, [n], [timeout_ms]",
        "Up to n decrypted bytes (default 512); b'' when the server has closed",
    )
    .returning_bytes(),
    HwFn::new(
        "lan_sock_state",
        "sock",
        "A socket's W5500 state (Sn_SR: 0x14 listen, 0x17 established, 0x1C close-wait, 0x22 UDP, ...)",
    ),
    HwFn::new(
        "lan_available",
        "sock",
        "Bytes received and not read yet (for select)",
    ),
    HwFn::with_args("lan_udp_open", 0, 1, "[port]", "A UDP socket on port (0: any): its number"),
    HwFn::new("lan_udp_sendto", "sock, data, host, port", "Send a datagram (up to 1472 bytes)"),
    HwFn::with_args(
        "lan_udp_recvfrom",
        1,
        3,
        "sock, [n], [timeout_ms]",
        "The next datagram: (data, ip, port); timeout -1 waits forever",
    )
    .returning_values(),
    HwFn::new("lan_tcp_listen", "port", "A TCP server socket on port: its number"),
    HwFn::with_args(
        "lan_tcp_accept",
        3,
        3,
        "sock, timeout_ms, port",
        "Wait for a connection: (conn, ip, port, the socket listening now); timeout -1 waits forever",
    )
    .returning_values(),
    // A Modbus TCP server (scripts/modbus_device.py). Its tables by the
    // function that reads them: 1 coils, 2 discrete inputs (2000 each), 3
    // holding registers, 4 input registers (4000 each)
    HwFn::with_args(
        "lan_modbus_start",
        0,
        4,
        "[port], [clients], [read_only], [idle_s]",
        "Start a Modbus TCP server (502, 5, 0, 60): how many clients it takes at once; no HTTPS meanwhile",
    ),
    HwFn::new("lan_modbus_stop", "", "End the Modbus server and its connections"),
    HwFn::new("lan_modbus_allow", "ip", "Let this address in; once one is named, only those named (up to 8)"),
    HwFn::with_args(
        "lan_modbus_poll",
        1,
        2,
        "ms, [delay_ms]",
        "Answer Modbus requests for ms, each delay_ms after it came: how many",
    ),
    HwFn::new("lan_modbus_get", "table, address", "One bit (tables 1, 2) or register (3, 4)"),
    HwFn::new("lan_modbus_set", "table, address, value", "Change one bit or register, the inputs too"),
    HwFn::new(
        "lan_modbus_read",
        "table, address, count",
        "count registers (big-endian) or bits (8 in a byte) as bytes, up to 512",
    )
    .returning_bytes(),
    HwFn::new("lan_modbus_write", "table, address, data", "Change registers or bits from bytes"),
    HwFn::new(
        "lan_modbus_stats",
        "",
        "(clients now, requests, bytes received, bytes sent, exceptions, connections)",
    )
    .returning_values(),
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
    ("OUT", hw::OUT),
    ("IN", hw::IN),
    ("IN_PULLUP", hw::IN_PULLUP),
    ("IN_PULLDOWN", hw::IN_PULLDOWN),
    ("OUT_OD", hw::OUT_OD),
    ("OUT_OD_PULLUP", hw::OUT_OD_PULLUP),
    ("HIGH", 1),
    ("LOW", 0),
    ("PWRON_RESET", hw::PWRON_RESET),
    ("HARD_RESET", hw::HARD_RESET),
    ("WDT_RESET", hw::WDT_RESET),
    ("DEEPSLEEP_RESET", 4),
    ("SOFT_RESET", hw::SOFT_RESET),
    #[cfg(not(feature = "board-zero"))]
    ("LED", hw::LED as i64),
    // The RP2040-Zero's RGB LED (a WS2812 on GP16: neopixel, led_on/led_off)
    #[cfg(feature = "board-zero")]
    ("LED", hw::RGB_LED as i64),
    #[cfg(feature = "board-zero")]
    ("RGB", hw::RGB_LED as i64),
    ("I2C_SDA", I2C_SDA),
    ("I2C_SCL", I2C_SCL),
    // The W5500's pins: SPI0 and its chip select (scripts can't take them),
    // its reset and interrupt (they may)
    ("W5500_MISO", 16),
    ("W5500_CS", 17),
    ("W5500_SCK", 18),
    ("W5500_MOSI", 19),
    ("W5500_RST", 20),
    ("W5500_INT", 21),
];

/// Python modules built into the firmware: micropython-esp32's `machine`
/// and `time`, on the same functions.
/// The RP2040-Zero's: no Ethernet, so no network, ntptime, socket, ssl,
/// urequests.
#[cfg(feature = "board-zero")]
pub static FROZEN_MODULES: &[(&str, &str)] = &[
    (
        "machine",
        include_str!("../../micropython-esp32/modules/machine.py"),
    ),
    (
        "time",
        include_str!("../../micropython-esp32/modules/time.py"),
    ),
    ("json", include_str!("../modules/json.py")),
    ("ujson", include_str!("../modules/json.py")),
    ("neopixel", include_str!("../modules/neopixel.py")),
    (
        "ssd1306",
        include_str!("../../micropython-esp32/modules/ssd1306.py"),
    ),
    (
        "select",
        include_str!("../../micropython-esp32/modules/select.py"),
    ),
    (
        "uselect",
        include_str!("../../micropython-esp32/modules/select.py"),
    ),
];

#[cfg(not(feature = "board-zero"))]
pub static FROZEN_MODULES: &[(&str, &str)] = &[
    (
        "machine",
        include_str!("../../micropython-esp32/modules/machine.py"),
    ),
    (
        "time",
        include_str!("../../micropython-esp32/modules/time.py"),
    ),
    // Ethernet (this board's): network.WIZNET5K, ntptime, urequests
    ("network", include_str!("../modules/network.py")),
    ("ntptime", include_str!("../modules/ntptime.py")),
    ("socket", include_str!("../modules/socket.py")),
    ("usocket", include_str!("../modules/socket.py")),
    ("json", include_str!("../modules/json.py")),
    ("ujson", include_str!("../modules/json.py")),
    ("neopixel", include_str!("../modules/neopixel.py")),
    (
        "ssd1306",
        include_str!("../../micropython-esp32/modules/ssd1306.py"),
    ),
    (
        "select",
        include_str!("../../micropython-esp32/modules/select.py"),
    ),
    (
        "uselect",
        include_str!("../../micropython-esp32/modules/select.py"),
    ),
    ("ssl", include_str!("../modules/ssl.py")),
    ("ussl", include_str!("../modules/ssl.py")),
    ("tls", include_str!("../modules/ssl.py")),
    ("urequests", include_str!("../modules/urequests.py")),
    ("requests", include_str!("../modules/urequests.py")),
];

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
    watchdog: Watchdog,
    reset_cause: i64,
    timers: [Option<SoftTimer>; TIMERS],
    /// The interpreter has a handler and isn't running it (`set_events`).
    events_on: bool,
    /// Pins whose interrupt fired, not handed to the interpreter yet.
    pending_pins: u32,
    /// The wall clock: microseconds since 2000-01-01 at boot (`rtc_set`).
    wall_offset_us: i64,
    /// The end of a sleep an event stopped (`resume_sleep` goes on to it).
    sleep_until: Option<u64>,
    i2c: Option<SoftI2c>,
    spi: Option<SoftSpi>,
    uart: Option<usize>,
    lan: W5500,
    /// The scripts' sockets (3-7, TCP or UDP) in use, a bit each (the Modbus
    /// server's too).
    socks: u8,
    modbus: Option<Modbus>,
}

/// A socket timeout in ms as microseconds: below 0, forever (Ctrl-C still
/// stops it).
fn timeout_us(ms: i64) -> u64 {
    if ms < 0 {
        u64::MAX / 2
    } else {
        ms as u64 * 1000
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

fn hz(v: i64) -> Result<u32, Error> {
    u32::try_from(v)
        .ok()
        .filter(|f| *f > 0)
        .ok_or(Error::ValueError)
}

/// MicroPython's timer ids: 0-3 and -1 (slot 4), as on the other boards.
fn timer_slot(id: i64) -> Result<usize, Error> {
    match id {
        0..=3 => Ok(id as usize),
        -1 => Ok(4),
        _ => Err(Error::ValueError),
    }
}

impl Board {
    pub fn new(watchdog: Watchdog) -> Self {
        Self {
            watchdog,
            reset_cause: hw::reset_cause_at_boot(),
            timers: [None; TIMERS],
            events_on: false,
            pending_pins: 0,
            wall_offset_us: 0,
            sleep_until: None,
            i2c: None,
            spi: None,
            uart: None,
            lan: W5500::new(),
            socks: 0,
            modbus: None,
        }
    }

    fn lan(&mut self) -> Result<&mut W5500, Error> {
        if !self.lan.active {
            return Err(Error::IoError); // nic.active(True) first
        }
        Ok(&mut self.lan)
    }

    /// A free socket for a script (`OSError` when all five are in use).
    fn free_sock(&self) -> Result<u8, Error> {
        (w5500::FIRST_USER..8u8)
            .find(|n| self.socks & 1 << n == 0)
            .ok_or(Error::IoError)
    }

    /// A script's socket number that's open (and not the Modbus server's).
    fn tcp_sock(&self, v: i64) -> Result<u8, Error> {
        let mine = self.socks & !self.modbus.as_ref().map_or(0, |m| m.socks);
        match u8::try_from(v) {
            Ok(n) if (w5500::FIRST_USER..8).contains(&n) && mine & 1 << n != 0 => Ok(n),
            _ => Err(Error::ValueError),
        }
    }

    /// The running Modbus server (`OSError` without one).
    fn modbus(&mut self) -> Result<&mut Modbus, Error> {
        self.modbus.as_mut().ok_or(Error::IoError)
    }

    /// Ends the Modbus server and its connections.
    fn modbus_stop(&mut self) {
        if let Some(m) = self.modbus.take() {
            if self.lan.active {
                for n in w5500::FIRST_USER..8 {
                    if m.socks & 1 << n != 0 {
                        self.lan.sock_close(n);
                    }
                }
            }
            self.socks &= !m.socks;
        }
    }

    fn wall_us(&self) -> i64 {
        self.wall_offset_us + clock::now_us() as i64
    }

    fn event_waiting(&self, now_us: u64) -> bool {
        self.pending_pins != 0
            || hw::irq_waiting()
            || self.timers.iter().flatten().any(|t| now_us >= t.next_us)
    }

    /// Waits until `until` (microseconds since boot): Ctrl-C stops it, an
    /// event that's due stops it with `Error::Pending` (the interpreter runs
    /// the callback, then `resume_sleep` goes on to the same end).
    fn sleep_until_us(&mut self, until: u64) -> Result<(), Error> {
        self.sleep_until = None;
        loop {
            if micropython_port::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            let now = clock::now_us();
            if now >= until {
                return Ok(());
            }
            if self.events_on && self.event_waiting(now) {
                self.sleep_until = Some(until);
                let left_ms = (until - now).div_ceil(1000);
                return Err(Error::Pending(left_ms.min(u32::MAX as u64) as u32));
            }
        }
    }

    fn sleep_ms(&mut self, ms: i64) -> Result<(), Error> {
        self.sleep_until_us(clock::now_us().saturating_add(non_negative(ms)?.saturating_mul(1000)))
    }

    fn i2c(&mut self) -> Result<&SoftI2c, Error> {
        if self.i2c.is_none() {
            let (sda, scl) = (hw::pin(I2C_SDA)?, hw::pin(I2C_SCL)?);
            self.i2c = Some(SoftI2c::new(sda, scl, I2C_DEFAULT_HZ, crate::cpu_hz())?);
        }
        Ok(self.i2c.as_ref().unwrap())
    }

    fn spi(&self) -> Result<&SoftSpi, Error> {
        self.spi.as_ref().ok_or(Error::IoError)
    }

    fn uart(&self) -> Result<usize, Error> {
        self.uart.ok_or(Error::IoError)
    }
}

impl HardwareBridge for Board {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        match name {
            "sleep_ms" | "delay_ms" => self.sleep_ms(int(0)?).map(|()| None),
            "sleep_us" => {
                let us = non_negative(int(0)?)?;
                // Short ones busily, without the event checks of a sleep
                if us < 10_000 {
                    clock::delay_us(us);
                    return Ok(None);
                }
                self.sleep_until_us(clock::now_us() + us).map(|()| None)
            }
            "ticks_ms" => Ok(Some(clock::now_ms() as i64)),
            "ticks_us" => Ok(Some(clock::now_us() as i64)),
            "ticks_diff" => Ok(Some(int(0)?.wrapping_sub(int(1)?))),
            "pin_mode" => hw::pin_mode(hw::pin(int(0)?)?, int(1)?).map(|()| None),
            "pin_write" => {
                hw::pin_write(hw::pin(int(0)?)?, int(1)? != 0);
                Ok(None)
            }
            "pin_read" => Ok(Some(hw::get(hw::pin(int(0)?)?) as i64)),
            "pin_toggle" => {
                hw::pin_toggle(hw::pin(int(0)?)?);
                Ok(None)
            }
            "ws2812_write" => {
                hw::ws2812_write(int(0)?, args[1].bytes()?, crate::cpu_hz()).map(|()| None)
            }
            "led_on" | "led_off" => {
                if cfg!(feature = "board-zero") {
                    // The RP2040-Zero's RGB LED (GP16, a WS2812): white, dim
                    let level = if name == "led_on" { 32 } else { 0 };
                    hw::ws2812_write(hw::RGB_LED as i64, &[level; 3], crate::cpu_hz())?;
                    return Ok(None);
                }
                hw::pin_mode(hw::LED, hw::OUT)?;
                hw::set(hw::LED, name == "led_on");
                Ok(None)
            }
            "adc_read" => Ok(Some(hw::adc_read(hw::adc_channel(int(0)?)?) as i64)),
            "adc_mv" => {
                let channel = hw::adc_channel(int(0)?)?;
                let samples = match args.get(1) {
                    Some(n) => n.int()?,
                    None => 16,
                };
                if !(1..=1024).contains(&samples) {
                    return Err(Error::ValueError);
                }
                let sum: i64 = (0..samples).map(|_| hw::adc_read(channel) as i64).sum();
                Ok(Some(
                    (sum * ADC_REF_MV + samples * 4095 / 2) / (samples * 4095),
                ))
            }
            "adc_vref" => Ok(Some(ADC_REF_MV)),
            "cpu_temp" => Ok(Some(hw::temp_decidegrees())),
            "pwm" | "pwm_u16" => {
                let p = hw::pin(int(0)?)?;
                let duty = int(2)?;
                let duty_u16 = if name == "pwm" {
                    if !(0..=100).contains(&duty) {
                        return Err(Error::ValueError);
                    }
                    duty * 65535 / 100
                } else {
                    duty
                };
                let duty_u16 = u32::try_from(duty_u16).map_err(|_| Error::ValueError)?;
                hw::pwm(p, hz(int(1)?)?, duty_u16, crate::cpu_hz()).map(|()| None)
            }
            "pwm_stop" => {
                hw::pwm_stop(hw::pin(int(0)?)?);
                Ok(None)
            }
            "i2c_init" => {
                let (sda, scl) = (hw::pin(int(0)?)?, hw::pin(int(1)?)?);
                let freq = match args.get(2) {
                    Some(f) => hz(f.int()?)?,
                    None => I2C_DEFAULT_HZ,
                };
                if let Some(old) = self.i2c.take() {
                    old.release();
                }
                self.i2c = Some(SoftI2c::new(sda, scl, freq, crate::cpu_hz())?);
                Ok(None)
            }
            "i2c_probe" => {
                let addr = i2c_addr(int(0)?)?;
                Ok(Some(self.i2c()?.xfer(addr, &[], &mut []).is_ok() as i64))
            }
            "i2c_write" => {
                let (addr, data) = (i2c_addr(int(0)?)?, args[1].bytes()?);
                self.i2c()?.xfer(addr, data, &mut [])?;
                Ok(Some(data.len() as i64))
            }
            "i2c_read_reg" => {
                let (addr, reg) = (i2c_addr(int(0)?)?, byte(int(1)?)?);
                let mut b = [0u8];
                self.i2c()?.xfer(addr, &[reg], &mut b)?;
                Ok(Some(b[0] as i64))
            }
            "i2c_read_reg16" => {
                let (addr, reg) = (i2c_addr(int(0)?)?, byte(int(1)?)?);
                let mut b = [0u8; 2];
                self.i2c()?.xfer(addr, &[reg], &mut b)?;
                Ok(Some(u16::from_be_bytes(b) as i64))
            }
            "i2c_write_reg" => {
                let (addr, reg, value) = (i2c_addr(int(0)?)?, byte(int(1)?)?, byte(int(2)?)?);
                self.i2c()?.xfer(addr, &[reg, value], &mut [])?;
                Ok(None)
            }
            "pin_irq" => {
                let p = hw::pin(int(0)?)?;
                hw::pin_irq(p, int(1)?)?;
                self.pending_pins &= !(1 << p);
                Ok(None)
            }
            "timer_init" => {
                let slot = timer_slot(int(0)?)?;
                let period_us = non_negative(int(1)?)?.max(1);
                self.timers[slot] = Some(SoftTimer {
                    next_us: clock::now_us() + period_us,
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
                let ms = int(0)?;
                if !(1..=WDT_MAX_MS).contains(&ms) {
                    return Err(Error::ValueError);
                }
                hw::wdt_armed();
                self.watchdog.start((ms as u32 * 1000).micros());
                Ok(None)
            }
            "wdt_feed" => {
                self.watchdog.feed();
                Ok(None)
            }
            "wdt_disable" => {
                self.watchdog.disable();
                Ok(None)
            }
            "uart_init" => {
                let (id, tx, rx) = hw::uart_for(int(0)?, int(1)?)?;
                let baud = match args.get(2) {
                    Some(b) => hz(b.int()?)?,
                    None => 115_200,
                };
                if let Some(old) = self.uart.take() {
                    hw::uart_off(old);
                }
                hw::uart_init(id, tx, rx, baud, crate::cpu_hz())?;
                self.uart = Some(id);
                Ok(None)
            }
            "uart_write" => {
                let data = args[0].bytes()?;
                hw::uart_write(self.uart()?, data);
                Ok(Some(data.len() as i64))
            }
            "uart_any" => Ok(Some(hw::uart_any(self.uart()?) as i64)),
            "spi_init" => {
                let (sck, mosi) = (hw::pin(int(0)?)?, hw::pin(int(1)?)?);
                let miso = match int(2)? {
                    -1 => None,
                    m => Some(hw::pin(m)?),
                };
                let khz = match args.get(3) {
                    Some(k) => hz(k.int()?)?,
                    None => 1000,
                };
                let mode = match args.get(4) {
                    Some(m) => u32::try_from(m.int()?).map_err(|_| Error::ValueError)?,
                    None => 0,
                };
                if let Some(old) = self.spi.take() {
                    old.release();
                }
                self.spi = Some(SoftSpi::new(
                    sck,
                    mosi,
                    miso,
                    khz.saturating_mul(1000),
                    mode,
                    crate::cpu_hz(),
                )?);
                Ok(None)
            }
            "spi_write" => {
                let data = args[0].bytes()?;
                self.spi()?.transfer(Some(data), None, data.len(), 0);
                Ok(None)
            }
            "reset" => {
                crate::usb::flush(50);
                hw::soft_reset()
            }
            "bootloader" => {
                crate::usb::flush(50);
                crate::usb::enter_bootloader()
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
                self.wall_offset_us = wall - clock::now_us() as i64;
                Ok(None)
            }
            "lan_active" => {
                if let Some(on) = args.first() {
                    if on.int()? != 0 {
                        if !self.lan.active {
                            self.lan.start()?;
                        }
                    } else {
                        self.modbus_stop();
                        self.lan.stop();
                        self.socks = 0;
                    }
                }
                Ok(Some(self.lan.active as i64))
            }
            "lan_dhcp" => self.lan()?.dhcp().map(|()| None),
            "lan_set_ifconfig" => {
                let mut addr = [[0u8; 4]; 4];
                for (i, a) in addr.iter_mut().enumerate() {
                    *a = w5500::parse_ip(args[i].str()?).ok_or(Error::ValueError)?;
                }
                let lan = self.lan()?;
                lan.addr = addr;
                lan.apply_addresses();
                Ok(None)
            }
            "lan_link" => {
                if !self.lan.active {
                    return Ok(Some(0));
                }
                let (up, speed, _) = self.lan.link();
                Ok(Some(if up { speed as i64 } else { 0 }))
            }
            "lan_ntp" => {
                let host = args[0].str()?;
                let timeout = match args.get(1) {
                    Some(t) => u32::try_from(t.int()?)
                        .map_err(|_| Error::ValueError)?
                        .clamp(1, 60_000),
                    None => 1000,
                };
                self.lan()?.ntp(host, timeout).map(Some)
            }
            "lan_tcp_open" => {
                let (host, port) = (
                    args[0].str()?,
                    u16::try_from(int(1)?).map_err(|_| Error::ValueError)?,
                );
                let timeout = match args.get(2) {
                    Some(t) => u32::try_from(t.int()?).map_err(|_| Error::ValueError)?,
                    None => 5000,
                };
                let n = (w5500::FIRST_USER..8u8)
                    .find(|n| self.socks & 1 << n == 0)
                    .ok_or(Error::IoError)?;
                let lan = self.lan()?;
                let ip = lan.resolve(host)?;
                lan.tcp_connect(n, ip, port, timeout)?;
                self.socks |= 1 << n;
                Ok(Some(n as i64))
            }
            "lan_tcp_send" => {
                let n = self.tcp_sock(int(0)?)?;
                let data = args[1].bytes()?;
                self.lan()?.tcp_send(n, data)?;
                Ok(Some(data.len() as i64))
            }
            "lan_bench_send" => {
                // The W5500 path without the interpreter: 2 KB chunks (the
                // socket's TX buffer) of one pattern
                let n = self.tcp_sock(int(0)?)?;
                let mut left = non_negative(int(1)?)? as usize;
                let lan = self.lan()?;
                let mut chunk = [0u8; 2048];
                for (i, b) in chunk.iter_mut().enumerate() {
                    *b = b'0' + (i % 64) as u8;
                }
                let t0 = clock::now_us();
                while left > 0 {
                    let k = left.min(chunk.len());
                    lan.tcp_send(n, &chunk[..k])?;
                    left -= k;
                    if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                        return Err(Error::Interrupted);
                    }
                }
                Ok(Some((clock::now_us() - t0) as i64))
            }
            "lan_bench_recv" => {
                // From the first byte to the last of nbytes (a server that
                // closes before all of them is an OSError)
                let n = self.tcp_sock(int(0)?)?;
                let want = non_negative(int(1)?)? as usize;
                let timeout = timeout_us(int(2)?);
                let lan = self.lan()?;
                let mut buf = [0u8; 2048];
                let (mut got, mut t0) = (0usize, None);
                while got < want {
                    let k = lan.tcp_recv(n, &mut buf, timeout)?;
                    if k == 0 {
                        return Err(Error::IoError);
                    }
                    t0.get_or_insert_with(clock::now_us);
                    got += k;
                }
                Ok(Some(t0.map_or(0, |t| clock::now_us() - t) as i64))
            }
            "lan_tcp_close" | "lan_close" => {
                let n = self.tcp_sock(int(0)?)?;
                crate::tls::close(n);
                self.lan()?.sock_close(n);
                self.socks &= !(1 << n);
                Ok(None)
            }
            "lan_sock_state" | "lan_available" => {
                let n = u8::try_from(int(0)?)
                    .ok()
                    .filter(|n| *n < 8)
                    .ok_or(Error::ValueError)?;
                let lan = self.lan()?;
                Ok(Some(if name == "lan_available" {
                    lan.available(n) as i64
                } else {
                    lan.state(n) as i64
                }))
            }
            "lan_tls_wrap" => {
                let n = self.tcp_sock(int(0)?)?;
                let name = args[1].str()?;
                let timeout = match args.get(2) {
                    Some(t) => u32::try_from(t.int()?).map_err(|_| Error::ValueError)?,
                    None => 10_000,
                };
                self.lan()?;
                crate::tls::wrap(n, name, timeout).map(|()| None)
            }
            "lan_tls_send" => {
                let n = self.tcp_sock(int(0)?)?;
                Ok(Some(crate::tls::send(n, args[1].bytes()?)? as i64))
            }
            "lan_udp_open" => {
                let port = match args.first() {
                    Some(p) => u16::try_from(p.int()?).map_err(|_| Error::ValueError)?,
                    None => 0,
                };
                let n = self.free_sock()?;
                self.lan()?.udp_bind(n, port)?;
                self.socks |= 1 << n;
                Ok(Some(n as i64))
            }
            "lan_udp_sendto" => {
                let n = self.tcp_sock(int(0)?)?;
                let (data, host) = (args[1].bytes()?, args[2].str()?);
                let port = u16::try_from(int(3)?).map_err(|_| Error::ValueError)?;
                let lan = self.lan()?;
                let ip = lan.resolve(host)?;
                lan.udp_sendto(n, ip, port, data)?;
                Ok(Some(data.len() as i64))
            }
            "lan_modbus_start" => {
                let arg = |i: usize, default: i64| args.get(i).map_or(Ok(default), |a| a.int());
                let port = u16::try_from(arg(0, 502)?).map_err(|_| Error::ValueError)?;
                let clients = non_negative(arg(1, 5)?)?;
                let idle_s = u32::try_from(arg(3, 60)?).map_err(|_| Error::ValueError)?;
                self.lan()?;
                self.modbus_stop();
                let (mut socks, mut count) = (0, 0);
                for n in w5500::FIRST_USER..8 {
                    if count < clients && self.socks & 1 << n == 0 {
                        socks |= 1 << n;
                        count += 1;
                    }
                }
                if count == 0 {
                    return Err(Error::IoError); // no free socket
                }
                let server = Modbus::start(port, socks, arg(2, 0)? != 0, idle_s)?;
                // Whatever used them before is over
                for n in w5500::FIRST_USER..8 {
                    if socks & 1 << n != 0 {
                        self.lan.close(n);
                    }
                }
                self.socks |= socks;
                self.modbus = Some(server);
                Ok(Some(count as i64))
            }
            "lan_modbus_stop" => {
                self.modbus_stop();
                Ok(None)
            }
            "lan_modbus_allow" => {
                let ip = w5500::parse_ip(args[0].str()?).ok_or(Error::ValueError)?;
                self.modbus()?.allow(ip).map(|()| None)
            }
            "lan_modbus_poll" => {
                let ms = u32::try_from(int(0)?).map_err(|_| Error::ValueError)?;
                let delay = match args.get(1) {
                    Some(d) => non_negative(d.int()?)?.min(10_000) as u32,
                    None => 0,
                };
                let server = self.modbus.as_mut().ok_or(Error::IoError)?;
                Ok(Some(server.poll(&mut self.lan, ms, delay)? as i64))
            }
            "lan_modbus_get" => {
                let (table, address) = (byte(int(0)?)?, non_negative(int(1)?)? as usize);
                let v = self.modbus()?.tables.get_one(table, address);
                Ok(Some(v.ok_or(Error::ValueError)? as i64))
            }
            "lan_modbus_set" => {
                let (table, address) = (byte(int(0)?)?, non_negative(int(1)?)? as usize);
                // -32768..65535: a negative one as its two's complement
                let v = int(2)?;
                if !(-32_768..=65_535).contains(&v) {
                    return Err(Error::ValueError);
                }
                let done = self.modbus()?.tables.set_one(table, address, v as u16);
                done.map(|()| None).ok_or(Error::ValueError)
            }
            "lan_modbus_write" => {
                let (table, address) = (byte(int(0)?)?, non_negative(int(1)?)? as usize);
                let data = args[2].bytes()?;
                let done = self.modbus()?.tables.set(table, address, data);
                done.map(|()| None).ok_or(Error::ValueError)
            }
            "lan_tcp_listen" => {
                let port = u16::try_from(int(0)?).map_err(|_| Error::ValueError)?;
                let n = self.free_sock()?;
                self.lan()?.tcp_listen(n, port)?;
                self.socks |= 1 << n;
                Ok(Some(n as i64))
            }
            "cpu_bench" => {
                let test = args[0].str()?;
                if test.starts_with("gpio") {
                    let n = args.get(1).ok_or(Error::TypeError)?.int()?;
                    let p = hw::pin(n)?;
                    hw::pin_mode(p, hw::OUT)?;
                    let r = crate::bench::gpio(p, test).ok_or(Error::ValueError);
                    hw::set(p, false); // it ends low
                    return r.map(Some);
                }
                crate::bench::run(test).map(Some).ok_or(Error::ValueError)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_bytes(&mut self, name: &str, args: &[Arg<'_>], out: &mut [u8]) -> Result<usize, Error> {
        let int = |i: usize| args[i].int();
        match name {
            "unique_id" => {
                out[..8].copy_from_slice(&hw::flash_unique_id());
                Ok(8)
            }
            "lan_mac" => {
                // Before active(True) too: the same as the chip will get
                let id = hw::flash_unique_id();
                out[..6].copy_from_slice(&[0x02, id[3], id[4], id[5], id[6], id[7]]);
                Ok(6)
            }
            "lan_tls_recv" => {
                let n = self.tcp_sock(int(0)?)?;
                let want = match args.get(1) {
                    Some(k) => (non_negative(k.int()?)? as usize).min(out.len()),
                    None => out.len(),
                };
                let timeout = match args.get(2) {
                    Some(t) => t.int()?,
                    None => 10_000,
                };
                crate::tls::recv(n, &mut out[..want], timeout_us(timeout))
            }
            "lan_modbus_read" => {
                let (table, address) = (byte(int(0)?)?, non_negative(int(1)?)? as usize);
                let count = non_negative(int(2)?)? as usize;
                let size = if table < 3 {
                    count.div_ceil(8)
                } else {
                    count.saturating_mul(2)
                };
                let out = out.get_mut(..size).ok_or(Error::ValueError)?;
                let done = self.modbus()?.tables.get(table, address, out);
                done.map(|()| size).ok_or(Error::ValueError)
            }
            "lan_tcp_recv" => {
                let n = self.tcp_sock(int(0)?)?;
                let want = match args.get(1) {
                    Some(k) => (non_negative(k.int()?)? as usize).min(out.len()),
                    None => out.len(),
                };
                let timeout = match args.get(2) {
                    Some(t) => t.int()?,
                    None => 5000,
                };
                self.lan()?
                    .tcp_recv(n, &mut out[..want], timeout_us(timeout))
            }
            "uart_read" => {
                let id = self.uart()?;
                let n = match args.first() {
                    Some(n) => (non_negative(n.int()?)? as usize).min(out.len()),
                    None => 64.min(out.len()),
                };
                let timeout = match args.get(1) {
                    Some(t) => non_negative(t.int()?)?,
                    None => 0,
                };
                let until = clock::now_us() + timeout * 1000;
                let mut got = 0;
                loop {
                    while got < n {
                        match hw::uart_read(id) {
                            Some(b) => {
                                out[got] = b;
                                got += 1;
                            }
                            None => break,
                        }
                    }
                    if got == n || clock::now_us() >= until {
                        return Ok(got);
                    }
                    if micropython_port::ABORT.load(Ordering::Relaxed) {
                        return Err(Error::Interrupted);
                    }
                }
            }
            "spi_transfer" => {
                let data = args[0].bytes()?;
                let n = data.len().min(out.len());
                self.spi()?
                    .transfer(Some(&data[..n]), Some(&mut out[..n]), n, 0);
                Ok(n)
            }
            "spi_read" => {
                let n = (non_negative(int(0)?)? as usize).min(out.len());
                let fill = match args.get(1) {
                    Some(f) => byte(f.int()?)?,
                    None => 0,
                };
                self.spi()?.transfer(None, Some(&mut out[..n]), n, fill);
                Ok(n)
            }
            "i2c_scan" => {
                let bus = self.i2c()?;
                let mut n = 0;
                for addr in 0x08..0x78u8 {
                    if n < out.len() && bus.xfer(addr, &[], &mut []).is_ok() {
                        out[n] = addr;
                        n += 1;
                    }
                }
                Ok(n)
            }
            "i2c_read" => {
                let addr = i2c_addr(int(0)?)?;
                let n = (non_negative(int(1)?)? as usize).min(out.len());
                self.i2c()?.xfer(addr, &[], &mut out[..n])?;
                Ok(n)
            }
            "i2c_write_read" => {
                let (addr, data) = (i2c_addr(int(0)?)?, args[1].bytes()?);
                let n = (non_negative(int(2)?)? as usize).min(out.len());
                self.i2c()?.xfer(addr, data, &mut out[..n])?;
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
        match (module, name) {
            (None, "cpu_info") => cpu_info(self.reset_cause, out),
            (None, "lan_ifconfig") => {
                let addr = self.lan.addr;
                out.begin_tuple()?;
                for a in addr {
                    let mut t = Text::<16>::new();
                    let _ = core::fmt::Write::write_fmt(
                        &mut t,
                        format_args!("{}.{}.{}.{}", a[0], a[1], a[2], a[3]),
                    );
                    out.str(t.as_str())?;
                }
                out.end()
            }
            (None, "lan_udp_recvfrom") => {
                // (data, ip, port) of the next datagram
                let n = self.tcp_sock(args[0].int()?)?;
                let want = match args.get(1) {
                    Some(k) => (non_negative(k.int()?)? as usize).min(1472),
                    None => 1472,
                };
                let timeout = match args.get(2) {
                    Some(t) => t.int()?,
                    None => 5000,
                };
                let mut buf = [0u8; 1472];
                let (len, ip, port) =
                    self.lan()?
                        .udp_recvfrom(n, &mut buf[..want], timeout_us(timeout))?;
                out.begin_tuple()?;
                out.bytes(&buf[..len])?;
                let mut t = Text::<16>::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut t,
                    format_args!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]),
                );
                out.str(t.as_str())?;
                out.int(port as i64)?;
                out.end()
            }
            (None, "lan_tcp_accept") => {
                // (connection, ip, port, the socket that listens now): the
                // listening socket becomes the connection, another free one
                // listens on the same port for the next (-1: none free)
                let n = self.tcp_sock(args[0].int()?)?;
                let timeout = match args.get(1) {
                    Some(t) => t.int()?,
                    None => -1,
                };
                let port = u16::try_from(args.get(2).ok_or(Error::TypeError)?.int()?)
                    .map_err(|_| Error::ValueError)?;
                let (ip, peer_port) = self.lan()?.tcp_accept(n, timeout_us(timeout))?;
                let next = match self.free_sock() {
                    Ok(m) => {
                        self.socks |= 1 << m;
                        if self.lan()?.tcp_listen(m, port).is_ok() {
                            m as i64
                        } else {
                            self.socks &= !(1 << m);
                            -1
                        }
                    }
                    Err(_) => -1,
                };
                out.begin_tuple()?;
                out.int(n as i64)?;
                let mut t = Text::<16>::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut t,
                    format_args!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]),
                );
                out.str(t.as_str())?;
                out.int(peer_port as i64)?;
                out.int(next)?;
                out.end()
            }
            (None, "lan_modbus_stats") => {
                let m = self.modbus()?;
                let s = m.stats;
                out.begin_tuple()?;
                out.int(m.connected() as i64)?;
                for v in [s.requests, s.received, s.sent, s.exceptions, s.connections] {
                    out.int(v as i64)?;
                }
                out.end()
            }
            (None, "lan_resolve") => {
                let ip = self.lan()?.resolve(args[0].str()?)?;
                let mut t = Text::<16>::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut t,
                    format_args!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]),
                );
                out.str(t.as_str())
            }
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
    /// is set to fire again; one that fell behind skips the missed periods).
    fn poll_event(&mut self) -> Option<i64> {
        self.pending_pins |= hw::irq_take();
        if self.pending_pins != 0 {
            let pin = self.pending_pins.trailing_zeros();
            self.pending_pins &= !(1 << pin);
            return Some(pin as i64);
        }
        let now = clock::now_us();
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

    /// Goes on to the end of the sleep an event stopped.
    fn resume_sleep(&mut self, remaining_ms: u32) -> Result<(), Error> {
        let until = self
            .sleep_until
            .take()
            .unwrap_or_else(|| clock::now_us() + remaining_ms as u64 * 1000);
        self.sleep_until_us(until)
    }

    /// A soft reset: no more pin interrupts, timers, buses and PWM from the
    /// last session (the watchdog keeps running, as in MicroPython).
    fn soft_reset(&mut self) {
        hw::irq_reset();
        hw::pwm_reset();
        if let Some(i2c) = self.i2c.take() {
            i2c.release();
        }
        if let Some(spi) = self.spi.take() {
            spi.release();
        }
        if let Some(id) = self.uart.take() {
            hw::uart_off(id);
        }
        self.timers = [None; TIMERS];
        self.events_on = false;
        self.pending_pins = 0;
        self.sleep_until = None;
        // The connections end; the chip and its address stay (as MicroPython's)
        self.modbus_stop();
        crate::tls::reset();
        if self.lan.active {
            for n in w5500::FIRST_USER..8 {
                if self.socks & 1 << n != 0 {
                    self.lan.sock_close(n);
                }
            }
        }
        self.socks = 0;
    }

    fn functions(&self) -> &[HwFn] {
        // The RP2040-Zero has no W5500: the lan_* functions (the table's last
        // ones) aren't offered
        if cfg!(feature = "board-zero") {
            &FUNCTIONS[..first_lan()]
        } else {
            FUNCTIONS
        }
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
fn cpu_info(reset_cause: i64, out: &mut Returns<'_>) -> Result<(), Error> {
    use core::fmt::Write;
    let mut id = Text::<24>::new();
    for b in hw::flash_unique_id() {
        let _ = write!(id, "{:02x}", b);
    }
    let jedec = hw::flash_jedec_id();
    let mut flash = Text::<64>::new();
    let _ = write!(
        flash,
        "JEDEC {:06x}, QSPI, XIP with a 16 KB cache",
        jedec & 0xFF_FFFF
    );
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
    // SAFETY: written once at boot
    let crashed = unsafe { *core::ptr::addr_of!(hw::CRASHED) };
    let reset = match reset_cause {
        _ if crashed => "crash (lscpu()['Last crash'] says what)",
        hw::PWRON_RESET => "power on",
        hw::WDT_RESET => "watchdog",
        hw::SOFT_RESET => "soft reset",
        _ => "RUN pin, debugger or a reboot from BOOTSEL",
    };
    let mut temp = Text::<16>::new();
    let t = hw::temp_decidegrees();
    let _ = write!(temp, "{}.{} C", t / 10, (t % 10).abs());
    let text = |out: &mut Returns<'_>, key: &str, value: &str| -> Result<(), Error> {
        out.str(key)?;
        out.str(value)
    };
    let int = |out: &mut Returns<'_>, key: &str, value: i64| -> Result<(), Error> {
        out.str(key)?;
        out.int(value)
    };
    out.begin_dict()?;
    text(out, "Architecture", "armv6-m")?;
    text(out, "Byte Order", "Little Endian")?;
    int(out, "CPU(s)", 2)?;
    text(out, "Vendor ID", "Raspberry Pi")?;
    text(out, "Model name", "RP2040")?;
    text(
        out,
        "CPU core",
        "Arm Cortex-M0+ (two; one runs the interpreter)",
    )?;
    int(out, "CPU MHz", (crate::cpu_hz() / 1_000_000) as i64)?;
    int(out, "CPU max MHz", 133)?;
    text(out, "Clock source", "12 MHz crystal, PLL")?;
    text(
        out,
        "Flags",
        if cfg!(feature = "board-zero") {
            "pio usb (no FPU, hardware divider in SIO)"
        } else {
            "pio usb ethernet(w5500) (no FPU, hardware divider in SIO)"
        },
    )?;
    int(out, "Flash size", 2 * 1024 * 1024)?;
    text(out, "Flash", flash.as_str())?;
    int(out, "SRAM size", 264 * 1024)?;
    int(out, "PSRAM size", 0)?;
    int(out, "Stack size", crate::stack_size() as i64)?;
    int(out, "Code in RAM", crate::ram_text_size() as i64)?;
    text(out, "TLS last error", crate::tls::last_error())?;
    for key in ["Python heap size", "Python heap free"] {
        out.str(key)?;
        out.none()?;
    }
    text(out, "Unique ID", id.as_str())?;
    text(
        out,
        "Board",
        if cfg!(feature = "board-zero") {
            "Waveshare RP2040-Zero"
        } else {
            "WIZnet W5500-EVB-Pico"
        },
    )?;
    text(out, "Temperature", temp.as_str())?;
    text(out, "Firmware", crate::VERSION)?;
    text(out, "Commit", crate::COMMIT)?;
    text(out, "Build", build.as_str())?;
    int(out, "Uptime (ms)", clock::now_ms() as i64)?;
    text(out, "Reset cause", reset)?;
    text(
        out,
        "Last crash",
        crate::last_crash_text().unwrap_or("none since power on"),
    )?;
    let mut regs = Text::<120>::new();
    // SAFETY: written once at boot
    let raw = unsafe { *core::ptr::addr_of!(hw::RESET_RAW) };
    for (i, r) in raw.iter().enumerate() {
        let _ = write!(regs, "{}{:x}", if i == 0 { "" } else { " " }, r);
    }
    text(out, "Reset registers", regs.as_str())?;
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
