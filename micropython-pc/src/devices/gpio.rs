//! GPIO lines through Linux's GPIO character devices (`/dev/gpiochipN`, the
//! v2 interface, Linux 5.10 and later): a line requested for the script,
//! configured, read and written, and its edges as events for `Pin.irq`.
//!
//! A pin is named by its number on the first chip (`Pin(17)`: gpiochip0's
//! line 17, a Raspberry Pi's GPIO17), by the name the board gives its line
//! (`Pin('GPIO17')`, searched on every chip: right on a Pi 5 too, where the
//! header's chip isn't always the first), or as `'gpiochip4:17'`.

use std::fs::File;
use std::io::Read;
use std::mem::size_of;

use super::sys::{self, ioc, IOC_READ, IOC_WRITE};
use super::DevError;

const KIND: u8 = 0xB4;
const MAX_ATTRS: usize = 10;

pub const FLAG_INPUT: u64 = 1 << 2;
pub const FLAG_OUTPUT: u64 = 1 << 3;
pub const FLAG_EDGE_RISING: u64 = 1 << 4;
pub const FLAG_EDGE_FALLING: u64 = 1 << 5;
pub const FLAG_OPEN_DRAIN: u64 = 1 << 6;
pub const FLAG_BIAS_PULL_UP: u64 = 1 << 8;
pub const FLAG_BIAS_PULL_DOWN: u64 = 1 << 9;
const EDGES: u64 = FLAG_EDGE_RISING | FLAG_EDGE_FALLING;

const ATTR_OUTPUT_VALUES: u32 = 2;

/// `struct gpiochip_info`
#[repr(C)]
struct ChipInfo {
    name: [u8; 32],
    label: [u8; 32],
    lines: u32,
}

/// `struct gpio_v2_line_attribute` (its union as a u64)
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Attribute {
    id: u32,
    padding: u32,
    value: u64,
}

/// `struct gpio_v2_line_info`
#[repr(C)]
struct LineInfo {
    name: [u8; 32],
    consumer: [u8; 32],
    offset: u32,
    num_attrs: u32,
    flags: u64,
    attrs: [Attribute; MAX_ATTRS],
    padding: [u32; 4],
}

/// `struct gpio_v2_line_config_attribute`
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ConfigAttribute {
    attr: Attribute,
    mask: u64,
}

/// `struct gpio_v2_line_config`
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct LineConfig {
    flags: u64,
    num_attrs: u32,
    padding: [u32; 5],
    attrs: [ConfigAttribute; MAX_ATTRS],
}

/// `struct gpio_v2_line_request`
#[repr(C)]
struct LineRequest {
    offsets: [u32; 64],
    consumer: [u8; 32],
    config: LineConfig,
    num_lines: u32,
    event_buffer_size: u32,
    padding: [u32; 5],
    fd: i32,
}

/// `struct gpio_v2_line_values`
#[repr(C)]
struct LineValues {
    bits: u64,
    mask: u64,
}

/// `struct gpio_v2_line_event`
const EVENT_SIZE: usize = 48;

const GET_CHIPINFO: u64 = ioc(IOC_READ, KIND, 0x01, size_of::<ChipInfo>());
const GET_LINEINFO: u64 = ioc(IOC_READ | IOC_WRITE, KIND, 0x05, size_of::<LineInfo>());
const GET_LINE: u64 = ioc(IOC_READ | IOC_WRITE, KIND, 0x07, size_of::<LineRequest>());
const SET_CONFIG: u64 = ioc(IOC_READ | IOC_WRITE, KIND, 0x0D, size_of::<LineConfig>());
const GET_VALUES: u64 = ioc(IOC_READ | IOC_WRITE, KIND, 0x0E, size_of::<LineValues>());
const SET_VALUES: u64 = ioc(IOC_READ | IOC_WRITE, KIND, 0x0F, size_of::<LineValues>());

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// How a script names a pin.
#[derive(Clone, Debug, PartialEq)]
pub enum PinId {
    /// A line of gpiochip0.
    Number(u32),
    /// `gpiochipN:L`
    ChipLine(String, u32),
    /// A line's name, on any chip.
    Name(String),
}

impl PinId {
    /// A string id: `gpiochipN:L` (or `/dev/gpiochipN:L`), else a line's name.
    pub fn parse_name(name: &str) -> PinId {
        if let Some((chip, line)) = name.split_once(':') {
            let chip = chip.trim_start_matches("/dev/");
            if let (true, Ok(line)) = (chip.starts_with("gpiochip"), line.parse()) {
                return PinId::ChipLine(chip.to_string(), line);
            }
        }
        PinId::Name(name.to_string())
    }
}

struct Chip {
    file: File,
    path: String,
    lines: u32,
}

impl Chip {
    fn open(name: &str) -> Result<Chip, DevError> {
        let path = format!("/dev/{name}");
        let file = sys::open(&path, 0)?;
        // SAFETY: an all-zero ChipInfo is valid; the kernel fills it
        let mut info: ChipInfo = unsafe { std::mem::zeroed() };
        unsafe { sys::ioctl(&file, GET_CHIPINFO, &mut info) }
            .map_err(|e| DevError::os(e, format!("{path}: not a GPIO chip")))?;
        Ok(Chip {
            file,
            path,
            lines: info.lines,
        })
    }

