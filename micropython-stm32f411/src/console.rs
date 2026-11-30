//! The console: the chip's USB (CDC-ACM, `usb.rs`), or USART1 on PA9/PA10
//! with the `uart-console` feature (`uart.rs`), behind one set of names.

#[cfg(not(feature = "uart-console"))]
pub use crate::usb::{discard_through, dropped, flush, read_byte, write_crlf, write_raw};

#[cfg(feature = "uart-console")]
pub use crate::uart::{discard_through, dropped, flush, read_byte, write_crlf, write_raw};

/// The console's name in lscpu.
pub const NAME: &str = if cfg!(feature = "uart-console") {
    "USART1: PA9 TX, PA10 RX, 115200 8N1"
} else {
    "USB CDC-ACM (0483:5740)"
};
