//! Time since boot and the wall clock.
//!
//! TIMER0 counts microseconds: 32 bits, the 16 MHz timer clock (from the
//! 32 MHz crystal, started at boot) divided by 16. It has no overflow event,
//! so CC[0] = 0 gives a compare event at each wrap (every 71.6 minutes),
//! which its interrupt counts: `now_us` is 64 bits and never wraps in
//! practice. The wall clock (`time.time()`, `machine.RTC`) is an offset to
//! it, set by `rtc_set`; it starts at 2000-01-01 00:00 UTC (MicroPython's
//! epoch on this port, as on the other boards).

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};

use nrf52840_pac as pac;
use pac::interrupt;

/// TIMER0's wraps since boot (written by its interrupt).
static WRAPS: AtomicU32 = AtomicU32::new(0);
/// Wall clock minus `now_us`, in microseconds (`rtc_set`). Only the main
/// code uses it, and the chip has one core: a plain cell (the Cortex-M4
/// has no 64-bit atomics).
struct MainOnly(Cell<i64>);
// SAFETY: see above: one core, never touched from an interrupt
unsafe impl Sync for MainOnly {}
static WALL_OFFSET_US: MainOnly = MainOnly(Cell::new(0));

#[inline(always)]
fn timer() -> &'static pac::timer0::RegisterBlock {
    // SAFETY: TIMER0's registers; after `init` only this module uses them
    unsafe { &*pac::TIMER0::ptr() }
}

/// Starts the microsecond counter (the crystal should run: HFCLK is then
/// accurate to its tens of ppm).
pub fn init() {
    let t = timer();
    // SAFETY: TIMER0's configuration while it's stopped, at boot; then its
    // interrupt (the handler below only counts wraps)
    unsafe {
        t.tasks_stop.write(|w| w.bits(1));
        t.mode.write(|w| w.bits(0)); // timer
        t.bitmode.write(|w| w.bits(3)); // 32 bits
        t.prescaler.write(|w| w.bits(4)); // 16 MHz / 2^4 = 1 MHz
        t.cc[0].write(|w| w.bits(0));
        t.events_compare[0].write(|w| w.bits(0));
        t.intenset.write(|w| w.bits(1 << 16)); // COMPARE[0]
        t.tasks_clear.write(|w| w.bits(1));
        t.tasks_start.write(|w| w.bits(1));
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::TIMER0);
    }
}

#[interrupt]
fn TIMER0() {
    let t = timer();
    // SAFETY: clears the event that raised this interrupt; reads it back so
    // the clear has reached the peripheral before the handler returns (a
    // second entry would count the wrap twice)
    unsafe {
        t.events_compare[0].write(|w| w.bits(0));
        let _ = t.events_compare[0].read().bits();
    }
    WRAPS.fetch_add(1, Ordering::Relaxed);
}

/// Microseconds since boot.
pub fn now_us() -> u64 {
    cortex_m::interrupt::free(|_| {
        let t = timer();
        // SAFETY: CAPTURE[1] copies the counter into CC[1]
        t.tasks_capture[1].write(|w| unsafe { w.bits(1) });
        let count = t.cc[1].read().bits();
        let mut wraps = WRAPS.load(Ordering::Relaxed);
        // A wrap whose interrupt hasn't run yet (interrupts are off here):
        // a small count belongs after it
        if t.events_compare[0].read().bits() != 0 && count < 0x8000_0000 {
            wraps += 1;
        }
        (wraps as u64) << 32 | count as u64
    })
}

pub fn now_ms() -> u64 {
    now_us() / 1000
}

/// Busy-waits `us` microseconds.
pub fn delay_us(us: u64) {
    let until = now_us().saturating_add(us);
    while now_us() < until {}
}

/// Microseconds since 2000-01-01 00:00 UTC.
pub fn wall_us() -> i64 {
    now_us() as i64 + WALL_OFFSET_US.0.get()
}

pub fn set_wall_us(us: i64) {
    WALL_OFFSET_US.0.set(us - now_us() as i64);
}
