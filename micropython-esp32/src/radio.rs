//! The radio controller Wi-Fi (`wifi`) and Bluetooth (`ble`) share: started
//! once, the first time a script turns either on. esp-radio's drivers run
//! their own tasks, on the esp-rtos scheduler (TIMG0 is esp-hal's clock, so
//! the scheduler gets TIMG1).

extern crate alloc;

use alloc::boxed::Box;

use esp_hal::peripherals::TIMG1;
use esp_hal::timer::timg::TimerGroup;
use esp_radio::Controller;
use micropython_rs::Error;

/// What the scheduler needs, kept until the radio starts.
pub struct RadioParts {
    pub timg1: TIMG1<'static>,
    /// RISC-V (ESP32-C3, C6): the scheduler switches tasks with software interrupt 0
    #[cfg(any(feature = "esp32c3", feature = "esp32c6"))]
    pub sw_int0: esp_hal::interrupt::software::SoftwareInterrupt<'static, 0>,
}

/// Starts the scheduler and the radio controller (for as long as the board
/// runs: the drivers borrow it).
pub fn start(parts: RadioParts) -> Result<&'static Controller<'static>, Error> {
    let timg1 = TimerGroup::new(parts.timg1);
    esp_rtos::start(
        timg1.timer0,
        #[cfg(any(feature = "esp32c3", feature = "esp32c6"))]
        parts.sw_int0,
    );
    let radio = esp_radio::init().map_err(|_| Error::IoError)?;
    Ok(Box::leak(Box::new(radio)))
}
