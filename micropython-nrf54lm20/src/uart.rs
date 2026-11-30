//! The console: UARTE20 on P1.11 (TX) and P1.10 (RX), 115200 8N1 (Zephyr's
//! xiao_nrf54lm20a console), which the board's SAMD11 bridges to the
//! USB-C port as a CDC-ACM serial port (it's also the CMSIS-DAP probe).
//!
//! The nRF54's UARTE moves bytes by EasyDMA only. Receiving: one-byte
//! transfers into two buffers in turn, restarted by the DMA.RX.END ->
//! DMA.RX.START shortcut; at each DMA.RX.READY (a transfer started, its
//! pointer latched) the interrupt points the next one at the other buffer,
//! at each DMA.RX.END it takes the byte (Nordic's double buffering, as
//! nrfx does). Ctrl-C sets `ABORT`. Sending: blocking transfers from a RAM
//! buffer (EasyDMA can't read the RRAM).

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU16, AtomicU32, AtomicUsize, Ordering};

use micropython_port::ABORT;
use nrf_pac as pac;
use pac::interrupt;
use pac::uarte::vals;

use crate::clock;
use crate::gpio;

const U: pac::uarte::Uarte = pac::UARTE20_S;

struct Shared<T>(UnsafeCell<T>);
// SAFETY: the RX buffers belong to the DMA and the interrupt, the TX buffer
// to the main code (one core)
unsafe impl<T> Sync for Shared<T> {}

static RX_BUF: Shared<[u8; 2]> = Shared(UnsafeCell::new([0; 2]));
/// The buffer the DMA is filling now (0 or 1).
static FILLING: AtomicUsize = AtomicUsize::new(0);
static TX_BUF: Shared<[u8; 64]> = Shared(UnsafeCell::new([0; 64]));

const RING: usize = 1024;
static RING_BUF: Shared<[u8; RING]> = Shared(UnsafeCell::new([0; RING]));
static HEAD: AtomicU16 = AtomicU16::new(0);
static TAIL: AtomicU16 = AtomicU16::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);

fn rx_ptr(i: usize) -> u32 {
    // SAFETY: only the address is taken
    unsafe { (RX_BUF.0.get() as *mut u8).add(i) as u32 }
}

pub fn init() {
    let _ = gpio::output(gpio::TX, true);
    let _ = gpio::input_pullup(gpio::RX);
    U.enable().write(|w| w.set_enable(vals::Enable::Disabled));
    U.psel().txd().write(|w| {
        w.set_port(1);
        w.set_pin(11);
        w.set_connect(pac::shared::vals::Connect::Connected);
    });
    U.psel().rxd().write(|w| {
        w.set_port(1);
        w.set_pin(10);
        w.set_connect(pac::shared::vals::Connect::Connected);
    });
    U.baudrate()
        .write(|w| w.set_baudrate(vals::Baudrate::Baud115200));
    U.config().write(|_| {}); // 8N1, no flow control
    U.enable().write(|w| w.set_enable(vals::Enable::Enabled));
    // Receiving: buffer 0 first; the shortcut restarts each transfer
    U.dma().rx().ptr().write_value(rx_ptr(0));
    U.dma().rx().maxcnt().write(|w| w.set_maxcnt(1));
    U.shorts().write(|w| w.set_dma_rx_end_dma_rx_start(true));
    U.events_dma().rx().end().write_value(0);
    U.events_dma().rx().ready().write_value(0);
    U.intenset().write(|w| {
        w.set_dmarxend(true);
        w.set_dmarxready(true);
    });
    FILLING.store(0, Ordering::Relaxed);
    U.tasks_dma().rx().start().write_value(1);
    // SAFETY: the handler and its buffers are ready
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::SERIAL20) };
}

fn push(b: u8) {
    if b == 0x03 {
        ABORT.store(true, Ordering::Relaxed);
    }
    let head = HEAD.load(Ordering::Relaxed);
    let next = (head + 1) % RING as u16;
    if next == TAIL.load(Ordering::Acquire) {
        LOST.store(LOST.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        return;
    }
    // SAFETY: slot `head` isn't the consumer's until HEAD moves
    unsafe { (*RING_BUF.0.get())[head as usize] = b };
    HEAD.store(next, Ordering::Release);
}

#[interrupt]
fn SERIAL20() {
    // END first: the byte of the transfer that ended, then the next one
    // (already started by the shortcut) fills the other buffer
    if U.events_dma().rx().end().read() != 0 {
        U.events_dma().rx().end().write_value(0);
        let i = FILLING.load(Ordering::Relaxed);
        // SAFETY: the DMA has finished with buffer `i`
        let b = unsafe { (*RX_BUF.0.get())[i] };
        FILLING.store(i ^ 1, Ordering::Relaxed);
        push(b);
    }
    // READY: a transfer started with the latched pointer: point the next at
    // the buffer it isn't using
    if U.events_dma().rx().ready().read() != 0 {
        U.events_dma().rx().ready().write_value(0);
        let i = FILLING.load(Ordering::Relaxed);
        U.dma().rx().ptr().write_value(rx_ptr(i ^ 1));
    }
}

pub fn read_byte() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: slot `tail` was written before HEAD moved past it
    let b = unsafe { (*RING_BUF.0.get())[tail as usize] };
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

/// Sends `bytes` (at most 64) by EasyDMA and waits for it.
fn send(bytes: &[u8]) {
    // SAFETY: the TX buffer is the main code's; the DMA reads it only while
    // this waits
    let buf = unsafe { &mut *TX_BUF.0.get() };
    let n = bytes.len().min(buf.len());
    buf[..n].copy_from_slice(&bytes[..n]);
    U.events_dma().tx().end().write_value(0);
    U.dma().tx().ptr().write_value(buf.as_ptr() as u32);
    U.dma().tx().maxcnt().write(|w| w.set_maxcnt(n as u16));
    U.tasks_dma().tx().start().write_value(1);
    let start = clock::now_us();
    while U.events_dma().tx().end().read() == 0 && clock::now_us() - start < 100_000 {}
}

pub fn write_raw(s: &str) {
    for chunk in s.as_bytes().chunks(64) {
        send(chunk);
    }
}

/// Script output: `\n` as `\r\n`, in chunks of up to 64 bytes.
pub fn write_crlf(s: &str) {
    let mut out = [0u8; 64];
    let mut n = 0;
    for &b in s.as_bytes() {
        if n + 2 > out.len() {
            send(&out[..n]);
            n = 0;
        }
        if b == b'\n' {
            out[n] = b'\r';
            n += 1;
        }
        out[n] = b;
        n += 1;
    }
    if n > 0 {
        send(&out[..n]);
    }
}

pub fn flush(_ms: u64) {
    // Sends finish before `send` returns
}
