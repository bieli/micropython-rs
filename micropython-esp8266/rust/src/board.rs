//! The ESP8266's functions for scripts (step 2: sleeps, ticks, the LED,
//! reset; `machine` and `time` come next).

use core::sync::atomic::Ordering;

use micropython_rs::{Arg, Error, HardwareBridge, HwFn};

use crate::sys;

const FUNCTIONS: &[HwFn] = &[
    HwFn::new("sleep_ms", "ms", "Wait ms milliseconds"),
    HwFn::new("sleep_us", "us", "Wait us microseconds"),
    HwFn::new("ticks_ms", "", "Milliseconds since boot"),
    HwFn::new("ticks_us", "", "Microseconds since boot"),
    HwFn::new("ticks_diff", "new, old", "new - old"),
    HwFn::new("led_on", "", "The blue LED on (GPIO2)"),
    HwFn::new("led_off", "", "The blue LED off"),
    HwFn::new("reset", "", "Restart the board"),
    HwFn::new("cpu_freq", "", "CPU clock in Hz"),
    HwFn::new("mem_info", "", "Free heap and the interpreter's lowest free stack, bytes (a pair packed: heap << 32 | stack)"),
];

pub struct Board;

impl Board {
    /// Waits `us`: whole ticks (10 ms) by FreeRTOS's delay, the rest by
    /// the microsecond clock; Ctrl-C stops it.
    pub fn sleep_us(&mut self, us: u64) -> Result<(), Error> {
        let until = sys::ticks_us() + us;
        loop {
            if micropython_port::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            let now = sys::ticks_us();
            if now >= until {
                return Ok(());
            }
            if until - now >= 12_000 {
                sys::delay_ms(10);
            }
        }
    }
}

fn non_negative(v: i64) -> Result<u64, Error> {
    u64::try_from(v).map_err(|_| Error::ValueError)
}

impl HardwareBridge for Board {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        match name {
            "sleep_ms" => self
                .sleep_us(non_negative(int(0)?)?.saturating_mul(1000))
                .map(|()| None),
            "sleep_us" => self.sleep_us(non_negative(int(0)?)?).map(|()| None),
            "ticks_ms" => Ok(Some((sys::ticks_us() / 1000) as i64)),
            "ticks_us" => Ok(Some(sys::ticks_us() as i64)),
            "ticks_diff" => Ok(Some(int(0)?.wrapping_sub(int(1)?))),
            "led_on" | "led_off" => {
                sys::led(name == "led_on");
                Ok(None)
            }
            "reset" => sys::restart(),
            "cpu_freq" => Ok(Some(sys::cpu_mhz() as i64 * 1_000_000)),
            "mem_info" => Ok(Some(
                (sys::free_heap() as i64) << 32 | sys::stack_low_water() as i64,
            )),
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }
}
