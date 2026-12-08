//! The PC's own hardware under `machine` (`modules/machine.py`): GPIO lines,
//! I2C buses and SPI devices through Linux's device files (`gpio`, `i2c`,
//! `spi`), serial ports on Linux and macOS (`serial`), as the native module
//! `_hw`. A Raspberry Pi runs the boards' scripts with its header's pins.
//!
//! Each device a script opens gets a handle (a small number); opening the
//! same line, bus or port again gives the same one, set up anew, as a board's
//! `Pin(2)` twice is one pin. Errors come back as a negative errno (the
//! functions returning data: an int instead of the data), with words for
//! `_hw.error(errno)`: `machine.py` raises `OSError(errno, words)`, as
//! MicroPython does (`[Errno 19] ENODEV` for an I2C device that doesn't
//! answer). Edges of the lines with `Pin.irq()` are events
//! (`HardwareBridge::poll_event`), numbered by handle, and wake sleeps.

#[cfg(target_os = "linux")]
mod gpio;
#[cfg(target_os = "linux")]
mod i2c;
#[cfg(unix)]
mod serial;
#[cfg(target_os = "linux")]
mod spi;
#[cfg(unix)]
mod sys;

use std::collections::VecDeque;
use std::time::Duration;

use micropython_rs::{Arg, Error, HwFn, Module, Returns};

// The same numbers on Linux, macOS and Windows
const ENOENT: i32 = 2;
const EIO: i32 = 5;
const EBADF: i32 = 9;
#[cfg_attr(unix, allow(dead_code))] // (unix: libc's)
const ENODEV: i32 = 19;
const EINVAL: i32 = 22;

pub const HW_MODULE: Module = Module {
    name: "_hw",
    doc: "The PC's GPIO lines, I2C buses, SPI devices and serial ports (under machine)",
    functions: &[
        HwFn::new(
            "gpio_open",
            "id, mode, pull, value",
            "A line: its handle (or -errno)",
        ),
        HwFn::new("gpio_read", "h", "0 or 1 (or -errno)"),
        HwFn::new("gpio_write", "h, v", "0 (or -errno)"),
        HwFn::new(
            "gpio_irq",
            "h, trigger",
            "Edge events: 1 rising, 2 falling, 3 both, 0 none",
        ),
        HwFn::new("i2c_open", "bus", "/dev/i2c-<bus> (or a path): its handle"),
        HwFn::new("i2c_scan", "h", "The addresses that answer").returning_values(),
        HwFn::new("i2c_read", "h, addr, n", "n bytes (or -errno)").returning_values(),
        HwFn::new("i2c_write", "h, addr, buf", "len(buf) (or -errno)"),
        HwFn::new(
            "i2c_write_read",
            "h, addr, buf, n",
            "Writes buf, then reads n bytes (or -errno)",
        )
        .returning_values(),
        HwFn::new(
            "spi_open",
            "id, baudrate, mode",
            "/dev/spidev<id>.0 (or 'B.C', a path): its handle",
        ),
        HwFn::new(
            "spi_xfer",
            "h, buf",
            "Writes buf: the bytes read meanwhile (or -errno)",
        )
        .returning_values(),
        HwFn::new("uart_open", "port, baudrate", "A serial port: its handle"),
        HwFn::new("uart_read", "h, n, timeout_ms", "Up to n bytes (or -errno)").returning_values(),
        HwFn::new("uart_write", "h, buf", "Bytes written (or -errno)"),
        HwFn::new("uart_any", "h", "Bytes waiting"),
        HwFn::new("close", "h", "Lets the device go"),
        HwFn::new("error", "errno", "The last error's words").returning_values(),
    ],
    constants: &[],
};

/// A failure: the errno and what it means here.
#[derive(Debug)]
pub struct DevError {
    pub errno: i32,
    text: String,
    interrupted: bool,
}

impl DevError {
    pub fn os(errno: i32, text: String) -> DevError {
        DevError {
            errno,
            text,
            interrupted: false,
        }
    }

