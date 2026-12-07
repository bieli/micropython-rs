//! I2C buses through Linux's i2c-dev (`/dev/i2c-N`): the kernel's driver
//! drives the pins and the clock. Transfers as `machine.I2C` makes them: with
//! `I2C_RDWR` (a write then a read with a repeated start) on a real I2C
//! adapter, or as SMBus transfers on an adapter that only speaks SMBus (a
//! PC's own: Intel's i801, `i2c-stub`): a register's bytes, up to 32.
//!
//! A device that doesn't answer is `ENODEV`, as on MicroPython's boards.

use std::fs::File;

use super::sys;
use super::DevError;

const I2C_SLAVE: u64 = 0x0703;
const I2C_FUNCS: u64 = 0x0705;
const I2C_RDWR: u64 = 0x0707;
const I2C_SMBUS: u64 = 0x0720;

const FUNC_I2C: u64 = 0x0000_0001;
const FUNC_SMBUS_QUICK: u64 = 0x0001_0000;
const FUNC_SMBUS_READ_BYTE: u64 = 0x0002_0000;

const M_RD: u16 = 0x0001;

const SMBUS_READ: u8 = 1;
const SMBUS_WRITE: u8 = 0;
const SMBUS_QUICK: u32 = 0;
const SMBUS_BYTE: u32 = 1;
const SMBUS_BYTE_DATA: u32 = 2;
const SMBUS_I2C_BLOCK_DATA: u32 = 8;
/// An SMBus block's most bytes.
const BLOCK_MAX: usize = 32;

/// `struct i2c_msg`
#[repr(C)]
struct Msg {
    addr: u16,
    flags: u16,
    len: u16,
    buf: *mut u8,
}

/// `struct i2c_rdwr_ioctl_data`
#[repr(C)]
struct RdWr {
    msgs: *mut Msg,
    nmsgs: u32,
}

/// `struct i2c_smbus_ioctl_data`; `data` points to `union i2c_smbus_data`
/// (a length byte, then up to 32 bytes, and room for a PEC byte).
#[repr(C)]
struct Smbus {
    read_write: u8,
    command: u8,
    size: u32,
    data: *mut [u8; BLOCK_MAX + 2],
}

/// The bus a script opened.
pub struct Bus {
    file: File,
    pub path: String,
    funcs: u64,
    /// The address the kernel talks to now.
    addr: Option<u16>,
}

/// `id`: a bus number (`/dev/i2c-N`) or a path.
pub fn path(id: Result<i64, &str>) -> String {
    match id {
        Ok(n) => format!("/dev/i2c-{n}"),
        Err(path) => path.to_string(),
    }
}

/// An errno of a device that didn't acknowledge, as MicroPython reports it.
fn no_answer(e: i32, addr: u16) -> DevError {
    match e {
        libc::ENXIO | libc::EREMOTEIO => {
            DevError::os(libc::ENODEV, format!("no answer from 0x{addr:02x}"))
        }
        _ => DevError::os(e, format!("transfer with 0x{addr:02x} failed")),
    }
}

impl Bus {
    pub fn open(path: &str) -> Result<Bus, DevError> {
        let file = sys::open(path, 0)?;
        let mut funcs: libc::c_ulong = 0;
        unsafe { sys::ioctl(&file, I2C_FUNCS, &mut funcs) }
            .map_err(|e| DevError::os(e, format!("{path}: not an I2C bus")))?;
        Ok(Bus {
            file,
            path: path.to_string(),
            funcs: funcs as u64,
            addr: None,
        })
    }

    fn is_i2c(&self) -> bool {
        self.funcs & FUNC_I2C != 0
    }

    fn select(&mut self, addr: u16) -> Result<(), DevError> {
        if addr > 0x7f {
            return Err(DevError::os(libc::EINVAL, "addresses are 7 bits".into()));
        }
        if self.addr != Some(addr) {
            // (a number, not a pointer)
            unsafe { sys::ioctl(&self.file, I2C_SLAVE, addr as libc::c_ulong) }.map_err(|e| {
                let why = if e == libc::EBUSY {
                    format!("0x{addr:02x} has a kernel driver")
                } else {
                    format!("can't address 0x{addr:02x}")
                };
                DevError::os(e, why)
            })?;
            self.addr = Some(addr);
        }
        Ok(())
    }

    fn smbus(
        &self,
        read: bool,
        command: u8,
        size: u32,
        data: &mut [u8; BLOCK_MAX + 2],
    ) -> Result<(), i32> {
        let mut args = Smbus {
            read_write: if read { SMBUS_READ } else { SMBUS_WRITE },
            command,
            size,
            data,
        };
        unsafe { sys::ioctl(&self.file, I2C_SMBUS, &mut args) }.map(drop)
    }

    fn rdwr(&self, msgs: &mut [Msg]) -> Result<(), i32> {
        let mut args = RdWr {
            msgs: msgs.as_mut_ptr(),
            nmsgs: msgs.len() as u32,
        };
        unsafe { sys::ioctl(&self.file, I2C_RDWR, &mut args) }.map(drop)
    }

    fn smbus_only(&self, what: &str) -> DevError {
        DevError::os(
            libc::EOPNOTSUPP,
            format!("{} is an SMBus adapter: {what}", self.path),
        )
    }

