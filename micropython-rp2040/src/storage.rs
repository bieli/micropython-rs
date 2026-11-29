//! Files in the board's flash: the core library's flat file system
//! (`micropython_rs::flatfs`, as on the other boards) on the flash's second
//! MB (0x10100000-0x101FFFFF: 32 files of up to 32 KB; memory/memory.x keeps
//! the firmware out of it). Every access is checked against the region.
//!
//! Reads are plain loads from the memory-mapped flash (XIP). Erases and
//! writes go through the boot ROM's flash routines (`flash.rs`, run from
//! RAM), with the interrupts off meanwhile: nothing may run from flash then
//! (the other core never starts). The ROM programs whole 256-byte pages: a
//! shorter write is padded with 0xFF, which leaves a NOR flash's bits as they
//! are. The routines flush the XIP cache, so later reads see the new data.

use micropython_rs::flatfs::{Flash, FlatFs, FsError};

/// The region: its offset in the flash, its size.
const BASE: u32 = 0x0010_0000;
const SIZE: u32 = 0x0010_0000;
/// Where the flash is mapped (XIP, cached).
const XIP: u32 = 0x1000_0000;
const PAGE: usize = 256;
const SECTOR: u32 = 4096;

pub type Files = FlatFs<XipFlash>;

/// The file system's part of the flash.
pub struct XipFlash;

fn region(offset: u32, len: u32) -> Result<u32, FsError> {
    match offset.checked_add(len) {
        Some(end) if end <= SIZE => Ok(BASE + offset),
        _ => Err(FsError::Io),
    }
}

impl Flash for XipFlash {
    fn size(&self) -> u32 {
        SIZE
    }

    fn read(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), FsError> {
        let at = region(offset, buf.len() as u32)?;
        // SAFETY: inside the file system's region of the mapped flash
        unsafe {
            core::ptr::copy_nonoverlapping((XIP + at) as *const u8, buf.as_mut_ptr(), buf.len())
        };
        Ok(())
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), FsError> {
        let mut at = region(offset, data.len() as u32)?;
        let mut rest = data;
        while !rest.is_empty() {
            // The page `at` is in: 0xFF but for this write's bytes
            let start = at as usize % PAGE;
            let n = (PAGE - start).min(rest.len());
            let mut page = [0xFFu8; PAGE];
            page[start..start + n].copy_from_slice(&rest[..n]);
            let page_addr = at - start as u32;
            // SAFETY: a page of the region, from a RAM buffer, with nothing
            // else running (the interrupts are off)
            cortex_m::interrupt::free(|_| unsafe {
                crate::flash::flash::flash_range_program(page_addr, &page, true)
            });
            at += n as u32;
            rest = &rest[n..];
        }
        Ok(())
    }

    fn erase(&mut self, offset: u32, len: u32) -> Result<(), FsError> {
        if !offset.is_multiple_of(SECTOR) || !len.is_multiple_of(SECTOR) {
            return Err(FsError::Io);
        }
        let at = region(offset, len)?;
        // A sector at a time (about 45 ms each): the interrupts are off for
        // one only, so USB isn't kept waiting for a whole slot
        for sector in (at..at + len).step_by(SECTOR as usize) {
            // SAFETY: a sector of the region, with nothing else running
            cortex_m::interrupt::free(|_| unsafe {
                crate::flash::flash::flash_range_erase(sector, SECTOR, true)
            });
        }
        Ok(())
    }
}

/// Mounts the file system, or `None` with a message on the console.
pub fn mount() -> Option<Files> {
    match FlatFs::mount(XipFlash) {
        Ok(files) => Some(files),
        Err(err) => {
            crate::usb::write_crlf("File system error: ");
            crate::usb::write_crlf(err.message());
            crate::usb::write_crlf("\n");
            None
        }
    }
}