    /// Ctrl-C during a wait.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn interrupted() -> DevError {
        DevError {
            errno: 4,
            text: String::new(),
            interrupted: true,
        }
    }

    /// An error opening or using `path`.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn io(err: std::io::Error, path: &str) -> DevError {
        let errno = err.raw_os_error().unwrap_or(EIO);
        let text = match errno {
            ENOENT => format!("{path}: no such device"),
            #[cfg(unix)]
            libc::EACCES => format!("{path}: permission denied ({})", access_hint(path)),
            _ => format!("{path}: {}", os_text(errno)),
        };
        DevError::os(errno, text)
    }
}

/// The OS's words for an errno, without "(os error N)".
fn os_text(errno: i32) -> String {
    let text = std::io::Error::from_raw_os_error(errno).to_string();
    match text.find(" (os error") {
        Some(end) => text[..end].to_string(),
        None => text,
    }
}

/// Who may open `path`, and how to be one of them.
#[cfg(unix)]
fn access_hint(path: &str) -> String {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return "can't see who may".into();
    };
    // SAFETY: getgrgid's result is read at once (one thread opens devices)
    let group = unsafe {
        let g = libc::getgrgid(meta.gid());
        if g.is_null() {
            meta.gid().to_string()
        } else {
            std::ffi::CStr::from_ptr((*g).gr_name)
                .to_string_lossy()
                .into_owned()
        }
    };
    let mode = meta.mode();
    if group != "root" && mode & 0o060 == 0o060 {
        format!("for the group '{group}': sudo usermod -aG {group} $USER, then log in again")
    } else {
        format!(
            "only root may open it, mode {:o}: a udev rule can give it to a group",
            mode & 0o777
        )
    }
}

/// The errno's name, as MicroPython prints it first (`ENODEV`).
fn errno_name(errno: i32) -> Option<&'static str> {
    #[cfg(unix)]
    {
        use libc::*;
        let names: &[(i32, &str)] = &[
            (EPERM, "EPERM"),
            (ENOENT, "ENOENT"),
            (EINTR, "EINTR"),
            (EIO, "EIO"),
            (ENXIO, "ENXIO"),
            (EBADF, "EBADF"),
            (EAGAIN, "EAGAIN"),
            (EACCES, "EACCES"),
            (EBUSY, "EBUSY"),
            (ENODEV, "ENODEV"),
            (EINVAL, "EINVAL"),
            (ENOTTY, "ENOTTY"),
            (EMSGSIZE, "EMSGSIZE"),
            (EOPNOTSUPP, "EOPNOTSUPP"),
            (ETIMEDOUT, "ETIMEDOUT"),
        ];
        names
            .iter()
            .find(|(n, _)| *n == errno)
            .map(|(_, name)| *name)
    }
    #[cfg(not(unix))]
    {
        match errno {
            ENOENT => Some("ENOENT"),
            EBADF => Some("EBADF"),
            ENODEV => Some("ENODEV"),
            EINVAL => Some("EINVAL"),
            _ => None,
        }
    }
}

enum Dev {
    #[cfg(target_os = "linux")]
    Line(gpio::Line),
    #[cfg(target_os = "linux")]
    I2c(i2c::Bus),
    #[cfg(target_os = "linux")]
    Spi(spi::Device),
    #[cfg(unix)]
    Serial(serial::Port),
}

/// What isn't on this OS.
#[cfg(not(target_os = "linux"))]
fn linux_only(what: &str) -> DevError {
    DevError::os(
        ENODEV,
        format!("{what} works on Linux (its /dev files), not on this OS"),
    )
}

/// The devices the script opened.
#[derive(Default)]
pub struct Devices {
    /// Handle h is `slots[h - 1]`: the device and what it is (a line's
    /// `gpiochip0:17`, a path), so opening it again finds it.
    slots: Vec<Option<(String, Dev)>>,
    /// The last error, for `error()`
    errno: i32,
    text: String,
    /// Edges seen, by handle, waiting for `poll_event`
    queued: VecDeque<i64>,
}

