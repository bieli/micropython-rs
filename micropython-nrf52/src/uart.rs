//! A serial port on any two pins: the chip's UART0 (the one without DMA),
//! 8 data bits, no parity, 1 stop bit, 1200 baud to 1 Mbaud. The same
//! functions as the ESP32 (`uart_init`, `uart_write`, `uart_read`,
//! `uart_any`), so the frozen `machine.UART` runs unchanged.
//!
//! Received bytes go into a 1 KB ring from the UART's interrupt (its own
//! buffer holds 6), so a script busy elsewhere loses nothing until the ring
//! is full; the bytes beyond are dropped. Sending waits for each
//! byte (TXDRDY).

use core::cell::RefCell;

use cortex_m::interrupt::Mutex;
use micropython_rs::Error;
use nrf52840_pac as pac;
use pac::interrupt;

use crate::gpio::PinId;

const RING: usize = 1024;

struct Ring {
    buf: [u8; RING],
    head: usize,
    len: usize,
}

static RX: Mutex<RefCell<Ring>> = Mutex::new(RefCell::new(Ring {
    buf: [0; RING],
    head: 0,
    len: 0,
}));

fn uart() -> &'static pac::uart0::RegisterBlock {
    // SAFETY: only this module uses UART0 (and its interrupt)
    unsafe { &*pac::UART0::ptr() }
}

/// PSEL's value for a pin: the pin (bits 0-4) and its port (bit 5).
fn psel(id: PinId) -> u32 {
    id.pin as u32 | (id.port as u32) << 5
}

/// BAUDRATE: baud * 2^32 / 16 MHz, rounded to a multiple of 0x1000 as
/// Nordic's own values are (115200 gives 0x01D7E000).
fn baud_reg(baud: u32) -> u32 {
    let exact = (baud as u64 * (1 << 32) + 8_000_000) / 16_000_000;
    ((exact + 0x800) & !0xFFF) as u32
}

/// Starts the UART on these pins (stopping it first if it ran). `tx` and
/// `rx` may be the same pin: a loopback, what's sent comes back.
pub fn init(tx: PinId, rx: PinId, baud: i64) -> Result<(), Error> {
    let baud = u32::try_from(baud)
        .ok()
        .filter(|b| (1200..=1_000_000).contains(b))
        .ok_or(Error::ValueError)?;
    stop();
    let u = uart();
    // TX idles high: an output, high, before the UART takes it; RX an
    // input with a pull-up (a loose wire reads idle, not noise). The
    // input buffer stays connected for TX, so one pin can be both
    crate::gpio::write(tx, true);
    let _ = crate::gpio::pin_mode(rx.port as i64 * 32 + rx.pin as i64, crate::gpio::IN_PULLUP);
    let _ = crate::gpio::pin_mode(tx.port as i64 * 32 + tx.pin as i64, crate::gpio::OUT);
    // SAFETY: UART0's registers while it's disabled; its interrupt is off
    unsafe {
        u.psel.txd.write(|w| w.bits(psel(tx)));
        u.psel.rxd.write(|w| w.bits(psel(rx)));
        u.psel.rts.write(|w| w.bits(1 << 31));
        u.psel.cts.write(|w| w.bits(1 << 31));
        u.baudrate.write(|w| w.bits(baud_reg(baud)));
        u.config.write(|w| w.bits(0));
        u.events_rxdrdy.write(|w| w.bits(0));
        u.events_txdrdy.write(|w| w.bits(0));
        u.events_error.write(|w| w.bits(0));
        u.errorsrc.write(|w| w.bits(0xF));
        // ENABLE = 4: the UART (8 is the UARTE, with DMA)
        u.enable.write(|w| w.bits(4));
        u.tasks_startrx.write(|w| w.bits(1));
        u.tasks_starttx.write(|w| w.bits(1));
        // RXDRDY (bit 2) and ERROR (bit 9) interrupt
        u.intenset.write(|w| w.bits(1 << 2 | 1 << 9));
    }
    cortex_m::interrupt::free(|cs| {
        let mut r = RX.borrow(cs).borrow_mut();
        r.head = 0;
        r.len = 0;
    });
    // SAFETY: the handler below only touches the ring (in a critical
    // section) and UART0's events
    unsafe {
        let mut nvic = cortex_m::Peripherals::steal().NVIC;
        nvic.set_priority(pac::Interrupt::UARTE0_UART0, 0x40);
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::UARTE0_UART0);
    }
    Ok(())
}

