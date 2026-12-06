//! The TTGO T-Display's analog inputs on a PC, simulated: `adc_read(pin)`,
//! `adc_mv(pin, [samples])`, `adc_vref()` and `battery_mv([samples])`, as
//! the board's firmware has them, and `machine.ADC` over them, so
//! `micropython-esp32/scripts/voltmeter.py` runs unchanged.
//!
//! The pins are the board's: GPIO36 and GPIO39 (the free inputs), GPIO34
//! (the battery through the TTGO's 2 x 100 kOhm divider: half its voltage).
//! Each gets a signal: a level, and a sine, triangle, square or random
//! swing around it, plus noise. The window (`window`, the `gui` feature)
//! shows a control for each input a script has read; without it they keep
//! their defaults. Readings go through the ESP32's 12-bit ADC at 11 dB, the
//! way the firmware converts them (`raw_to_mv`, the nominal 1100 mV Vref):
//! raw 0 below 142 mV, 4095 from about 3.44 V.

// Without the window nothing changes the signals' settings
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use micropython_rs::Error;

/// The ADC pins of the TTGO's ESP32 (`micropython-esp32/src/chip.rs`).
pub const PINS: [i64; 3] = [34, 36, 39];
/// GPIO34 sees the battery through a divider that halves it.
pub const BATTERY_PIN: i64 = 34;
/// The most samples `adc_mv` averages, as on the board.
const MAX_SAMPLES: i64 = 1024;
/// The firmware's nominal reference voltage (a board's own is in its eFuses).
const VREF_MV: u32 = 1100;

/// A signal's shape around its level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wave {
    Steady,
    Sine,
    Triangle,
    Square,
    /// A new random value each period, for a jumpy signal.
    Random,
}

impl Wave {
    pub const ALL: [Wave; 5] = [
        Wave::Steady,
        Wave::Sine,
        Wave::Triangle,
        Wave::Square,
        Wave::Random,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Wave::Steady => "steady",
            Wave::Sine => "sine",
            Wave::Triangle => "triangle",
            Wave::Square => "square",
            Wave::Random => "random",
        }
    }
}

/// One input's signal, in the millivolts the user thinks in: the battery's
/// own voltage for GPIO34 (the pin sees half).
#[derive(Clone, Debug)]
pub struct Input {
    pub pin: i64,
    pub wave: Wave,
    /// The middle of the signal, mV.
    pub level: f32,
    /// How far it swings each way, mV.
    pub swing: f32,
    /// Seconds per cycle.
    pub period: f32,
    /// Random noise each way on every sample, mV (a real ADC's is a few mV).
    pub noise: f32,
    /// The last reading a script got, mV (as the window shows it).
    pub last_mv: Option<i64>,
}

impl Input {
    /// What an input starts as: a slow sine on GPIO36, a steady 1.2 V on
    /// GPIO39, a battery at about 70 %.
    fn new(pin: i64) -> Self {
        let (wave, level, swing) = match pin {
            36 => (Wave::Sine, 1650.0, 1200.0),
            BATTERY_PIN => (Wave::Steady, 3950.0, 0.0),
            _ => (Wave::Steady, 1200.0, 300.0),
        };
        Input {
            pin,
            wave,
            level,
            swing,
            period: 4.0,
            noise: 4.0,
            last_mv: None,
        }
    }

    /// The battery, or a pin.
    pub fn is_battery(&self) -> bool {
        self.pin == BATTERY_PIN
    }

    /// The highest level the window's slider offers.
    pub fn max_level(&self) -> f32 {
        if self.is_battery() {
            4500.0
        } else {
            3600.0
        }
    }

