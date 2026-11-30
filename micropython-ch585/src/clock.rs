//! Time since boot and the wall clock, from the core's SysTick (datasheet
//! 3.2 and 3.4.4: a 32-bit counter at HCLK or HCLK/8, at 0xE000F000).
//!
//! It counts HCLK (62.4 MHz) up to CMP = 0xFFFFFFFF, starts again at 0
//! (STRE) and interrupts there (every 68.8 s): the interrupt counts the
//! wraps, so `ticks()` is 64 bits. The wall clock (`time.time()`,
//! `machine.RTC`) is an offset to it, set by `rtc_set`; it starts at
//! 2000-01-01 00:00 UTC (MicroPython's epoch, as on the other boards).

use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};

/// HCLK after `ch585_clock_init` (startup.rs): 624 MHz / 2 / 5.
pub const CPU_HZ: u32 = 62_400_000;

const STK_CTLR: *mut u32 = 0xE000_F000 as *mut u32;
const STK_SR: *mut u32 = 0xE000_F004 as *mut u32;
const STK_CNTL: *mut u32 = 0xE000_F008 as *mut u32;
const STK_CMPLR: *mut u32 = 0xE000_F010 as *mut u32;
/// PFIC_IENR0: interrupt enable, one bit per number (0-31)
pub const PFIC_IENR0: *mut u32 = 0xE000_E100 as *mut u32;
const SYSTICK_IRQ: u32 = 12;

/// The counter's wraps since boot (written only by the interrupt).
static WRAPS: AtomicU32 = AtomicU32::new(0);

/// Wall clock minus `now_us`, in microseconds (`rtc_set`); only the main
/// code uses it, and the chip has one core.
struct MainOnly(Cell<i64>);
// SAFETY: see above: one core, never touched from an interrupt
unsafe impl Sync for MainOnly {}
static WALL_OFFSET_US: MainOnly = MainOnly(Cell::new(0));

/// SysTick on: HCLK, auto reload at CMP, its interrupt (enabled in PFIC;
/// the CPU's interrupts are turned on by `main`).
pub fn init() {
    // SAFETY: SysTick's registers and PFIC_IENR0 (a write sets only its
    // bits); nothing else uses SysTick
    unsafe {
        STK_CTLR.write_volatile(0);
        STK_SR.write_volatile(0);
        STK_CNTL.write_volatile(0);
        STK_CMPLR.write_volatile(u32::MAX);
        // MODE 0 (up), STRE, STCLK (HCLK), STIE, STE
        STK_CTLR.write_volatile(1 << 3 | 1 << 2 | 1 << 1 | 1);
        PFIC_IENR0.write_volatile(1 << SYSTICK_IRQ);
    }
}

/// The SysTick interrupt: one more wrap.
#[no_mangle]
extern "C" fn ch585_systick_irq() {
    // SAFETY: STK_SR's CNTIF is cleared by writing 0
    unsafe { STK_SR.write_volatile(0) };
    // The only writer: load and store (the core has no atomic add)
    WRAPS.store(
        WRAPS.load(Ordering::Relaxed).wrapping_add(1),
        Ordering::Relaxed,
    );
}

/// HCLK cycles since boot, 64 bits.
pub fn ticks() -> u64 {
    loop {
        let hi = WRAPS.load(Ordering::Relaxed);
        // SAFETY: reads of SysTick's counter and status
        let (lo, flag) = unsafe { (STK_CNTL.read_volatile(), STK_SR.read_volatile() & 1) };
        if WRAPS.load(Ordering::Relaxed) == hi {
            // A wrap the interrupt hasn't counted yet (interrupts off): the
            // flag is set and the counter has started again
            let hi = if flag != 0 && lo < 0x8000_0000 {
                hi.wrapping_add(1)
            } else {
                hi
            };
            return (hi as u64) << 32 | lo as u64;
        }
    }
}

pub fn now_us() -> u64 {
    // 62.4 cycles per microsecond: * 5 / 312
    ticks() * 5 / 312
}

pub fn now_ms() -> u64 {
    now_us() / 1000
}

pub fn delay_us(us: u64) {
    let until = ticks() + us * 312 / 5;
    while ticks() < until {}
}

pub fn wall_us() -> i64 {
    WALL_OFFSET_US.0.get() + now_us() as i64
}

pub fn set_wall_us(us: i64) {
    WALL_OFFSET_US.0.set(us - now_us() as i64);
}