    fn line_info(&self, offset: u32) -> Result<LineInfo, i32> {
        // SAFETY: as above
        let mut info: LineInfo = unsafe { std::mem::zeroed() };
        info.offset = offset;
        unsafe { sys::ioctl(&self.file, GET_LINEINFO, &mut info) }?;
        Ok(info)
    }
}

/// The GPIO chips, in order (`gpiochip0`, `gpiochip1`, ...).
fn chips() -> Vec<String> {
    let mut names: Vec<(u32, String)> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n = name.strip_prefix("gpiochip")?.parse().ok()?;
            Some((n, name))
        })
        .collect();
    names.sort();
    names.into_iter().map(|(_, name)| name).collect()
}

/// The chip and line a script's pin is.
fn find(id: &PinId) -> Result<(Chip, u32), DevError> {
    let (chip, offset) = match id {
        PinId::Number(n) => (Chip::open("gpiochip0")?, *n),
        PinId::ChipLine(chip, n) => (Chip::open(chip)?, *n),
        PinId::Name(name) => {
            for chip in chips() {
                let Ok(chip) = Chip::open(&chip) else {
                    continue;
                };
                for offset in 0..chip.lines {
                    if chip
                        .line_info(offset)
                        .is_ok_and(|info| text(&info.name) == *name)
                    {
                        return Ok((chip, offset));
                    }
                }
            }
            let chips = match chips().len() {
                0 => "no GPIO chips here".to_string(),
                1 => "1 GPIO chip searched".to_string(),
                n => format!("{n} GPIO chips searched"),
            };
            return Err(DevError::os(
                libc::ENOENT,
                format!("no GPIO line named '{name}' ({chips})"),
            ));
        }
    };
    if offset >= chip.lines {
        return Err(DevError::os(
            libc::EINVAL,
            format!("{} has lines 0-{}", chip.path, chip.lines.saturating_sub(1)),
        ));
    }
    Ok((chip, offset))
}

/// The chip (`gpiochip0`) and line a script's pin is.
pub fn resolve(id: &PinId) -> Result<(String, u32), DevError> {
    let (chip, offset) = find(id)?;
    Ok((chip.path.trim_start_matches("/dev/").to_string(), offset))
}

/// The kernel's flags for a mode and pull as `machine.Pin` numbers them
/// (IN 1, OUT 3, OPEN_DRAIN 7, -1 none; PULL_UP 2, PULL_DOWN 1, -1 none).
pub fn flags(mode: i64, pull: i64) -> Result<u64, DevError> {
    let mut flags = match mode {
        -1 => 0,
        1 => FLAG_INPUT,
        3 => FLAG_OUTPUT,
        7 => FLAG_OUTPUT | FLAG_OPEN_DRAIN,
        _ => return Err(DevError::os(libc::EINVAL, "invalid pin mode".into())),
    };
    match pull {
        2 => flags |= FLAG_BIAS_PULL_UP,
        1 => flags |= FLAG_BIAS_PULL_DOWN,
        _ => {}
    }
    // The kernel wants a direction with a pull: an input then
    if flags & (FLAG_INPUT | FLAG_OUTPUT) == 0 && flags != 0 {
        flags |= FLAG_INPUT;
    }
    Ok(flags)
}

fn config(flags: u64, value: Option<bool>) -> LineConfig {
    let mut config = LineConfig {
        flags,
        ..Default::default()
    };
    if let (Some(v), true) = (value, flags & FLAG_OUTPUT != 0) {
        config.num_attrs = 1;
        config.attrs[0] = ConfigAttribute {
            attr: Attribute {
                id: ATTR_OUTPUT_VALUES,
                padding: 0,
                value: v as u64,
            },
            mask: 1,
        };
    }
    config
}

/// A line the script holds.
pub struct Line {
    file: File,
    /// `gpiochip0:17`
    pub name: String,
    flags: u64,
}

impl Line {
    /// Requests `chip`'s line `offset` (see `resolve`) with `flags` (and an
    /// output's first value).
    pub fn open(
        chip: &str,
        offset: u32,
        flags: u64,
        value: Option<bool>,
    ) -> Result<Line, DevError> {
        let chip = Chip::open(chip)?;
        let name = format!("{}:{offset}", chip.path.trim_start_matches("/dev/"));
        // SAFETY: an all-zero request is valid; filled in below
        let mut request: LineRequest = unsafe { std::mem::zeroed() };
        request.offsets[0] = offset;
        request.consumer[..7].copy_from_slice(b"mpy-cli");
        request.config = config(flags, value);
        request.num_lines = 1;
        unsafe { sys::ioctl(&chip.file, GET_LINE, &mut request) }.map_err(|e| {
            let why = match e {
                libc::EBUSY => {
                    let user = chip
                        .line_info(offset)
                        .map(|i| text(&i.consumer))
                        .unwrap_or_default();
                    format!("{name} is in use (by '{user}')")
                }
                _ => format!("can't take {name}"),
            };
            DevError::os(e, why)
        })?;
        // SAFETY: the kernel gave this descriptor to us alone
        let file = unsafe { <File as std::os::unix::io::FromRawFd>::from_raw_fd(request.fd) };
        Ok(Line { file, name, flags })
    }

