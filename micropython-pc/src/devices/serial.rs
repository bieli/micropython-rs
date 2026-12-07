//! Serial ports (`/dev/ttyUSB0`, `/dev/ttyACM0`, macOS's
//! `/dev/cu.usbserial-*`), raw: 8 data bits, no parity, 1 stop bit, no flow
//! control, as `machine.UART` has them on the boards. Reads wait in slices,
//! so Ctrl-C stops them.

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::io::AsRawFd;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::sys;
use super::DevError;
use crate::bridge::ABORT;

/// How long a wait goes without looking at Ctrl-C.
const SLICE_MS: u64 = 20;

pub struct Port {
    file: File,
    pub path: String,
}

/// The termios speed for `baud`: Linux has a constant for each standard
/// rate; macOS takes the number itself.
#[cfg(target_os = "linux")]
fn speed(baud: u32) -> Option<libc::speed_t> {
    use libc::*;
    Some(match baud {
        50 => B50,
        75 => B75,
        110 => B110,
        134 => B134,
        150 => B150,
        200 => B200,
        300 => B300,
        600 => B600,
        1200 => B1200,
        1800 => B1800,
        2400 => B2400,
        4800 => B4800,
        9600 => B9600,
        19200 => B19200,
        38400 => B38400,
        57600 => B57600,
        115200 => B115200,
        230400 => B230400,
        460800 => B460800,
        500000 => B500000,
        576000 => B576000,
        921600 => B921600,
        1000000 => B1000000,
        1152000 => B1152000,
        1500000 => B1500000,
        2000000 => B2000000,
        2500000 => B2500000,
        3000000 => B3000000,
        3500000 => B3500000,
        4000000 => B4000000,
        _ => return None,
    })
}

#[cfg(not(target_os = "linux"))]
fn speed(baud: u32) -> Option<libc::speed_t> {
    Some(baud as libc::speed_t)
}

impl Port {
    pub fn open(path: &str) -> Result<Port, DevError> {
        let file = sys::open(path, libc::O_NOCTTY | libc::O_NONBLOCK)?;
        Ok(Port {
            file,
            path: path.to_string(),
        })
    }

    /// Raw, 8N1, at `baud`.
    pub fn configure(&mut self, baud: u32) -> Result<(), DevError> {
        let fd = self.file.as_raw_fd();
        let Some(speed) = speed(baud) else {
            return Err(DevError::os(
                libc::EINVAL,
                format!("{baud} baud: not a standard rate (9600, 115200, ...)"),
            ));
        };
        let fail = |what: &str| DevError::os(sys::errno(), format!("{}: {what}", self.path));
        // SAFETY: termios is plain data, filled by tcgetattr
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut t) != 0 {
                return Err(fail("not a serial port"));
            }
            libc::cfmakeraw(&mut t);
            t.c_cflag |= libc::CLOCAL | libc::CREAD;
            t.c_cflag &= !(libc::CSTOPB | libc::PARENB);
            #[cfg(target_os = "linux")]
            {
                t.c_cflag &= !libc::CRTSCTS;
            }
            t.c_iflag &= !(libc::IXON | libc::IXOFF | libc::IXANY);
            t.c_cc[libc::VMIN] = 0;
            t.c_cc[libc::VTIME] = 0;
            if libc::cfsetispeed(&mut t, speed) != 0 || libc::cfsetospeed(&mut t, speed) != 0 {
                return Err(fail("can't set the rate"));
            }
            if libc::tcsetattr(fd, libc::TCSANOW, &t) != 0 {
                return Err(fail("can't set it up"));
            }
        }
        Ok(())
    }

    /// Up to `n` bytes: what comes within `timeout_ms` (0: what's there).
    pub fn read(&mut self, n: usize, timeout_ms: u64) -> Result<Vec<u8>, DevError> {
        let end = Instant::now() + Duration::from_millis(timeout_ms);
        let mut data = vec![0u8; n];
        let mut got = 0;
        loop {
            match self.file.read(&mut data[got..]) {
                Ok(k) => got += k,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(DevError::io(e, &self.path)),
            }
            let left = end.saturating_duration_since(Instant::now());
            if got == n || left.is_zero() {
                break;
            }
            if ABORT.load(Ordering::Relaxed) {
                return Err(DevError::interrupted());
            }
            let slice = left.min(Duration::from_millis(SLICE_MS));
            sys::wait(&self.file, libc::POLLIN, slice.as_millis().max(1) as i32);
        }
        data.truncate(got);
        Ok(data)
    }

    /// All of `buf`.
    pub fn write(&mut self, buf: &[u8]) -> Result<usize, DevError> {
        let mut sent = 0;
        while sent < buf.len() {
            match self.file.write(&buf[sent..]) {
                Ok(k) => sent += k,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if ABORT.load(Ordering::Relaxed) {
                        return Err(DevError::interrupted());
                    }
                    sys::wait(&self.file, libc::POLLOUT, SLICE_MS as i32);
                }
                Err(e) => return Err(DevError::io(e, &self.path)),
            }
        }
        Ok(sent)
    }

    /// Bytes waiting to be read.
    pub fn any(&self) -> usize {
        let mut n: libc::c_int = 0;
        // SAFETY: FIONREAD writes an int (its type differs between libcs)
        #[allow(clippy::unnecessary_cast)]
        match unsafe { sys::ioctl(&self.file, libc::FIONREAD as u64, &mut n) } {
            Ok(_) => n.max(0) as usize,
            Err(_) => 0,
        }
    }
}