    /// The signal at `t` seconds, mV, before noise.
    fn signal(&self, t: f64) -> f64 {
        let period = f64::from(self.period.max(0.01));
        let phase = (t / period).fract();
        let shape = match self.wave {
            Wave::Steady => 0.0,
            Wave::Sine => (phase * std::f64::consts::TAU).sin(),
            Wave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
            Wave::Square => {
                if phase < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            // The same value for the whole period: a hash of its number
            Wave::Random => unit(mix((t / period) as u64)),
        };
        f64::from(self.level) + f64::from(self.swing) * shape
    }
}

/// A 64-bit hash (splitmix64's finalizer).
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// A hash as -1.0 ..= 1.0.
fn unit(hash: u64) -> f64 {
    (hash >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

/// The inputs scripts have read (the window shows these), in that order.
pub struct Inputs {
    inputs: Vec<Input>,
    /// For the noise.
    seed: u64,
}

static INPUTS: OnceLock<Mutex<Inputs>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();

pub fn inputs() -> MutexGuard<'static, Inputs> {
    INPUTS
        .get_or_init(|| {
            Mutex::new(Inputs {
                inputs: Vec::new(),
                seed: 1,
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

impl Inputs {
    /// For the window.
    pub fn list(&mut self) -> &mut [Input] {
        &mut self.inputs
    }

    fn input(&mut self, pin: i64) -> Result<&mut Input, Error> {
        if !PINS.contains(&pin) {
            return Err(Error::ValueError);
        }
        let index = match self.inputs.iter().position(|i| i.pin == pin) {
            Some(index) => index,
            None => {
                self.inputs.push(Input::new(pin));
                self.inputs.len() - 1
            }
        };
        Ok(&mut self.inputs[index])
    }

    /// One 12-bit sample of `pin` at `t` seconds.
    fn sample(&mut self, pin: i64, t: f64) -> Result<u32, Error> {
        self.seed = mix(self.seed);
        let noise = unit(self.seed);
        let input = self.input(pin)?;
        let mut mv = input.signal(t) + f64::from(input.noise) * noise;
        if input.is_battery() {
            mv /= 2.0;
        }
        Ok(mv_to_raw(mv))
    }

    /// The average of `samples` readings, raw.
    fn average(&mut self, pin: i64, samples: i64) -> Result<u32, Error> {
        if !(1..=MAX_SAMPLES).contains(&samples) {
            return Err(Error::ValueError);
        }
        let t = START.get_or_init(Instant::now).elapsed().as_secs_f64();
        let mut total = 0u64;
        for _ in 0..samples {
            total += u64::from(self.sample(pin, t)?);
        }
        Ok(((total + samples as u64 / 2) / samples as u64) as u32)
    }

    fn shown(&mut self, pin: i64, mv: i64) {
        if let Ok(input) = self.input(pin) {
            input.last_mv = Some(if input.is_battery() { 2 * mv } else { mv });
        }
    }
}

/// Millivolts at the pin to the ADC's raw reading: `raw_to_mv` turned round.
fn mv_to_raw(mv: f64) -> u32 {
    let per_raw = f64::from(VREF_MV) * 196_602.0 / 4096.0 / 65_536.0;
    ((mv - 142.0) / per_raw).round().clamp(0.0, 4095.0) as u32
}

/// The firmware's conversion (`micropython-esp32/src/board.rs`).
fn raw_to_mv(raw: u32) -> i64 {
    let coeff_a = u64::from(VREF_MV) * 196_602 / 4096;
    ((coeff_a * u64::from(raw) + 32_768) / 65_536 + 142) as i64
}

/// `adc_read(pin)`: one raw 12-bit reading.
pub fn adc_read(pin: i64) -> Result<i64, Error> {
    let mut inputs = inputs();
    let raw = inputs.average(pin, 1)?;
    inputs.shown(pin, raw_to_mv(raw));
    Ok(i64::from(raw))
}

/// `adc_mv(pin, samples)`: millivolts at the pin, averaged.
pub fn adc_mv(pin: i64, samples: i64) -> Result<i64, Error> {
    let mut inputs = inputs();
    let mv = raw_to_mv(inputs.average(pin, samples)?);
    inputs.shown(pin, mv);
    Ok(mv)
}

/// `battery_mv(samples)`: the battery, as the TTGO measures it (GPIO34, doubled).
pub fn battery_mv(samples: i64) -> Result<i64, Error> {
    adc_mv(BATTERY_PIN, samples).map(|mv| 2 * mv)
}

/// `adc_vref()`.
pub fn adc_vref() -> i64 {
    i64::from(VREF_MV)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_firmware_conversion_both_ways() {
        assert_eq!(mv_to_raw(0.0), 0);
        assert_eq!(mv_to_raw(142.0), 0);
        assert_eq!(mv_to_raw(5000.0), 4095);
        for mv in [200, 1000, 1650, 3000, 3400] {
            let back = raw_to_mv(mv_to_raw(f64::from(mv)));
            assert!((back - i64::from(mv)).abs() <= 1, "{mv} -> {back}");
        }
        assert_eq!(raw_to_mv(4095), 3441);
    }

    #[test]
    fn waves() {
        let mut input = Input::new(39);
        input.level = 1000.0;
        input.swing = 500.0;
        input.period = 2.0;
        input.wave = Wave::Steady;
        assert_eq!(input.signal(0.3), 1000.0);
        input.wave = Wave::Sine;
        assert!((input.signal(0.5) - 1500.0).abs() < 1e-6);
        assert!((input.signal(1.5) - 500.0).abs() < 1e-6);
        input.wave = Wave::Triangle;
        assert!((input.signal(0.0) - 500.0).abs() < 1e-6);
        assert!((input.signal(1.0) - 1500.0).abs() < 1e-6);
        input.wave = Wave::Square;
        assert_eq!((input.signal(0.2), input.signal(1.2)), (1500.0, 500.0));
        input.wave = Wave::Random;
        assert_eq!(input.signal(0.1), input.signal(1.9));
        assert!((500.0..=1500.0).contains(&input.signal(4.1)));
    }

    /// Readings through the functions scripts call. (One test: the inputs
    /// are the program's.)
    #[test]
    fn readings() {
        {
            let mut inputs = inputs();
            for pin in PINS {
                let input = inputs.input(pin).unwrap();
                input.wave = Wave::Steady;
                input.noise = 0.0;
            }
            inputs.input(36).unwrap().level = 1650.0;
            inputs.input(39).unwrap().level = 50.0;
            inputs.input(BATTERY_PIN).unwrap().level = 4100.0;
        }
        assert!((adc_mv(36, 16).unwrap() - 1650).abs() <= 1);
        let mv = adc_mv(36, 1).ok();
        assert_eq!(inputs().input(36).unwrap().last_mv, mv);
        assert_eq!(adc_read(39).unwrap(), 0);
        assert!((battery_mv(8).unwrap() - 4100).abs() <= 2);
        assert!((inputs().input(BATTERY_PIN).unwrap().last_mv.unwrap() - 4100).abs() <= 2);
        inputs().input(36).unwrap().level = 3500.0;
        assert_eq!(adc_read(36).unwrap(), 4095);
        assert_eq!(adc_mv(35, 1), Err(Error::ValueError));
        assert_eq!(adc_mv(36, 0), Err(Error::ValueError));
        assert_eq!(adc_vref(), 1100);
    }
}
