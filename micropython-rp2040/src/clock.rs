//! Time: the RP2040's TIMER, a 64-bit microsecond counter from the 12 MHz
//! crystal (the watchdog's tick, 1 MHz), running since boot.

use rp2040_hal::pac;

/// Microseconds since boot.
pub fn now_us() -> u64 {
    // SAFETY: reads of TIMERAWH/TIMERAWL (no latching side effects): the high
    // word again after the low one, so a carry between them is seen
    let t = unsafe { &*pac::TIMER::ptr() };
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
#[allow(dead_code)] // the pin and bus code (step 3)
pub fn delay_us(us: u64) {
    let until = now_us().saturating_add(us);
    while now_us() < until {}
}
