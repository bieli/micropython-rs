//! SPI devices through Linux's spidev (`/dev/spidevB.C`: bus B, chip
//! select C): the kernel's driver drives the pins, the clock and the chip
//! select, which is low for each transfer.

use std::fs::File;
use std::mem::size_of;

use super::sys::{self, ioc, IOC_WRITE};
use super::DevError;

const KIND: u8 = b'k';
/// `SPI_IOC_MESSAGE(1)`
const MESSAGE_1: u64 = ioc(IOC_WRITE, KIND, 0, size_of::<Transfer>());
const WR_MODE: u64 = ioc(IOC_WRITE, KIND, 1, 1);
const WR_BITS_PER_WORD: u64 = ioc(IOC_WRITE, KIND, 3, 1);
const WR_MAX_SPEED_HZ: u64 = ioc(IOC_WRITE, KIND, 4, 4);

/// `struct spi_ioc_transfer`
#[repr(C)]
#[derive(Default)]
struct Transfer {
    tx_buf: u64,
    rx_buf: u64,
    len: u32,
    speed_hz: u32,
    delay_usecs: u16,
    bits_per_word: u8,
    cs_change: u8,
    tx_nbits: u8,
    rx_nbits: u8,
    word_delay_usecs: u8,
    pad: u8,
}

/// `id`: a bus (`/dev/spidevN.0`), `'B.C'` (`/dev/spidevB.C`) or a path.
pub fn path(id: Result<i64, &str>) -> String {
    match id {
        Ok(n) => format!("/dev/spidev{n}.0"),
        Err(path) if path.starts_with('/') => path.to_string(),
        Err(bus_cs) => format!("/dev/spidev{bus_cs}"),
    }
}

pub struct Device {
    file: File,
    pub path: String,
    speed: u32,
}

impl Device {
    pub fn open(path: &str) -> Result<Device, DevError> {
        Ok(Device {
            file: sys::open(path, 0)?,
            path: path.to_string(),
            speed: 0,
        })
    }

    /// The clock (Hz) and mode (0-3: polarity * 2 + phase); 8-bit words.
    pub fn configure(&mut self, speed: u32, mode: u8) -> Result<(), DevError> {
        let fail = |e| {
            DevError::os(
                e,
                format!("{}: can't set mode {mode}, {speed} Hz", self.path),
            )
        };
        unsafe {
            sys::ioctl(&self.file, WR_MODE, &mode).map_err(fail)?;
            sys::ioctl(&self.file, WR_BITS_PER_WORD, &8u8).map_err(fail)?;
            sys::ioctl(&self.file, WR_MAX_SPEED_HZ, &speed).map_err(fail)?;
        }
        self.speed = speed;
        Ok(())
    }

    /// Writes `out` and returns the bytes read meanwhile.
    pub fn transfer(&mut self, out: &[u8]) -> Result<Vec<u8>, DevError> {
        let mut back = vec![0u8; out.len()];
        if out.is_empty() {
            return Ok(back);
        }
        let mut transfer = Transfer {
            tx_buf: out.as_ptr() as u64,
            rx_buf: back.as_mut_ptr() as u64,
            len: out.len() as u32,
            speed_hz: self.speed,
            bits_per_word: 8,
            ..Default::default()
        };
        unsafe { sys::ioctl(&self.file, MESSAGE_1, &mut transfer) }.map_err(|e| {
            let why = if e == libc::EMSGSIZE {
                format!(
                    "{}: more bytes than spidev's bufsiz (4096 by default)",
                    self.path
                )
            } else {
                format!("{}: transfer failed", self.path)
            };
            DevError::os(e, why)
        })?;
        Ok(back)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_layouts() {
        // linux/spi/spidev.h
        assert_eq!(size_of::<Transfer>(), 32);
        assert_eq!(MESSAGE_1, 0x4020_6B00);
        assert_eq!(WR_MODE, 0x4001_6B01);
        assert_eq!(WR_MAX_SPEED_HZ, 0x4004_6B04);
        assert_eq!(path(Ok(0)), "/dev/spidev0.0");
        assert_eq!(path(Err("1.2")), "/dev/spidev1.2");
        assert_eq!(path(Err("/dev/spidev3.0")), "/dev/spidev3.0");
    }
}