/// A Python value as the id of a device: a number or a name.
fn id<'a>(arg: &Arg<'a>) -> Result<Result<i64, &'a str>, Error> {
    match *arg {
        Arg::Int(n) => Ok(Ok(n)),
        Arg::Str(s) => Ok(Err(s)),
        _ => Err(Error::TypeError),
    }
}

fn bytes<'a>(arg: &Arg<'a>) -> Result<&'a [u8], Error> {
    match *arg {
        Arg::Bytes(b) => Ok(b),
        // A str as its UTF-8, as MicroPython's write() takes one
        Arg::Str(s) => Ok(s.as_bytes()),
        _ => Err(Error::TypeError),
    }
}

// (Windows has no devices yet)
#[cfg_attr(not(unix), allow(dead_code))]
impl Devices {
    fn find(&self, key: &str) -> Option<i64> {
        self.slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|(k, _)| k == key))
            .map(|i| i as i64 + 1)
    }

    fn add(&mut self, key: String, dev: Dev) -> i64 {
        let slot = Some((key, dev));
        match self.slots.iter().position(Option::is_none) {
            Some(i) => {
                self.slots[i] = slot;
                i as i64 + 1
            }
            None => {
                self.slots.push(slot);
                self.slots.len() as i64
            }
        }
    }

    fn dev(&mut self, h: i64) -> Result<&mut Dev, DevError> {
        usize::try_from(h - 1)
            .ok()
            .and_then(|i| self.slots.get_mut(i))
            .and_then(|s| s.as_mut())
            .map(|(_, dev)| dev)
            .ok_or_else(|| DevError::os(EBADF, format!("no device {h} (closed?)")))
    }

    /// Lets every device go (a soft reset).
    pub fn close_all(&mut self) {
        self.slots.clear();
        self.queued.clear();
    }

    /// An error as Python gets it: -errno, the words kept for `error()`.
    fn fail(&mut self, err: DevError) -> Result<i64, Error> {
        if err.interrupted {
            return Err(Error::Interrupted);
        }
        self.errno = err.errno;
        self.text = err.text;
        Ok(-i64::from(err.errno))
    }

    /// `_hw.name(args)` for the functions returning an int.
    pub fn call(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        let result = match name {
            "gpio_open" => self.gpio_open(id(&args[0])?, int(1)?, int(2)?, int(3)?),
            "gpio_read" => self.gpio_read(int(0)?),
            "gpio_write" => self.gpio_write(int(0)?, int(1)? != 0),
            "gpio_irq" => self.gpio_irq(int(0)?, int(1)?),
            "i2c_open" => self.i2c_open(id(&args[0])?),
            "i2c_write" => self.i2c_write(int(0)?, int(1)?, bytes(&args[2])?),
            "spi_open" => self.spi_open(id(&args[0])?, int(1)?, int(2)?),
            "uart_open" => self.uart_open(id(&args[0])?, int(1)?),
            "uart_write" => self.uart_write(int(0)?, bytes(&args[1])?),
            "uart_any" => self.uart_any(int(0)?),
            "close" => {
                if let Ok(i) = usize::try_from(int(0)? - 1) {
                    if let Some(slot) = self.slots.get_mut(i) {
                        *slot = None;
                    }
                }
                self.queued.retain(|&h| h != args[0].int().unwrap_or(0));
                return Ok(None);
            }
            _ => return Err(Error::UnknownIdentifier),
        };
        result.or_else(|e| self.fail(e)).map(Some)
    }

    /// `_hw.name(args)` for the functions returning data (or an int: -errno).
    pub fn call_values(
        &mut self,
        name: &str,
        args: &[Arg<'_>],
        out: &mut Returns<'_>,
    ) -> Result<(), Error> {
        let int = |i: usize| args[i].int();
        let data = match name {
            "error" => {
                let errno = int(0)? as i32;
                let words = if errno == self.errno && !self.text.is_empty() {
                    self.text.clone()
                } else {
                    os_text(errno)
                };
                return match errno_name(errno) {
                    Some(name) => out.str(&format!("{name}: {words}")),
                    None => out.str(&words),
                };
            }
            "i2c_scan" => match self.i2c_scan(int(0)?) {
                Ok(found) => {
                    out.begin_list()?;
                    for addr in found {
                        out.int(addr.into())?;
                    }
                    return out.end();
                }
                Err(e) => Err(e),
            },
            "i2c_read" => self.i2c_read(int(0)?, int(1)?, int(2)?),
            "i2c_write_read" => self.i2c_write_read(int(0)?, int(1)?, bytes(&args[2])?, int(3)?),
            "spi_xfer" => self.spi_xfer(int(0)?, bytes(&args[1])?),
            "uart_read" => self.uart_read(int(0)?, int(1)?, int(2)?),
            _ => return Err(Error::UnknownIdentifier),
        };
        match data {
            Ok(data) => out.bytes(&data),
            Err(e) => {
                let n = self.fail(e)?;
                out.int(n)
            }
        }
    }

    /// The next edge's handle, for `Pin.irq`'s callback.
    pub fn poll_event(&mut self) -> Option<i64> {
        if self.queued.is_empty() {
            self.take_edges();
        }
        self.queued.pop_front()
    }

    /// Whether any line reports edges (a sleep then watches them).
    pub fn has_edges(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.slots
                .iter()
                .flatten()
                .any(|(_, d)| matches!(d, Dev::Line(l) if l.has_edges()))
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Waits up to `slice` for an edge: true when one came (it's queued).
    pub fn wait_edge(&mut self, slice: Duration) -> bool {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::io::AsRawFd;
            let mut fds: Vec<libc::pollfd> = self
                .slots
                .iter()
                .flatten()
                .filter_map(|(_, d)| match d {
                    Dev::Line(l) if l.has_edges() => Some(libc::pollfd {
                        fd: l.file().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    }),
                    _ => None,
                })
                .collect();
            let ms = slice.as_millis().clamp(1, 1000) as i32;
            // SAFETY: valid pollfds
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) } > 0 {
                self.take_edges();
            }
        }
        #[cfg(not(target_os = "linux"))]
        std::thread::sleep(slice);
        !self.queued.is_empty()
    }

    /// Queues the handles of the lines with an edge waiting.
    fn take_edges(&mut self) {
        #[cfg(target_os = "linux")]
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if let Some((_, Dev::Line(line))) = slot {
                while line.take_edge() {
                    self.queued.push_back(i as i64 + 1);
                }
            }
        }
    }
}

