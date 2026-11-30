//! The console on UART0 (the `uart-console` feature): D6 (GP0, TX) and D7
//! (GP1, RX), 115200 8N1, through a 3.3 V USB-serial adapter; for a board
//! whose USB doesn't come up, and what tools/emulate.py talks to. A PL011
//! (rp235x-pac's UART0), clk_peri = clk_sys = 150 MHz: IBRD 81, FBRD 24
//! (115 207 baud). Received bytes go into a ring from its receive and
//! timeout interrupts (UART0_IRQ, 33), which also set `ABORT` on Ctrl-C.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use micropython_port::ABORT;
use rp235x_hal::pac::{self, interrupt};

use crate::clock;
use crate::gpio::{self, PinId};

pub const BAUD: u32 = 115_200;
pub const PERI_HZ: u32 = 150_000_000;

fn uart() -> &'static pac::uart0::RegisterBlock {
    // SAFETY: UART0 is this module's alone
    unsafe { &*pac::UART0::ptr() }
}

const RING: usize = 1024;
struct Ring(UnsafeCell<[u8; RING]>);
// SAFETY: one producer (the interrupt) and one consumer (the main code),
// each owning its index; a byte is written before the head moves past it
unsafe impl Sync for Ring {}
static RX: Ring = Ring(UnsafeCell::new([0; RING]));
static HEAD: AtomicU16 = AtomicU16::new(0);
static TAIL: AtomicU16 = AtomicU16::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);

/// UART0 out of reset, its pins, 115200 8N1, the receive interrupts.
pub fn init(resets: &mut pac::RESETS) {
    resets.reset().modify(|_, w| w.uart0().clear_bit());
    while resets.reset_done().read().uart0().bit_is_clear() {}
    // Divider: 64 * clk / (16 * baud), rounded: integer and 6-bit fraction
    let div = (8 * PERI_HZ / BAUD).div_ceil(2);
    let u = uart();
    // SAFETY: the divisor fields take any value up to their width
    u.uartibrd()
        .write(|w| unsafe { w.baud_divint().bits((div >> 6) as u16) });
    u.uartfbrd()
        .write(|w| unsafe { w.baud_divfrac().bits((div & 0x3F) as u8) });
    // 8 bits, FIFOs on (the LCR_H write latches the divisor)
    u.uartlcr_h()
        .write(|w| unsafe { w.wlen().bits(3) }.fen().set_bit());
    u.uartimsc().write(|w| w.rxim().set_bit().rtim().set_bit());
    u.uartcr()
        .write(|w| w.uarten().set_bit().txe().set_bit().rxe().set_bit());
    gpio::function(PinId::any(0).unwrap(), 2, 0);
    gpio::function(PinId::any(1).unwrap(), 2, 1);
    // SAFETY: the handler and the ring are ready
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::UART0_IRQ) };
}

#[interrupt]
fn UART0_IRQ() {
    let u = uart();
    while u.uartfr().read().rxfe().bit_is_clear() {
        let b = u.uartdr().read().data().bits();
        if b == 0x03 {
            ABORT.store(true, Ordering::Relaxed);
        }
        let head = HEAD.load(Ordering::Relaxed);
        let next = (head + 1) % RING as u16;
        if next == TAIL.load(Ordering::Acquire) {
            LOST.store(LOST.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            continue;
        }
        // SAFETY: slot `head` isn't the consumer's until HEAD moves
        unsafe { (*RX.0.get())[head as usize] = b };
        HEAD.store(next, Ordering::Release);
    }
    // Receive and receive-timeout interrupts cleared (the FIFO is empty)
    u.uarticr()
        .write(|w| w.rxic().clear_bit_by_one().rtic().clear_bit_by_one());
}

pub fn read_byte() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: slot `tail` was written before HEAD moved past it
    let b = unsafe { (*RX.0.get())[tail as usize] };
    TAIL.store((tail + 1) % RING as u16, Ordering::Release);
    Some(b)
}

pub fn discard_through(byte: u8) {
    while let Some(b) = read_byte() {
        if b == byte {
            break;
        }
    }
}

pub fn dropped() -> u32 {
    LOST.load(Ordering::Relaxed)
}

fn put(b: u8) {
    let u = uart();
    while u.uartfr().read().txff().bit_is_set() {}
    // SAFETY: DATA takes any byte
    u.uartdr().write(|w| unsafe { w.data().bits(b) });
}

pub fn write_raw(s: &str) {
    for &b in s.as_bytes() {
        put(b);
    }
}

pub fn write_crlf(s: &str) {
    for &b in s.as_bytes() {
        if b == b'\n' {
            put(b'\r');
        }
        put(b);
    }
}

pub fn flush(ms: u32) {
    let until = clock::now_ms() + ms as u64;
    while uart().uartfr().read().busy().bit_is_set() && clock::now_ms() < until {}
}
