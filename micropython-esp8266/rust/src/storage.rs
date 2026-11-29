//! Files in the NodeMCU's flash: the core library's flat file system
//! (`micropython_rs::flatfs`, as on the other boards) on the 1 MB `vfs`
//! partition (sdk/partitions.csv: 0x100000-0x1FFFFF, 32 files of up to
//! 32 KB), through the SDK's partition functions (sdk/main/hw.c), which keep
//! every access inside it. The flash's 4 KB sectors are flatfs's sectors.

use micropython_rs::flatfs::{Flash, FlatFs, FsError};

extern "C" {
    fn mp_vfs_size() -> u32;
    fn mp_vfs_read(off: u32, buf: *mut u8, len: u32) -> i32;
    fn mp_vfs_write(off: u32, data: *const u8, len: u32) -> i32;
    fn mp_vfs_erase(off: u32, len: u32) -> i32;
}

pub type Files = FlatFs<VfsFlash>;

/// The `vfs` partition.
pub struct VfsFlash {
    size: u32,
}

fn check(r: i32) -> Result<(), FsError> {
    if r == 0 {
        Ok(())
    } else {
        Err(FsError::Io)
    }
}

impl Flash for VfsFlash {
    fn size(&self) -> u32 {
        self.size
    }

    fn read(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), FsError> {
        // SAFETY: the C side writes `len` bytes into `buf`
        check(unsafe { mp_vfs_read(offset, buf.as_mut_ptr(), buf.len() as u32) })
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), FsError> {
        // SAFETY: the C side reads `len` bytes from `data`
        check(unsafe { mp_vfs_write(offset, data.as_ptr(), data.len() as u32) })
    }

    fn erase(&mut self, offset: u32, len: u32) -> Result<(), FsError> {
        // SAFETY: plain values
        check(unsafe { mp_vfs_erase(offset, len) })
    }
}

/// Mounts the file system, or `None` with a message on the console.
pub fn mount() -> Option<Files> {
    // SAFETY: a lookup of the partition table
    let size = unsafe { mp_vfs_size() };
    match FlatFs::mount(VfsFlash { size }) {
        Ok(files) => Some(files),
        Err(err) => {
            crate::sys::write(b"File system error: ");
            crate::sys::write(err.message().as_bytes());
            crate::sys::write(b"\r\n");
            None
        }
    }
}