pub fn running() -> bool {
    uart().enable.read().bits() == 4
}

/// Stops the UART and gives its pins back (a soft reset does this too).
pub fn stop() {
    if !running() {
        return;
    }
    cortex_m::peripheral::NVIC::mask(pac::Interrupt::UARTE0_UART0);
    let u = uart();
    let (tx, rx) = (u.psel.txd.read().bits(), u.psel.rxd.read().bits());
    // SAFETY: UART0's registers; its interrupt is masked
    unsafe {
        u.intenclr.write(|w| w.bits(u32::MAX));
        u.tasks_stoprx.write(|w| w.bits(1));
        u.tasks_stoptx.write(|w| w.bits(1));
        u.enable.write(|w| w.bits(0));
        u.psel.txd.write(|w| w.bits(1 << 31));
        u.psel.rxd.write(|w| w.bits(1 << 31));
    }
    for p in [tx, rx] {
        if let Ok(id) = PinId::new(((p >> 5) & 1) as i64 * 32 + (p & 31) as i64) {
            crate::gpio::release(id);
        }
    }
}

/// Sends `data`, a byte at a time.
pub fn write(data: &[u8]) -> Result<usize, Error> {
    if !running() {
        return Err(Error::IoError);
    }
    let u = uart();
    for &b in data {
        // SAFETY: UART0's TXD and its event
        unsafe { u.txd.write(|w| w.bits(b as u32)) };
        // A byte takes 10 bit times: 9 ms at 1200 baud; a stuck UART
        // gives up after 50 ms
        let start = crate::clock::now_us();
        while u.events_txdrdy.read().bits() == 0 {
            if crate::clock::now_us() - start > 50_000 {
                return Err(Error::IoError);
            }
        }
        // SAFETY: clearing the event
        unsafe { u.events_txdrdy.write(|w| w.bits(0)) };
    }
    Ok(data.len())
}

/// Received bytes waiting.
pub fn any() -> usize {
    cortex_m::interrupt::free(|cs| RX.borrow(cs).borrow().len)
}

/// Takes up to `out.len()` received bytes.
pub fn read(out: &mut [u8]) -> usize {
    cortex_m::interrupt::free(|cs| {
        let mut r = RX.borrow(cs).borrow_mut();
        let n = r.len.min(out.len());
        for (i, slot) in out[..n].iter_mut().enumerate() {
            *slot = r.buf[(r.head + i) % RING];
        }
        r.head = (r.head + n) % RING;
        r.len -= n;
        n
    })
}

#[interrupt]
fn UARTE0_UART0() {
    let u = uart();
    if u.events_error.read().bits() != 0 {
        // SAFETY: clearing the event and the error bits (written as 1s)
        unsafe {
            u.events_error.write(|w| w.bits(0));
            let e = u.errorsrc.read().bits();
            u.errorsrc.write(|w| w.bits(e));
        }
    }
    while u.events_rxdrdy.read().bits() != 0 {
        // SAFETY: clearing the event before RXD is read (as the manual says)
        unsafe { u.events_rxdrdy.write(|w| w.bits(0)) };
        let b = u.rxd.read().bits() as u8;
        cortex_m::interrupt::free(|cs| {
            let mut r = RX.borrow(cs).borrow_mut();
            if r.len < RING {
                let at = (r.head + r.len) % RING;
                r.buf[at] = b;
                r.len += 1;
            }
        });
    }
}
