//! The console: UART1 on PA9 (TXD1) and PA8 (RXD1), 115200 8N1, as in
//! WCH's EVT examples (EXAM/UART1, `UART1_DefInit`), through a USB-serial
//! adapter. Received bytes go into a ring from the receive interrupt, which
//! also sets `ABORT` on Ctrl-C (so `while True: pass` stops); output waits
//! for room in the 8-byte TX FIFO.
//!
//! Registers: datasheet "UART" (R8_UART1_* at 0x40003400); the divisor is
//! WCH's `UART1_BaudRateCfg`: DL = (10 * Fsys / 8 / baud + 5) / 10, with the
//! pre-divisor DIV = 1 (62.4 MHz: DL 68, 114 706 baud, -0.4 %).

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use micropython_port::ABORT;

use crate::clock::{self, CPU_HZ, PFIC_IENR0};
use crate::gpio;

const BASE: usize = 0x4000_3400;
const MCR: usize = BASE;
const IER: usize = BASE + 0x01;
const FCR: usize = BASE + 0x02;
const LCR: usize = BASE + 0x03;
const IIR: usize = BASE + 0x04;
const LSR: usize = BASE + 0x05;
const RBR_THR: usize = BASE + 0x08;
const TFC: usize = BASE + 0x0B;
const DL: usize = BASE + 0x0C;
const DIV: usize = BASE + 0x0E;

const LSR_DATA_RDY: u8 = 0x01;
const LSR_TX_ALL_EMP: u8 = 0x40;
const UART1_IRQ: u32 = 27;
const TX_FIFO: u8 = 8;
pub const BAUD: u32 = 115_200;

fn r8(a: usize) -> u8 {
    // SAFETY: a UART1 register (the addresses above)
    unsafe { (a as *const u8).read_volatile() }
}
fn w8(a: usize, v: u8) {
    // SAFETY: as r8
    unsafe { (a as *mut u8).write_volatile(v) }
}

// ---- the receive ring (written by the interrupt, read by the REPL) ----

const RING: usize = 512;
struct Ring(UnsafeCell<[u8; RING]>);
// SAFETY: one producer (the interrupt) and one consumer (the main code),
// each owning its index; a byte is written before the head moves past it
unsafe impl Sync for Ring {}
static RX: Ring = Ring(UnsafeCell::new([0; RING]));
static HEAD: AtomicU16 = AtomicU16::new(0);
static TAIL: AtomicU16 = AtomicU16::new(0);
/// Bytes dropped because the ring was full (lscpu "Console bytes lost").
static LOST: AtomicU32 = AtomicU32::new(0);

pub fn init() {
    // PA9: output, high (idle); PA8: input with its pull-up (as the example)
    gpio::console_pins();
    let dl = ((10 * CPU_HZ / 8 / BAUD) + 5) / 10;
    // SAFETY: R16_UART1_DL
    unsafe { (DL as *mut u16).write_volatile(dl as u16) };
    // FIFO on and cleared, trigger at 1 byte (FCR bits 6-7 = 0)
    w8(FCR, 0x01 | 0x02 | 0x04);
    w8(LCR, 0x03); // 8 bits, no parity, 1 stop
    w8(IER, 0x40 | 0x01); // TXD pin on, receive-data interrupt
    w8(DIV, 1);
    w8(MCR, r8(MCR) | 0x08); // the interrupt output (RB_MCR_INT_OE)
                             // SAFETY: PFIC_IENR0: a write sets only UART1's bit
    unsafe { PFIC_IENR0.write_volatile(1 << UART1_IRQ) };
}

/// UART1's interrupt: every received byte into the ring.
#[no_mangle]
extern "C" fn ch585_uart1_irq() {
    // IIR's low nibble: 0x04 data, 0x0C FIFO timeout, 0x06 line status
    // (read LSR to clear it), 0x01 none pending
    for _ in 0..64 {
        let iir = r8(IIR) & 0x0F;
        if iir & 0x01 != 0 {
            break;
        }
        if iir == 0x06 {
            let _ = r8(LSR);
        }
        while r8(LSR) & LSR_DATA_RDY != 0 {
            let b = r8(RBR_THR);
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
    }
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

/// Drops received bytes up to and including `byte`.
pub fn discard_through(byte: u8) {
    while let Some(b) = read_byte() {
        if b == byte {
            break;
        }
    }
}

pub fn lost() -> u32 {
    LOST.load(Ordering::Relaxed)
}

fn put(b: u8) {
    // R8_UART1_TFC: the TX FIFO's count
    while r8(TFC) >= TX_FIFO {}
    w8(RBR_THR, b);
}

pub fn write_raw(s: &str) {
    for &b in s.as_bytes() {
        put(b);
    }
}

/// Script output: `\n` as `\r\n`.
pub fn write_crlf(s: &str) {
    for &b in s.as_bytes() {
        if b == b'\n' {
            put(b'\r');
        }
        put(b);
    }
}

/// Waits until everything has left (before a reset), at most `ms`.
pub fn flush(ms: u64) {
    let until = clock::now_ms() + ms;
    while r8(LSR) & LSR_TX_ALL_EMP == 0 && clock::now_ms() < until {}
}
