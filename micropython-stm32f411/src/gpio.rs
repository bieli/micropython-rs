//! GPIO (RM0383's GPIOx registers: MODER, OTYPER, OSPEEDR, PUPDR, IDR, ODR,
//! BSRR, LCKR, AFRL/AFRH) on ports A, B, C and H (the UFQFPN48's).
//! `Pin(n)`: n = port * 16 + pin (PA0 = 0, PB0 = 16, PC13 = 45, PH0 = 112),
//! also as the constants PA0 ... PH1, and the Black Pill's LED (PC13, lit
//! when low) and KEY (PA0, the user button: low when pressed).
//!
//! Taken: PA11/PA12 (USB), PH0/PH1 (the 25 MHz crystal), PC14/PC15 (the
//! 32.768 kHz crystal); PA9/PA10 too with the `uart-console` feature.

use micropython_rs::Error;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

/// RCC_AHB1ENR (RCC 0x40023800 + 0x30): GPIOAEN is bit 0, one per port.
const RCC_AHB1ENR: *mut u32 = 0x4002_3830 as *mut u32;
/// GPIOA at 0x40020000; 0x400 per port (H: 0x40021C00).
const GPIO_BASE: usize = 0x4002_0000;
const MODER: usize = 0x00;
const OTYPER: usize = 0x04;
#[cfg_attr(not(feature = "uart-console"), allow(dead_code))] // the UART console's (and later I2C, SPI, PWM)
const OSPEEDR: usize = 0x08;
const PUPDR: usize = 0x0C;
const IDR: usize = 0x10;
const ODR: usize = 0x14;
const BSRR: usize = 0x18;
#[cfg_attr(not(feature = "uart-console"), allow(dead_code))] // the UART console's (and later I2C, SPI, PWM)
const AFRL: usize = 0x20;

/// Ports on this package: A (0), B (1), C (2), H (7).
const PORTS: [usize; 4] = [0, 1, 2, 7];

/// USB's and the crystals' pins (and the UART console's), refused to scripts.
const TAKEN: [i64; 6] = [11, 12, 112, 113, 46, 47];
const CONSOLE: [i64; 2] = [9, 10];

/// The Black Pill's LED and button.
pub const LED: i64 = 45;
pub const LABELS: &[(&str, i64)] = &[("LED", LED), ("KEY", 0)];

#[derive(Clone, Copy)]
pub struct PinId {
    base: usize,
    pin: u32,
}

impl PinId {
    pub fn new(n: i64) -> Result<Self, Error> {
        if TAKEN.contains(&n) || (cfg!(feature = "uart-console") && CONSOLE.contains(&n)) {
            return Err(Error::ValueError);
        }
        Self::any(n)
    }

    /// Any pin of the package, the console's too (for the drivers).
    pub fn any(n: i64) -> Result<Self, Error> {
        if !(0..128).contains(&n) || !PORTS.contains(&((n / 16) as usize)) {
            return Err(Error::ValueError);
        }
        Ok(Self {
            base: GPIO_BASE + 0x400 * (n / 16) as usize,
            pin: (n % 16) as u32,
        })
    }
}

fn reg(id: PinId, off: usize) -> *mut u32 {
    (id.base + off) as *mut u32
}

/// Sets `width` bits at `pos` of a register to `v` (read-modify-write).
fn field(id: PinId, off: usize, pos: u32, width: u32, v: u32) {
    let mask = ((1u32 << width) - 1) << pos;
    // SAFETY: a register of an enabled GPIO port; one core, and no interrupt
    // handler touches GPIO configuration
    unsafe {
        let r = reg(id, off);
        r.write_volatile((r.read_volatile() & !mask) | (v << pos & mask));
    }
}

/// The port's clock on (RCC_AHB1ENR: GPIOAEN is bit 0, one bit per port).
fn enable(id: PinId) {
    let port = (id.base - GPIO_BASE) / 0x400;
    // SAFETY: RCC_AHB1ENR, read-modify-write of this port's bit
    unsafe { RCC_AHB1ENR.write_volatile(RCC_AHB1ENR.read_volatile() | 1 << port) };
    // Two AHB cycles before the port's registers answer (RM: "delay after
    // an RCC peripheral clock enabling")
    // SAFETY: a read back of the same register
    let _ = unsafe { RCC_AHB1ENR.read_volatile() };
}

