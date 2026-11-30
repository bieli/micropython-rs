//! GPIO (ST's GPIO_TypeDef: MODER, OTYPER, OSPEEDR, PUPDR, IDR, ODR,
//! BSRR, LCKR, AFR[2], BRR) on ports A, B, C, E and H (the UFQFPN48's).
//! `Pin(n)`: n = port * 16 + pin (PA0 = 0, PB0 = 16, PC0 = 32, PE0 = 64,
//! PH0 = 112), also as the constants PA0 ... PH15 and the XIAO's D0-D14,
//! D18, LED.
//!
//! Taken: PA9/PA10 (D6/D7, the console's USART1), PA11/PA12 (USB). The
//! FDCAN pins become CAN's when `CAN(...)` starts that bus.

use micropython_rs::Error;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

const RCC_AHB2ENR: *mut u32 = 0x4402_0C8C as *mut u32;
/// GPIOA_BASE = AHB2PERIPH_BASE (0x42020000); 0x400 per port.
const GPIO_BASE: usize = 0x4202_0000;
const MODER: usize = 0x00;
const OTYPER: usize = 0x04;
const OSPEEDR: usize = 0x08;
const PUPDR: usize = 0x0C;
const IDR: usize = 0x10;
const ODR: usize = 0x14;
const BSRR: usize = 0x18;
const AFRL: usize = 0x20;

/// Ports on this package: A (0), B (1), C (2), E (4), H (7).
const PORTS: [usize; 5] = [0, 1, 2, 4, 7];

/// The console's and USB's pins, refused to scripts.
const TAKEN: [i64; 4] = [9, 10, 11, 12];

/// XIAO STM32C5's labels (the Zephyr board's pin map) and the LED.
pub const LABELS: &[(&str, i64)] = &[
    ("D0", 0),   // PA0
    ("D1", 1),   // PA1
    ("D2", 2),   // PA2
    ("D3", 3),   // PA3
    ("D4", 23),  // PB7 (I2C1 SDA)
    ("D5", 22),  // PB6 (I2C1 SCL)
    ("D6", 9),   // PA9 (USART1 TX: the console)
    ("D7", 10),  // PA10 (USART1 RX: the console)
    ("D8", 66),  // PE2 (SPI3 SCK)
    ("D9", 16),  // PB0 (SPI3 MISO)
    ("D10", 31), // PB15 (SPI3 MOSI)
    ("D11", 24), // PB8 (FDCAN1 RX)
    ("D12", 25), // PB9 (FDCAN1 TX)
    ("D13", 21), // PB5 (FDCAN2 RX, the transceiver)
    ("D14", 29), // PB13 (FDCAN2 TX, the transceiver)
    ("D18", 30), // PB14 (the CAN transceiver's standby)
    ("LED", 28), // PB12, green, lit when low
];

#[derive(Clone, Copy)]
pub struct PinId {
    base: usize,
    pin: u32,
}

impl PinId {
    pub fn new(n: i64) -> Result<Self, Error> {
        if TAKEN.contains(&n) {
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

/// The port's clock on (RCC_AHB2ENR: GPIOAEN is bit 0, one bit per port).
fn enable(id: PinId) {
    let port = (id.base - GPIO_BASE) / 0x400;
    // SAFETY: RCC_AHB2ENR, read-modify-write of this port's bit
    unsafe { RCC_AHB2ENR.write_volatile(RCC_AHB2ENR.read_volatile() | 1 << port) };
    // Two AHB cycles before the port's registers answer (RM: "delay after
    // an RCC peripheral clock enabling")
    // SAFETY: a read back of the same register
    let _ = unsafe { RCC_AHB2ENR.read_volatile() };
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

/// "PA0" ... "PH15" with their numbers: the pin names as constants.
pub const NAMES: [(&str, i64); 80] = {
    let mut all = [("", 0i64); 80];
    let mut i = 0;
    while i < 80 {
        all[i] = (NAME_TABLE[i], PORTS[i / 16] as i64 * 16 + (i % 16) as i64);
        i += 1;
    }
    all
};

const NAME_TABLE: [&str; 80] = [
    "PA0", "PA1", "PA2", "PA3", "PA4", "PA5", "PA6", "PA7", "PA8", "PA9", "PA10", "PA11", "PA12",
    "PA13", "PA14", "PA15", "PB0", "PB1", "PB2", "PB3", "PB4", "PB5", "PB6", "PB7", "PB8", "PB9",
    "PB10", "PB11", "PB12", "PB13", "PB14", "PB15", "PC0", "PC1", "PC2", "PC3", "PC4", "PC5",
    "PC6", "PC7", "PC8", "PC9", "PC10", "PC11", "PC12", "PC13", "PC14", "PC15", "PE0", "PE1",
    "PE2", "PE3", "PE4", "PE5", "PE6", "PE7", "PE8", "PE9", "PE10", "PE11", "PE12", "PE13", "PE14",
    "PE15", "PH0", "PH1", "PH2", "PH3", "PH4", "PH5", "PH6", "PH7", "PH8", "PH9", "PH10", "PH11",
    "PH12", "PH13", "PH14", "PH15",
];
