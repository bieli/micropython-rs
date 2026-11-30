//! The console: the chip's USB (CDC-ACM, `usb.rs`), or UART0 on D6/D7
//! with the `uart-console` feature (`uart.rs`), behind one set of names.

#[cfg(not(feature = "uart-console"))]
pub use crate::usb::{discard_through, dropped, flush, read_byte, write_crlf, write_raw};

#[cfg(feature = "uart-console")]
pub use crate::uart::{discard_through, flush, read_byte, write_crlf, write_raw};

#[cfg(feature = "uart-console")]
pub fn dropped() -> usize {
    crate::uart::dropped() as usize
}

/// The console's name in lscpu.
pub const NAME: &str = if cfg!(feature = "uart-console") {
    "UART0: D6 (GP0) TX, D7 (GP1) RX, 115200 8N1"
} else {
    "USB CDC-ACM (2e8a:000a)"
};
