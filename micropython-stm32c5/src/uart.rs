//! The console: USART1 on D6 (PA9, TX) and D7 (PA10, RX), AF7, 115200
//! 8N1, through a 3.3 V USB-serial adapter. (The XIAO's USB-C goes to the
//! chip's USB, whose CDC console is a later step.) Received bytes go into
//! a ring from the receive interrupt (USART1 is IRQ 51), which also sets
//! `ABORT` on Ctrl-C; output waits for TXE.
//!
//! Registers: ST's USART_TypeDef (CR1 0x00, BRR 0x0C, ISR 0x1C, ICR 0x20,
//! RDR 0x24, TDR 0x28); USART1 at APB2 + 0x3800 = 0x40013800, its kernel
//! clock PCLK2 (CCIPR1.USART1SEL = 0 after reset) = 48 MHz: BRR = 417
//! (115 108 baud, -0.08 %).

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use micropython_port::ABORT;

use crate::clock::{self, CPU_HZ};
use crate::gpio;

const BASE: usize = 0x4001_3800;
const CR1: usize = BASE;
const BRR: usize = BASE + 0x0C;
const ISR: usize = BASE + 0x1C;
const ICR: usize = BASE + 0x20;
const RDR: usize = BASE + 0x24;
const TDR: usize = BASE + 0x28;

/// RCC_APB2ENR (RCC 0x44020C00 + 0xA4): USART1EN is bit 14.
const RCC_APB2ENR: *mut u32 = 0x4402_0CA4 as *mut u32;
pub const IRQ: u16 = 51;
pub const BAUD: u32 = 115_200;

const ISR_RXNE: u32 = 1 << 5;
const ISR_TXE: u32 = 1 << 7;
const ISR_TC: u32 = 1 << 6;
const ISR_ORE: u32 = 1 << 3;
const ISR_FE: u32 = 1 << 1;
const ISR_NE: u32 = 1 << 2;

fn r(a: usize) -> u32 {
    // SAFETY: a USART1 register (the addresses above)
    unsafe { (a as *const u32).read_volatile() }
}
fn w(a: usize, v: u32) {
    // SAFETY: as r
    unsafe { (a as *mut u32).write_volatile(v) }
}

// ---- the receive ring (written by the interrupt, read by the REPL) ----

const RING: usize = 1024;
struct Ring(UnsafeCell<[u8; RING]>);
// SAFETY: one producer (the interrupt) and one consumer (the main code),
// each owning its index; a byte is written before the head moves past it
unsafe impl Sync for Ring {}
static RX: Ring = Ring(UnsafeCell::new([0; RING]));
static HEAD: AtomicU16 = AtomicU16::new(0);
static TAIL: AtomicU16 = AtomicU16::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);

pub fn init() {
    // SAFETY: RCC_APB2ENR, read-modify-write of USART1EN; read back (the
    // clock needs two cycles before the registers answer)
    unsafe {
        RCC_APB2ENR.write_volatile(RCC_APB2ENR.read_volatile() | 1 << 14);
        let _ = RCC_APB2ENR.read_volatile();
    }
    // PA9 TX, PA10 RX (with its pull-up: an unplugged adapter reads idle)
    let _ = gpio::alternate(9, 7, 0);
    let _ = gpio::alternate(10, 7, 1);
    w(CR1, 0);
    w(BRR, (CPU_HZ + BAUD / 2) / BAUD);
    // UE, RE, TE, RXNEIE (8 data bits, no parity, 1 stop: the reset values)
    w(CR1, 1 | 1 << 2 | 1 << 3 | 1 << 5);
    // SAFETY: enabling USART1's interrupt; its handler and the ring are ready
    unsafe { cortex_m::peripheral::NVIC::unmask(crate::Irq(IRQ)) };
}

/// USART1's interrupt: every received byte into the ring.
pub fn irq() {
    loop {
        let isr = r(ISR);
        if isr & (ISR_ORE | ISR_FE | ISR_NE) != 0 {
            // Overrun, framing, noise: cleared (ICR), the byte kept if any
            w(ICR, ISR_ORE | ISR_FE | ISR_NE);
        }
        if isr & ISR_RXNE == 0 {
            break;
        }
        let b = r(RDR) as u8;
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

pub fn lost() -> u32 {
    LOST.load(Ordering::Relaxed)
}

fn put(b: u8) {
    while r(ISR) & ISR_TXE == 0 {}
    w(TDR, b as u32);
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
    while r(ISR) & ISR_TC == 0 && clock::now_ms() < until {}
}
