//! micropython-rs on the RP2040 (WIZnet W5500-EVB-Pico). Step 1: the
//! toolchain and the board: the clocks from the 12 MHz crystal and the LED
//! on GP25 blinking (twice, then a pause).
#![no_std]
#![no_main]

use embedded_hal::delay::DelayNs;
use embedded_hal::digital::OutputPin;
use rp2040_hal as hal;
use rp2040_hal::clocks::init_clocks_and_plls;
use rp2040_hal::pac;

/// The second-stage bootloader, for the board's W25Q080-compatible flash
/// (memory/memory.x puts it at 0x10000000).
#[link_section = ".boot2"]
#[used]
pub static BOOT2_FIRMWARE: [u8; 256] = rp2040_boot2::BOOT_LOADER_W25Q080;

/// The board's crystal.
const XOSC_HZ: u32 = 12_000_000;

#[hal::entry]
fn main() -> ! {
    let mut dp = pac::Peripherals::take().unwrap();
    let mut watchdog = hal::Watchdog::new(dp.WATCHDOG);
    // 125 MHz system clock and 48 MHz USB clock from the crystal's PLLs
    let clocks = init_clocks_and_plls(
        XOSC_HZ,
        dp.XOSC,
        dp.CLOCKS,
        dp.PLL_SYS,
        dp.PLL_USB,
        &mut dp.RESETS,
        &mut watchdog,
    )
    .ok()
    .unwrap();
    let mut timer = hal::Timer::new(dp.TIMER, &mut dp.RESETS, &clocks);
    let sio = hal::Sio::new(dp.SIO);
    let pins = hal::gpio::Pins::new(dp.IO_BANK0, dp.PADS_BANK0, sio.gpio_bank0, &mut dp.RESETS);
    let mut led = pins.gpio25.into_push_pull_output();
    loop {
        for _ in 0..2 {
            led.set_high().unwrap();
            timer.delay_ms(100);
            led.set_low().unwrap();
            timer.delay_ms(150);
        }
        timer.delay_ms(700);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        cortex_m::asm::nop();
    }
}
