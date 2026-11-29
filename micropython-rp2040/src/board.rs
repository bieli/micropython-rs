//! The RP2040's functions for scripts (`HardwareBridge`). Step 2: sleeps,
//! ticks, the LED, reset and the bootloader; `machine` and `time` (the
//! frozen modules from micropython-esp32/modules) come next.

use core::sync::atomic::Ordering;

use embedded_hal::digital::OutputPin;
use micropython_rs::{Arg, Error, HardwareBridge, HwFn};
use rp2040_hal::gpio::{bank0::Gpio25, FunctionSioOutput, Pin, PullDown};

use crate::clock;

const FUNCTIONS: &[HwFn] = &[
    HwFn::new("sleep_ms", "ms", "Wait ms milliseconds"),
    HwFn::new("sleep_us", "us", "Wait us microseconds"),
    HwFn::new("delay_ms", "ms", "Same as sleep_ms"),
    HwFn::new("ticks_ms", "", "Milliseconds since boot"),
    HwFn::new("ticks_us", "", "Microseconds since boot"),
    HwFn::new("ticks_diff", "new, old", "new - old"),
    HwFn::new("led_on", "", "The green LED on (GP25)"),
    HwFn::new("led_off", "", "The green LED off"),
    HwFn::new("reset", "", "Restart the board"),
    HwFn::new(
        "bootloader",
        "",
        "Restart into BOOTSEL (the boot ROM's USB drive and picotool, for make flash)",
    ),
    HwFn::new("cpu_freq", "", "CPU clock in Hz"),
];

pub type Led = Pin<Gpio25, FunctionSioOutput, PullDown>;

pub struct Board {
    led: Led,
}

impl Board {
    pub fn new(led: Led) -> Self {
        Self { led }
    }

    /// Waits `us`: Ctrl-C on the console stops it.
    fn sleep_us(&mut self, us: u64) -> Result<(), Error> {
        let until = clock::now_us().saturating_add(us);
        while clock::now_us() < until {
            if micropython_port::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
        }
        Ok(())
    }
}

fn non_negative(v: i64) -> Result<u64, Error> {
    u64::try_from(v).map_err(|_| Error::ValueError)
}

impl HardwareBridge for Board {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        match name {
            "sleep_ms" | "delay_ms" => self
                .sleep_us(non_negative(int(0)?)?.saturating_mul(1000))
                .map(|()| None),
            "sleep_us" => self.sleep_us(non_negative(int(0)?)?).map(|()| None),
            "ticks_ms" => Ok(Some(clock::now_ms() as i64)),
            "ticks_us" => Ok(Some(clock::now_us() as i64)),
            "ticks_diff" => Ok(Some(int(0)?.wrapping_sub(int(1)?))),
            "led_on" => {
                let _ = self.led.set_high();
                Ok(None)
            }
            "led_off" => {
                let _ = self.led.set_low();
                Ok(None)
            }
            "reset" => {
                crate::usb::flush(50);
                cortex_m::peripheral::SCB::sys_reset()
            }
            "bootloader" => {
                crate::usb::flush(50);
                crate::usb::enter_bootloader()
            }
            "cpu_freq" => Ok(Some(crate::cpu_hz() as i64)),
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }
}