    /// New flags (and an output's value), edges kept.
    pub fn configure(&mut self, flags: u64, value: Option<bool>) -> Result<(), DevError> {
        let flags = flags | (self.flags & EDGES);
        // An output keeps its level unless a new one is given
        let value = match value {
            Some(v) => Some(v),
            None if flags & FLAG_OUTPUT != 0 => self.read().ok(),
            None => None,
        };
        self.set_config(flags, value)
    }

    /// Edge events: `FLAG_EDGE_RISING` and/or `FLAG_EDGE_FALLING`, or none.
    pub fn edges(&mut self, rising: bool, falling: bool) -> Result<(), DevError> {
        let mut flags = self.flags & !EDGES;
        if rising {
            flags |= FLAG_EDGE_RISING;
        }
        if falling {
            flags |= FLAG_EDGE_FALLING;
        }
        if flags & EDGES != 0 {
            // Edges are seen on inputs only
            flags = (flags & !(FLAG_OUTPUT | FLAG_OPEN_DRAIN)) | FLAG_INPUT;
        }
        self.set_config(flags, None)
    }

    fn set_config(&mut self, flags: u64, value: Option<bool>) -> Result<(), DevError> {
        let mut config = config(flags, value);
        unsafe { sys::ioctl(&self.file, SET_CONFIG, &mut config) }
            .map_err(|e| DevError::os(e, format!("can't set up {}", self.name)))?;
        self.flags = flags;
        Ok(())
    }

    pub fn has_edges(&self) -> bool {
        self.flags & EDGES != 0
    }

    pub fn read(&self) -> Result<bool, DevError> {
        let mut values = LineValues { bits: 0, mask: 1 };
        unsafe { sys::ioctl(&self.file, GET_VALUES, &mut values) }
            .map_err(|e| DevError::os(e, format!("can't read {}", self.name)))?;
        Ok(values.bits & 1 != 0)
    }

    pub fn write(&self, v: bool) -> Result<(), DevError> {
        let mut values = LineValues {
            bits: v as u64,
            mask: 1,
        };
        unsafe { sys::ioctl(&self.file, SET_VALUES, &mut values) }
            .map(drop)
            .map_err(|e| {
                let why = if e == libc::EPERM {
                    format!("{} isn't an output: Pin(id, Pin.OUT)", self.name)
                } else {
                    format!("can't write {}", self.name)
                };
                DevError::os(e, why)
            })
    }

    /// The edges that came, if any (without waiting).
    pub fn take_edge(&mut self) -> bool {
        if !self.has_edges() || !sys::wait(&self.file, libc::POLLIN, 0) {
            return false;
        }
        let mut event = [0u8; EVENT_SIZE];
        self.file.read(&mut event).is_ok_and(|n| n == EVENT_SIZE)
    }

    pub fn file(&self) -> &File {
        &self.file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_layouts() {
        // linux/gpio.h, checked against the request numbers it defines
        assert_eq!(GET_CHIPINFO, 0x8044_B401);
        assert_eq!(GET_LINEINFO, 0xC100_B405);
        assert_eq!(GET_LINE, 0xC250_B407);
        assert_eq!(SET_CONFIG, 0xC110_B40D);
        assert_eq!(GET_VALUES, 0xC010_B40E);
        assert_eq!(SET_VALUES, 0xC010_B40F);
        assert_eq!(std::mem::offset_of!(LineRequest, config), 288);
        assert_eq!(std::mem::offset_of!(LineRequest, fd), 588);
        assert_eq!(std::mem::offset_of!(LineInfo, flags), 72);
    }

    #[test]
    fn pin_names_and_flags() {
        assert_eq!(
            PinId::parse_name("gpiochip4:17"),
            PinId::ChipLine("gpiochip4".into(), 17)
        );
        assert_eq!(
            PinId::parse_name("/dev/gpiochip1:3"),
            PinId::ChipLine("gpiochip1".into(), 3)
        );
        assert_eq!(PinId::parse_name("GPIO17"), PinId::Name("GPIO17".into()));
        assert_eq!(flags(-1, -1).unwrap(), 0);
        assert_eq!(flags(-1, 2).unwrap(), FLAG_INPUT | FLAG_BIAS_PULL_UP);
        assert_eq!(flags(7, -1).unwrap(), FLAG_OUTPUT | FLAG_OPEN_DRAIN);
        assert!(flags(5, -1).is_err());
        let c = config(FLAG_OUTPUT, Some(true));
        assert_eq!((c.num_attrs, c.attrs[0].attr.value), (1, 1));
        assert_eq!(config(FLAG_INPUT, Some(true)).num_attrs, 0);
    }
}