    /// The addresses that answer, 0x08-0x77. As `i2cdetect` probes: a
    /// read where EEPROMs may be (0x30-0x37, 0x50-0x5f: a quick write could
    /// change one), a quick write elsewhere. One with a kernel driver counts.
    pub fn scan(&mut self) -> Vec<u16> {
        let mut found = Vec::new();
        for addr in 0x08..=0x77u16 {
            match self.select(addr) {
                Ok(()) => {}
                Err(e) if e.errno == libc::EBUSY => {
                    found.push(addr);
                    continue;
                }
                Err(_) => continue,
            }
            let eeprom = (0x30..=0x37).contains(&addr) || (0x50..=0x5f).contains(&addr);
            let mut data = [0u8; BLOCK_MAX + 2];
            let answered = if (eeprom || self.funcs & FUNC_SMBUS_QUICK == 0)
                && self.funcs & FUNC_SMBUS_READ_BYTE != 0
            {
                self.smbus(true, 0, SMBUS_BYTE, &mut data).is_ok()
            } else if self.funcs & FUNC_SMBUS_QUICK != 0 {
                self.smbus(false, 0, SMBUS_QUICK, &mut data).is_ok()
            } else {
                let mut msg = [Msg {
                    addr,
                    flags: M_RD,
                    len: 1,
                    buf: data.as_mut_ptr(),
                }];
                self.rdwr(&mut msg).is_ok()
            };
            if answered {
                found.push(addr);
            }
        }
        found
    }

    /// `n` bytes from `addr`.
    pub fn read(&mut self, addr: u16, n: usize) -> Result<Vec<u8>, DevError> {
        self.select(addr)?;
        if self.is_i2c() {
            let mut buf = vec![0u8; n];
            let mut msg = [Msg {
                addr,
                flags: M_RD,
                len: n as u16,
                buf: buf.as_mut_ptr(),
            }];
            self.rdwr(&mut msg).map_err(|e| no_answer(e, addr))?;
            return Ok(buf);
        }
        if n != 1 {
            return Err(self.smbus_only("reads one byte at a time (readfrom_mem reads more)"));
        }
        let mut data = [0u8; BLOCK_MAX + 2];
        self.smbus(true, 0, SMBUS_BYTE, &mut data)
            .map_err(|e| no_answer(e, addr))?;
        Ok(vec![data[0]])
    }

    /// `buf` to `addr`.
    pub fn write(&mut self, addr: u16, buf: &[u8]) -> Result<(), DevError> {
        self.select(addr)?;
        if self.is_i2c() {
            let mut buf = buf.to_vec();
            let mut msg = [Msg {
                addr,
                flags: 0,
                len: buf.len() as u16,
                buf: buf.as_mut_ptr(),
            }];
            return self.rdwr(&mut msg).map_err(|e| no_answer(e, addr));
        }
        let mut data = [0u8; BLOCK_MAX + 2];
        let (command, size) = match buf {
            [] => (0, SMBUS_QUICK),
            [byte] => (*byte, SMBUS_BYTE),
            [register, value] => {
                data[0] = *value;
                (*register, SMBUS_BYTE_DATA)
            }
            [register, rest @ ..] if rest.len() <= BLOCK_MAX => {
                data[0] = rest.len() as u8;
                data[1..=rest.len()].copy_from_slice(rest);
                (*register, SMBUS_I2C_BLOCK_DATA)
            }
            _ => return Err(self.smbus_only("a register and up to 32 bytes at a time")),
        };
        self.smbus(false, command, size, &mut data)
            .map_err(|e| no_answer(e, addr))
    }

    /// Writes `out` then reads `n` bytes (a repeated start): a register's.
    pub fn write_read(&mut self, addr: u16, out: &[u8], n: usize) -> Result<Vec<u8>, DevError> {
        self.select(addr)?;
        if self.is_i2c() {
            let mut out = out.to_vec();
            let mut buf = vec![0u8; n];
            let mut msgs = [
                Msg {
                    addr,
                    flags: 0,
                    len: out.len() as u16,
                    buf: out.as_mut_ptr(),
                },
                Msg {
                    addr,
                    flags: M_RD,
                    len: n as u16,
                    buf: buf.as_mut_ptr(),
                },
            ];
            self.rdwr(&mut msgs).map_err(|e| no_answer(e, addr))?;
            return Ok(buf);
        }
        let [register] = out else {
            return Err(self.smbus_only("8-bit register addresses only"));
        };
        let mut data = [0u8; BLOCK_MAX + 2];
        match n {
            0 => Ok(Vec::new()),
            1 => {
                self.smbus(true, *register, SMBUS_BYTE_DATA, &mut data)
                    .map_err(|e| no_answer(e, addr))?;
                Ok(vec![data[0]])
            }
            2..=BLOCK_MAX => {
                data[0] = n as u8;
                self.smbus(true, *register, SMBUS_I2C_BLOCK_DATA, &mut data)
                    .map_err(|e| no_answer(e, addr))?;
                let got = (data[0] as usize).min(n);
                Ok(data[1..=got].to_vec())
            }
            _ => Err(self.smbus_only("up to 32 bytes at a time")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn the_kernels_layouts() {
        // linux/i2c.h and i2c-dev.h on a 64-bit system
        assert_eq!(size_of::<Msg>(), 16);
        assert_eq!(size_of::<RdWr>(), 16);
        assert_eq!(size_of::<Smbus>(), 16);
        assert_eq!(std::mem::offset_of!(Smbus, size), 4);
        assert_eq!(path(Ok(1)), "/dev/i2c-1");
        assert_eq!(path(Err("/dev/i2c-7")), "/dev/i2c-7");
        assert_eq!(no_answer(libc::ENXIO, 0x50).errno, libc::ENODEV);
        assert_eq!(no_answer(libc::EIO, 0x50).errno, libc::EIO);
    }
}