// The devices themselves, by OS

#[cfg(target_os = "linux")]
impl Devices {
    fn line(&mut self, h: i64) -> Result<&mut gpio::Line, DevError> {
        match self.dev(h)? {
            Dev::Line(l) => Ok(l),
            _ => Err(DevError::os(EBADF, format!("device {h} isn't a pin"))),
        }
    }

    fn gpio_open(
        &mut self,
        id: Result<i64, &str>,
        mode: i64,
        pull: i64,
        value: i64,
    ) -> Result<i64, DevError> {
        let id = match id {
            Ok(n) => gpio::PinId::Number(
                u32::try_from(n).map_err(|_| DevError::os(EINVAL, format!("no pin {n}")))?,
            ),
            Err(name) => gpio::PinId::parse_name(name),
        };
        let (chip, offset) = gpio::resolve(&id)?;
        let key = format!("{chip}:{offset}");
        let flags = gpio::flags(mode, pull)?;
        let value = (value >= 0).then_some(value != 0);
        let h = match self.find(&key) {
            Some(h) => {
                if flags != 0 {
                    self.line(h)?.configure(flags, value)?;
                }
                h
            }
            None => {
                let line = gpio::Line::open(&chip, offset, flags, value)?;
                self.add(key, Dev::Line(line))
            }
        };
        // A value for a line whose mode isn't set here
        if let (Some(v), 0) = (value, flags) {
            self.line(h)?.write(v)?;
        }
        Ok(h)
    }

    fn gpio_read(&mut self, h: i64) -> Result<i64, DevError> {
        self.line(h)?.read().map(i64::from)
    }

    fn gpio_write(&mut self, h: i64, v: bool) -> Result<i64, DevError> {
        self.line(h)?.write(v).map(|()| 0)
    }

