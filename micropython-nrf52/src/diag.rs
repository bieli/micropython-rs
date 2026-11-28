//! A flight recorder for a board without a debug probe: short text marks
//! appended to a 4 KB page of this firmware's own flash, which the UF2
//! file leaves erased. The bootloader's drive reads the flash back
//! (CURRENT.UF2 covers 0x1000-0xAD000), so `tools/diag.py` shows the marks
//! of the boots since the last flash even when USB never came up.
//!
//! Flash bits only go from 1 to 0 without an erase: each mark is appended
//! after the last (ASCII text, so no written word is all ones); when the
//! page is full, later marks are dropped. `make flash` starts a fresh page.

use nrf52840_pac as pac;

const WORDS: usize = 1024;

#[repr(C, align(4096))]
pub struct Page([u32; WORDS]);

/// The page (erased: all ones). `#[used]`: kept although only its address
/// is read; reads go through volatile pointers, never the constant.
#[used]
#[no_mangle]
#[link_section = ".rodata.diag"]
pub static DIAG_PAGE: Page = Page([0xFFFF_FFFF; WORDS]);

fn base() -> *mut u32 {
    core::ptr::addr_of!(DIAG_PAGE) as *mut u32
}

/// Writes one word of flash (an erased one).
fn write_word(at: *mut u32, value: u32) {
    // SAFETY: NVMC's write enable around a word write to our diag page,
    // waiting until the NVMC is ready (the CPU stalls on flash meanwhile)
    unsafe {
        let nvmc = &*pac::NVMC::ptr();
        nvmc.config.write(|w| w.bits(1));
        while nvmc.ready.read().bits() & 1 == 0 {}
        at.write_volatile(value);
        while nvmc.ready.read().bits() & 1 == 0 {}
        nvmc.config.write(|w| w.bits(0));
    }
}

/// Appends `text` and a newline (padded with spaces to whole words).
pub fn mark(text: &str) {
    // The first erased word
    let mut i = 0;
    // SAFETY: reads within the page
    while i < WORDS && unsafe { base().add(i).read_volatile() } != 0xFFFF_FFFF {
        i += 1;
    }
    let bytes = text.as_bytes();
    let n = (bytes.len() + 1).div_ceil(4);
    if i + n > WORDS {
        return;
    }
    for w in 0..n {
        let mut word = [b' '; 4];
        for (k, slot) in word.iter_mut().enumerate() {
            let at = w * 4 + k;
            if at < bytes.len() {
                *slot = bytes[at] & 0x7F;
            } else if at == bytes.len() {
                *slot = b'\n';
            }
        }
        // SAFETY: within the page (checked above)
        write_word(unsafe { base().add(i + w) }, u32::from_le_bytes(word));
    }
}

/// Appends formatted text (up to 120 bytes).
pub fn mark_fmt(args: core::fmt::Arguments<'_>) {
    struct Buf {
        b: [u8; 120],
        n: usize,
    }
    impl core::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &c in s.as_bytes() {
                if self.n < self.b.len() {
                    self.b[self.n] = c;
                    self.n += 1;
                }
            }
            Ok(())
        }
    }
    let mut buf = Buf { b: [0; 120], n: 0 };
    let _ = core::fmt::Write::write_fmt(&mut buf, args);
    if let Ok(text) = core::str::from_utf8(&buf.b[..buf.n]) {
        mark(text);
    }
}
