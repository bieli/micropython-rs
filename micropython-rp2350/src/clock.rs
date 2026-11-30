//! Time: the RP2350's TIMER0, a 64-bit microsecond counter (its tick from
//! the TICKS block, 12 cycles of the 12 MHz crystal: rp235x-hal's
//! init_clocks_and_plls starts every tick generator), running since boot.
//! As micropython-rp2040's clock.rs. The wall clock (`time.time()`) is an
//! offset to it, set by `rtc_set`; it starts at 2000-01-01 00:00 UTC.

use core::cell::Cell;

use rp235x_hal::pac;

/// Microseconds since boot.
pub fn now_us() -> u64 {
    // SAFETY: reads of TIMERAWH/TIMERAWL (no latching side effects): the high
    // word again after the low one, so a carry between them is seen
    let t = unsafe { &*pac::TIMER0::ptr() };
    loop {
        let hi = t.timerawh().read().bits();
        let lo = t.timerawl().read().bits();
        if t.timerawh().read().bits() == hi {
            return (hi as u64) << 32 | lo as u64;
        }
    }
}

pub fn now_ms() -> u64 {
    now_us() / 1000
}

/// Waits `us` busily.
pub fn delay_us(us: u64) {
    let until = now_us().saturating_add(us);
    while now_us() < until {}
}

/// Wall clock minus `now_us`, in microseconds; only the main code uses it.
struct MainOnly(Cell<i64>);
// SAFETY: see above: never touched from an interrupt (one core runs)
unsafe impl Sync for MainOnly {}
static WALL_OFFSET_US: MainOnly = MainOnly(Cell::new(0));

pub fn wall_us() -> i64 {
    WALL_OFFSET_US.0.get() + now_us() as i64
}

pub fn set_wall_us(us: i64) {
    WALL_OFFSET_US.0.set(us - now_us() as i64);
}
