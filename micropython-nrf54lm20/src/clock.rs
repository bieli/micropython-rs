//! Time since boot and the wall clock: TIMER20 counts microseconds (its
//! 16 MHz peripheral clock / 2^4), 32 bits; CC[0] = 0 gives a compare event
//! at each wrap (every 71.6 minutes), which its interrupt (TIMER20, 202)
//! counts, so `now_us` is 64 bits. As micropython-nrf52's clock.rs (the
//! same TIMER design), on nrf-pac's nRF54LM20A registers. The wall clock
//! (`time.time()`) is an offset to it; it starts at 2000-01-01 00:00 UTC.

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};

use nrf_pac as pac;
use pac::interrupt;
use pac::timer::vals;

static WRAPS: AtomicU32 = AtomicU32::new(0);

struct MainOnly(Cell<i64>);
// SAFETY: one core, never touched from an interrupt
unsafe impl Sync for MainOnly {}
static WALL_OFFSET_US: MainOnly = MainOnly(Cell::new(0));

const T: pac::timer::Timer = pac::TIMER20_S;

pub fn init() {
    T.tasks_stop().write_value(1);
    T.mode().write(|w| w.set_mode(vals::Mode::Timer));
    T.bitmode().write(|w| w.set_bitmode(vals::Bitmode::_32bit));
    T.prescaler().write(|w| w.set_prescaler(4));
    T.cc(0).write_value(0);
    T.events_compare(0).write_value(0);
    T.intenset().write(|w| w.set_compare(0, true));
    T.tasks_clear().write_value(1);
    T.tasks_start().write_value(1);
    // SAFETY: the handler only counts wraps
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::TIMER20) };
}

#[interrupt]
fn TIMER20() {
    // Cleared, and read back so the clear has reached the peripheral before
    // the handler returns (a second entry would count the wrap twice)
    T.events_compare(0).write_value(0);
    let _ = T.events_compare(0).read();
    WRAPS.store(WRAPS.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
}

pub fn now_us() -> u64 {
    cortex_m::interrupt::free(|_| {
        // CAPTURE[1] copies the counter into CC[1]
        T.tasks_capture(1).write_value(1);
        let count = T.cc(1).read();
        let mut wraps = WRAPS.load(Ordering::Relaxed);
        // A wrap whose interrupt hasn't run yet (interrupts are off here)
        if T.events_compare(0).read() != 0 && count < 0x8000_0000 {
            wraps += 1;
        }
        (wraps as u64) << 32 | count as u64
    })
}

pub fn now_ms() -> u64 {
    now_us() / 1000
}

pub fn delay_us(us: u64) {
    let until = now_us().saturating_add(us);
    while now_us() < until {}
}

pub fn wall_us() -> i64 {
    now_us() as i64 + WALL_OFFSET_US.0.get()
}

pub fn set_wall_us(us: i64) {
    WALL_OFFSET_US.0.set(us - now_us() as i64);
}