pub fn pin_mode(n: i64, mode: i64) -> Result<(), Error> {
    let id = PinId::new(n)?;
    enable(id);
    let p = id.pin;
    let (moder, od, pull) = match mode {
        OUT => (1, 0, 0),
        OUT_OD => (1, 1, 0),
        OUT_OD_PULLUP => (1, 1, 1),
        IN => (0, 0, 0),
        IN_PULLUP => (0, 0, 1),
        IN_PULLDOWN => (0, 0, 2),
        _ => return Err(Error::ValueError),
    };
    field(id, OTYPER, p, 1, od);
    field(id, PUPDR, 2 * p, 2, pull);
    field(id, MODER, 2 * p, 2, moder);
    Ok(())
}

/// Pin `n` for a peripheral: alternate function `af`, very high speed,
/// `pull` (0 none, 1 up).
#[cfg_attr(not(feature = "uart-console"), allow(dead_code))] // the UART console's (and later I2C, SPI, PWM)
pub fn alternate(n: i64, af: u32, pull: u32) -> Result<(), Error> {
    let id = PinId::any(n)?;
    enable(id);
    let p = id.pin;
    field(id, OSPEEDR, 2 * p, 2, 3);
    field(id, PUPDR, 2 * p, 2, pull);
    field(id, AFRL + 4 * (p / 8) as usize, 4 * (p % 8), 4, af);
    field(id, MODER, 2 * p, 2, 2);
    Ok(())
}

/// Pin `n` a push-pull output at `high` (for the drivers: the console's
/// and taken pins too).
pub fn output(n: i64, high: bool) -> Result<(), Error> {
    let id = PinId::any(n)?;
    enable(id);
    write(id, high);
    field(id, OTYPER, id.pin, 1, 0);
    field(id, MODER, 2 * id.pin, 2, 1);
    Ok(())
}

pub fn write(id: PinId, high: bool) {
    let bit = if high {
        1 << id.pin
    } else {
        1 << (id.pin + 16)
    };
    // SAFETY: BSRR: a write sets or resets only the bits written as 1
    unsafe { reg(id, BSRR).write_volatile(bit) };
}

pub fn read(id: PinId) -> bool {
    // SAFETY: a read of the port's IDR
    unsafe { reg(id, IDR).read_volatile() & 1 << id.pin != 0 }
}

pub fn toggle(id: PinId) {
    // SAFETY: a read of the port's ODR
    let high = unsafe { reg(id, ODR).read_volatile() } & 1 << id.pin != 0;
    write(id, !high);
}

/// The output and input registers and mask, for the GPIO speed test.
pub fn out_reg(id: PinId) -> (*mut u32, u32) {
    (reg(id, ODR), 1 << id.pin)
}

pub fn in_reg(id: PinId) -> (*const u32, u32) {
    (reg(id, IDR) as *const u32, 1 << id.pin)
}

/// "PA0" ... "PH1" with their numbers: the pin names as constants.
/// (The UFQFPN48 has no PB11 and no PC0-PC12.)
pub const NAMES: [(&str, i64); 36] = [
    ("PA0", 0),
    ("PA1", 1),
    ("PA2", 2),
    ("PA3", 3),
    ("PA4", 4),
    ("PA5", 5),
    ("PA6", 6),
    ("PA7", 7),
    ("PA8", 8),
    ("PA9", 9),
    ("PA10", 10),
    ("PA11", 11),
    ("PA12", 12),
    ("PA13", 13),
    ("PA14", 14),
    ("PA15", 15),
    ("PB0", 16),
    ("PB1", 17),
    ("PB2", 18),
    ("PB3", 19),
    ("PB4", 20),
    ("PB5", 21),
    ("PB6", 22),
    ("PB7", 23),
    ("PB8", 24),
    ("PB9", 25),
    ("PB10", 26),
    ("PB12", 28),
    ("PB13", 29),
    ("PB14", 30),
    ("PB15", 31),
    ("PC13", 45),
    ("PC14", 46),
    ("PC15", 47),
    ("PH0", 112),
    ("PH1", 113),
];