    fn gpio_irq(&mut self, h: i64, trigger: i64) -> Result<i64, DevError> {
        self.line(h)?
            .edges(trigger & 1 != 0, trigger & 2 != 0)
            .map(|()| 0)
    }

    fn bus(&mut self, h: i64) -> Result<&mut i2c::Bus, DevError> {
        match self.dev(h)? {
            Dev::I2c(b) => Ok(b),
            _ => Err(DevError::os(EBADF, format!("device {h} isn't an I2C bus"))),
        }
    }

    fn i2c_open(&mut self, id: Result<i64, &str>) -> Result<i64, DevError> {
        let path = i2c::path(id);
        if let Some(h) = self.find(&path) {
            return Ok(h);
        }
        let bus = i2c::Bus::open(&path)?;
        Ok(self.add(path, Dev::I2c(bus)))
    }

    fn i2c_scan(&mut self, h: i64) -> Result<Vec<u16>, DevError> {
        Ok(self.bus(h)?.scan())
    }

    fn i2c_read(&mut self, h: i64, addr: i64, n: i64) -> Result<Vec<u8>, DevError> {
        let n = usize::try_from(n).map_err(|_| DevError::os(EINVAL, "a negative count".into()))?;
        self.bus(h)?.read(addr as u16, n)
    }

    fn i2c_write(&mut self, h: i64, addr: i64, buf: &[u8]) -> Result<i64, DevError> {
        self.bus(h)?.write(addr as u16, buf)?;
        Ok(buf.len() as i64)
    }

    fn i2c_write_read(
        &mut self,
        h: i64,
        addr: i64,
        buf: &[u8],
        n: i64,
    ) -> Result<Vec<u8>, DevError> {
        let n = usize::try_from(n).map_err(|_| DevError::os(EINVAL, "a negative count".into()))?;
        self.bus(h)?.write_read(addr as u16, buf, n)
    }

    fn spi_open(&mut self, id: Result<i64, &str>, baud: i64, mode: i64) -> Result<i64, DevError> {
        let path = spi::path(id);
        let h = match self.find(&path) {
            Some(h) => h,
            None => {
                let dev = spi::Device::open(&path)?;
                self.add(path, Dev::Spi(dev))
            }
        };
        let Dev::Spi(dev) = self.dev(h)? else {
            unreachable!()
        };
        dev.configure(baud.clamp(1, u32::MAX.into()) as u32, (mode & 3) as u8)?;
        Ok(h)
    }

