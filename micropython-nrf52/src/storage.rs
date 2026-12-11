//! Files in the chip's flash: the core library's flat file system
//! (`micropython_rs::flatfs`, as on the other boards) between this firmware
//! and the bootloader (0xA6000-0xF4000, memory/memory.x): 9 files of up to
//! 32 KB. A UF2 file doesn't cover it, so the files stay over `make flash`.
//!
//! Reads are plain loads (the flash is memory-mapped). Erases and writes go
//! through the NVMC, a 4 KB page or a 32-bit word at a time; the CPU stalls
//! while it works (it runs from this flash), about 85 ms for an erase, so
//! interrupts wait too (a Bluetooth scan pauses meanwhile). A word may be written twice between erases (the
//! nRF52840's limit, which the file system keeps to: its header words are
//! written once, and once more to mark a file deleted); bits only go from 1
//! to 0, so bytes a write doesn't cover are written as 0xFF.

use micropython_rs::flatfs::{Flash, FlatFs, FsError};
use nrf52840_pac as pac;

/// The region: its address, its size.
const BASE: u32 = 0x000A_6000;
const SIZE: u32 = 0x000F_4000 - BASE;
const PAGE: u32 = 4096;

pub type Files = FlatFs<NvmcFlash>;

/// The file system's part of the flash.
pub struct NvmcFlash;

fn region(offset: u32, len: u32) -> Result<u32, FsError> {
    match offset.checked_add(len) {
        Some(end) if end <= SIZE => Ok(BASE + offset),
        _ => Err(FsError::Io),
    }
}

/// NVMC.CONFIG: 0 read only, 1 write, 2 erase.
fn nvmc_mode(mode: u32) {
    // SAFETY: NVMC's CONFIG, waiting until it's ready before a change
    unsafe {
        let nvmc = &*pac::NVMC::ptr();
        while nvmc.ready.read().bits() & 1 == 0 {}
        nvmc.config.write(|w| w.bits(mode));
    }
}

fn nvmc_wait() {
    // SAFETY: a read of NVMC.READY
    unsafe { while (*pac::NVMC::ptr()).ready.read().bits() & 1 == 0 {} }
}

impl Flash for NvmcFlash {
    fn size(&self) -> u32 {
        SIZE
    }

    fn read(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), FsError> {
        let at = region(offset, buf.len() as u32)?;
        // SAFETY: inside the file system's region of the mapped flash
        unsafe { core::ptr::copy_nonoverlapping(at as *const u8, buf.as_mut_ptr(), buf.len()) };
        Ok(())
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), FsError> {
        let start = region(offset, data.len() as u32)?;
        let end = start + data.len() as u32;
        nvmc_mode(1);
        // Whole words: 0xFF but for this write's bytes in them
        let mut word_at = start & !3;
        while word_at < end {
            let mut word = [0xFFu8; 4];
            for (k, b) in word.iter_mut().enumerate() {
                let at = word_at + k as u32;
                if at >= start && at < end {
                    *b = data[(at - start) as usize];
                }
            }
            let value = u32::from_le_bytes(word);
            // (all ones changes nothing: not a write, which counts)
            if value != u32::MAX {
                // SAFETY: an aligned word of the region, in write mode
                unsafe { (word_at as *mut u32).write_volatile(value) };
                nvmc_wait();
            }
            word_at += 4;
        }
        nvmc_mode(0);
        Ok(())
    }

    fn erase(&mut self, offset: u32, len: u32) -> Result<(), FsError> {
        if !offset.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
            return Err(FsError::Io);
        }
        let at = region(offset, len)?;
        for page in (at..at + len).step_by(PAGE as usize) {
            // Already erased (a slot used once): no need, and no wear
            // SAFETY: reads within the region
            let blank = (page..page + PAGE)
                .step_by(4)
                .all(|a| unsafe { (a as *const u32).read_volatile() } == u32::MAX);
            if blank {
                continue;
            }
            // (a scan pauses: interrupts can't run meanwhile)
            crate::ble::quiet(|| {
                nvmc_mode(2);
                // SAFETY: NVMC.ERASEPAGE with a page of the region, in erase mode
                unsafe { (*pac::NVMC::ptr()).erasepage().write(|w| w.bits(page)) };
                nvmc_wait();
                nvmc_mode(0);
            });
        }
        Ok(())
    }
}

/// UICR.NRFFW[0]: where the bootloader starts (the MBR reads it too).
const UICR_BOOTLOADER_ADDR: u32 = 0x1000_1014;

/// Mounts the file system, or `None` with a message on the console. Not if
/// the bootloader (its address from the UICR) starts inside the region: a
/// board laid out otherwise than memory/memory.x says.
pub fn mount() -> Option<Files> {
    // SAFETY: a read of a UICR word
    let bootloader = unsafe { (UICR_BOOTLOADER_ADDR as *const u32).read_volatile() };
    if bootloader < BASE + SIZE {
        crate::diag::mark_fmt(format_args!("files: bootloader at {:#x}: none", bootloader));
        crate::usb::write_crlf("No files: the bootloader is where they'd go\n");
        return None;
    }
    match FlatFs::mount(NvmcFlash) {
        Ok(files) => Some(files),
        Err(err) => {
            crate::usb::write_crlf("File system error: ");
            crate::usb::write_crlf(err.message());
            crate::usb::write_crlf("\n");
            None
        }
    }
}
