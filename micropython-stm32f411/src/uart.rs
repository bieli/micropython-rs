//! The console on USART1 (the `uart-console` feature): PA9 (TX) and PA10
//! (RX), AF7, 115200 8N1, through a 3.3 V USB-serial adapter; what
//! tools/emulate.py talks to. RM0383's USART: SR (RXNE bit 5, TXE bit 7, TC
//! bit 6), DR, BRR, CR1 (UE 13, TE 3, RE 2, RXNEIE 5); at 0x40011000 on
//! APB2 (96 MHz: BRR = 833, 115 246 baud). Received bytes go into a ring
//! from its interrupt (USART1, 37), which also sets `ABORT` on Ctrl-C.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};

use micropython_port::ABORT;
use stm32f4xx_hal::pac::{self, interrupt};

use crate::clock::{self, CPU_HZ};
use crate::gpio;

const BASE: usize = 0x4001_1000;
const SR: usize = BASE;
const DR: usize = BASE + 0x04;
const BRR: usize = BASE + 0x08;
const CR1: usize = BASE + 0x0C;
/// RCC_APB2ENR (RCC 0x40023800 + 0x44): USART1EN is bit 4.
const RCC_APB2ENR: *mut u32 = 0x4002_3844 as *mut u32;
pub const BAUD: u32 = 115_200;

fn r(a: usize) -> u32 {
    // SAFETY: a USART1 register (the addresses above)
    unsafe { (a as *const u32).read_volatile() }
}
fn w(a: usize, v: u32) {
    // SAFETY: as r
    unsafe { (a as *mut u32).write_volatile(v) }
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

pub fn init() {
    // SAFETY: RCC_APB2ENR, read-modify-write of USART1EN, read back
    unsafe {
        RCC_APB2ENR.write_volatile(RCC_APB2ENR.read_volatile() | 1 << 4);
        let _ = RCC_APB2ENR.read_volatile();
    }
    let _ = gpio::alternate(9, 7, 0);
    let _ = gpio::alternate(10, 7, 1);
    w(CR1, 0);
    w(BRR, (CPU_HZ + BAUD / 2) / BAUD);
    w(CR1, 1 << 13 | 1 << 3 | 1 << 2 | 1 << 5);
    // SAFETY: the handler and the ring are ready
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::USART1) };
}

#[interrupt]
fn USART1() {
    // RXNE; an overrun (ORE, bit 3) is cleared by reading SR then DR too
    while r(SR) & (1 << 5 | 1 << 3) != 0 {
        let b = r(DR) as u8;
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

pub fn dropped() -> usize {
    LOST.load(Ordering::Relaxed) as usize
}

fn put(b: u8) {
    while r(SR) & 1 << 7 == 0 {}
    w(DR, b as u32);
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
    while r(SR) & 1 << 6 == 0 && clock::now_ms() < until {}
}