    fn spi_xfer(&mut self, h: i64, buf: &[u8]) -> Result<Vec<u8>, DevError> {
        match self.dev(h)? {
            Dev::Spi(d) => d.transfer(buf),
            _ => Err(DevError::os(
                EBADF,
                format!("device {h} isn't an SPI device"),
            )),
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl Devices {
    fn gpio_open(&mut self, _: Result<i64, &str>, _: i64, _: i64, _: i64) -> Result<i64, DevError> {
        Err(linux_only("GPIO"))
    }
    fn gpio_read(&mut self, h: i64) -> Result<i64, DevError> {
        self.dev(h).map(|_| 0)
    }
    fn gpio_write(&mut self, h: i64, _: bool) -> Result<i64, DevError> {
        self.dev(h).map(|_| 0)
    }
    fn gpio_irq(&mut self, h: i64, _: i64) -> Result<i64, DevError> {
        self.dev(h).map(|_| 0)
    }
    fn i2c_open(&mut self, _: Result<i64, &str>) -> Result<i64, DevError> {
        Err(linux_only("I2C"))
    }
    fn i2c_scan(&mut self, h: i64) -> Result<Vec<u16>, DevError> {
        self.dev(h).map(|_| Vec::new())
    }
    fn i2c_read(&mut self, h: i64, _: i64, _: i64) -> Result<Vec<u8>, DevError> {
        self.dev(h).map(|_| Vec::new())
    }
    fn i2c_write(&mut self, h: i64, _: i64, _: &[u8]) -> Result<i64, DevError> {
        self.dev(h).map(|_| 0)
    }
    fn i2c_write_read(&mut self, h: i64, _: i64, _: &[u8], _: i64) -> Result<Vec<u8>, DevError> {
        self.dev(h).map(|_| Vec::new())
    }
    fn spi_open(&mut self, _: Result<i64, &str>, _: i64, _: i64) -> Result<i64, DevError> {
        Err(linux_only("SPI"))
    }
    fn spi_xfer(&mut self, h: i64, _: &[u8]) -> Result<Vec<u8>, DevError> {
        self.dev(h).map(|_| Vec::new())
    }
}

#[cfg(unix)]
impl Devices {
    fn port(&mut self, h: i64) -> Result<&mut serial::Port, DevError> {
        match self.dev(h)? {
            Dev::Serial(p) => Ok(p),
            #[allow(unreachable_patterns)]
            _ => Err(DevError::os(
                EBADF,
                format!("device {h} isn't a serial port"),
            )),
        }
    }

    fn uart_open(&mut self, id: Result<i64, &str>, baud: i64) -> Result<i64, DevError> {
        let path = match id {
            Ok(n) => {
                return Err(DevError::os(
                    EINVAL,
                    format!("UART({n}): a PC's serial port goes by its name, UART('/dev/ttyUSB0')"),
                ))
            }
            Err(path) => path.to_string(),
        };
        let h = match self.find(&path) {
            Some(h) => h,
            None => {
                let port = serial::Port::open(&path)?;
                self.add(path, Dev::Serial(port))
            }
        };
        let baud = u32::try_from(baud).map_err(|_| DevError::os(EINVAL, format!("{baud} baud")))?;
        self.port(h)?.configure(baud)?;
        Ok(h)
    }

    fn uart_read(&mut self, h: i64, n: i64, timeout_ms: i64) -> Result<Vec<u8>, DevError> {
        let n = n.clamp(0, 64 * 1024) as usize;
        self.port(h)?.read(n, timeout_ms.max(0) as u64)
    }

    fn uart_write(&mut self, h: i64, buf: &[u8]) -> Result<i64, DevError> {
        self.port(h)?.write(buf).map(|n| n as i64)
    }

    fn uart_any(&mut self, h: i64) -> Result<i64, DevError> {
        Ok(self.port(h)?.any() as i64)
    }
}

#[cfg(not(unix))]
impl Devices {
    fn uart_open(&mut self, _: Result<i64, &str>, _: i64) -> Result<i64, DevError> {
        Err(DevError::os(
            ENODEV,
            "serial ports work on Linux and macOS, not yet on Windows".into(),
        ))
    }
    fn uart_read(&mut self, h: i64, _: i64, _: i64) -> Result<Vec<u8>, DevError> {
        self.dev(h).map(|_| Vec::new())
    }
    fn uart_write(&mut self, h: i64, _: &[u8]) -> Result<i64, DevError> {
        self.dev(h).map(|_| 0)
    }
    fn uart_any(&mut self, h: i64) -> Result<i64, DevError> {
        self.dev(h).map(|_| 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_as_python_gets_them() {
        let mut devices = Devices::default();
        // A handle that was never opened
        assert_eq!(devices.call("gpio_read", &[Arg::Int(7)]), Ok(Some(-9)));
        assert!(devices.text.contains("no device 7"));
        let mut buf = [0u8; 256];
        let mut out = Returns::new(&mut buf);
        devices
            .call_values("error", &[Arg::Int(9)], &mut out)
            .unwrap();
        assert_eq!(errno_name(ENODEV), Some("ENODEV"));
        // (Windows words it its own way: "The system cannot find the file specified.")
        #[cfg(unix)]
        assert_eq!(os_text(ENOENT), "No such file or directory");
        assert!(!os_text(ENOENT).is_empty());
        // A missing device: ENOENT where the OS has such files
        let missing = devices.call("i2c_open", &[Arg::Str("/dev/i2c-mpy-none")]);
        #[cfg(target_os = "linux")]
        assert_eq!(missing, Ok(Some(-2)));
        #[cfg(not(target_os = "linux"))]
        assert_eq!(missing, Ok(Some(-19)));
    }
}
