//! The console's input: bytes from UART0, handed over by the SDK side's
//! reader task (`rust_rx`), kept in a ring with one writer (that task) and
//! one reader (the REPL), so atomic indices are enough. Ctrl-C sets
//! `micropython_port::ABORT` as it arrives, which stops a running script.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicUsize, Ordering};

const RING: usize = 1024;
const CTRL_C: u8 = 0x03;

struct Ring(UnsafeCell<[u8; RING]>);
// SAFETY: the writer only writes the free slot at HEAD before publishing it,
// the reader only reads slots between TAIL and HEAD
unsafe impl Sync for Ring {}

static BUF: Ring = Ring(UnsafeCell::new([0; RING]));
static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
/// Bytes dropped because the ring was full.
pub static DROPPED: AtomicUsize = AtomicUsize::new(0);

/// From the SDK's reader task: the bytes UART0 received.
#[no_mangle]
pub extern "C" fn rust_rx(data: *const u8, len: i32) {
    if data.is_null() || len <= 0 {
        return;
    }
    // SAFETY: the C side passes `len` readable bytes
    let bytes = unsafe { core::slice::from_raw_parts(data, len as usize) };
    for &b in bytes {
        if b == CTRL_C {
            micropython_port::ABORT.store(true, Ordering::Relaxed);
        }
        let head = HEAD.load(Ordering::Relaxed);
        let next = (head + 1) % RING;
        if next == TAIL.load(Ordering::Acquire) {
            // One writer (this task), and the LX106 has no atomic
            // read-modify-write: a load and a store
            DROPPED.store(DROPPED.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            continue;
        }
        // SAFETY: the free slot at HEAD belongs to the writer
        unsafe { (*BUF.0.get())[head] = b };
        HEAD.store(next, Ordering::Release);
    }
}

pub fn read_byte() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: the slot at TAIL was published by the writer
    let b = unsafe { (*BUF.0.get())[tail] };
    TAIL.store((tail + 1) % RING, Ordering::Release);
    Some(b)
}

pub fn discard_through(byte: u8) {
    while let Some(b) = read_byte() {
        if b == byte {
            break;
        }
    }
}
