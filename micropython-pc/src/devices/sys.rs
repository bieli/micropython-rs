//! What the device drivers share on Unix: errors with their errno, ioctl
//! request numbers, opening a device file.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;

use super::DevError;

/// The last system call's errno.
pub fn errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

/// An ioctl request number, as Linux's `_IOC` makes it (x86, ARM, RISC-V:
/// the generic layout).
#[cfg(target_os = "linux")]
pub const fn ioc(dir: u64, kind: u8, nr: u8, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((kind as u64) << 8) | nr as u64
}
#[cfg(target_os = "linux")]
pub const IOC_WRITE: u64 = 1;
#[cfg(target_os = "linux")]
pub const IOC_READ: u64 = 2;

/// `ioctl(fd, request, arg)`, its errno as an error.
///
/// # Safety
/// `arg` must be what the request expects: a pointer to its structure (or a
/// plain number for requests that take one).
pub unsafe fn ioctl<A>(file: &File, request: u64, arg: A) -> Result<i32, i32> {
    let r = libc::ioctl(file.as_raw_fd(), request as _, arg);
    if r < 0 {
        Err(errno())
    } else {
        Ok(r)
    }
}

/// Opens a device for reading and writing (`extra`: more `O_*` flags).
pub fn open(path: &str, extra: i32) -> Result<File, DevError> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(extra | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| DevError::io(e, path))
}

/// Waits up to `ms` for `file` to be readable (`events`: `POLLIN`) or
/// writable (`POLLOUT`). True when it is.
pub fn wait(file: &File, events: i16, ms: i32) -> bool {
    let mut fd = libc::pollfd {
        fd: file.as_raw_fd(),
        events,
        revents: 0,
    };
    // SAFETY: one valid pollfd
    unsafe { libc::poll(&mut fd, 1, ms) > 0 && fd.revents & events != 0 }
}
