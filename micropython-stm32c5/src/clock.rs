//! Time since boot and the wall clock.
//!
//! The CPU runs on the reset clock: HSIDIV3, the 144 MHz HSI / 3 = 48 MHz
//! (ST's system_stm32c5xx.c: "After each device reset the HSIDIV (48 MHz)
//! is used as system clock source"); AHB and APB undivided. This port
//! doesn't switch it (PSI to 144 MHz is a later step, with a board).
//!
//! SysTick interrupts every millisecond (48 000 cycles) and counts them;
//! `now_us` adds the part of the current millisecond from SysTick's
//! counter. The wall clock (`time.time()`, `machine.RTC`) is an offset to
//! it, set by `rtc_set`; it starts at 2000-01-01 00:00 UTC.

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::peripheral::syst::SystClkSource;
use cortex_m::peripheral::SYST;
use cortex_m_rt::exception;

pub const CPU_HZ: u32 = 48_000_000;
const RELOAD: u32 = CPU_HZ / 1000 - 1;

/// Milliseconds since boot: low word, and its wraps (every 49.7 days).
static MS: AtomicU32 = AtomicU32::new(0);
static MS_WRAPS: AtomicU32 = AtomicU32::new(0);

/// Wall clock minus `now_us`, in microseconds (`rtc_set`); only the main
/// code uses it, and the chip has one core.
struct MainOnly(Cell<i64>);
// SAFETY: see above: one core, never touched from an interrupt
unsafe impl Sync for MainOnly {}
static WALL_OFFSET_US: MainOnly = MainOnly(Cell::new(0));

pub fn init(mut syst: SYST) {
    syst.disable_counter();
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(RELOAD);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
    // Dropped: the core keeps it running; `now_us` reads it through SYST::PTR
}

#[exception]
fn SysTick() {
    let ms = MS.load(Ordering::Relaxed).wrapping_add(1);
    if ms == 0 {
        MS_WRAPS.store(MS_WRAPS.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    }
    MS.store(ms, Ordering::Relaxed);
}

/// SysTick's current count (down from RELOAD).
fn systick() -> u32 {
    // SAFETY: a read of SysTick's CVR
    unsafe { (*SYST::PTR).cvr.read() }
}

pub fn now_us() -> u64 {
    loop {
        let (wraps, ms) = (MS_WRAPS.load(Ordering::Relaxed), MS.load(Ordering::Relaxed));
        let cvr = systick();
        if MS.load(Ordering::Relaxed) == ms {
            let total_ms = (wraps as u64) << 32 | ms as u64;
            let into = (RELOAD - cvr.min(RELOAD)) as u64 / (CPU_HZ as u64 / 1_000_000);
            return total_ms * 1000 + into;
        }
    }
}

pub fn now_ms() -> u64 {
    now_us() / 1000
}

pub fn delay_us(us: u64) {
    let until = now_us() + us;
    while now_us() < until {}
}

pub fn wall_us() -> i64 {
    WALL_OFFSET_US.0.get() + now_us() as i64
}

pub fn set_wall_us(us: i64) {
    WALL_OFFSET_US.0.set(us - now_us() as i64);
}
