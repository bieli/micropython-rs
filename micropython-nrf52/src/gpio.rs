//! GPIO: pin numbers are port * 32 + pin (P0.00-P0.31 are 0-31, P1.00-P1.15
//! are 32-47), as MicroPython's nrf port numbers them. The modes are the
//! other boards' numbers (OUT, IN, IN_PULLUP, ...), set in PIN_CNF; the
//! input buffer stays connected for outputs, so they read back.
//!
//! Refused: P0.18, the reset pin (the board's RST pad).

use micropython_rs::Error;
use nrf52840_pac as pac;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

/// The Pro Micro labels of the nice!nano v2 (ZMK's and Zephyr's board
/// files): there are no D11, D12, D13 and D17 pins.
pub const LABELS: &[(&str, i64)] = &[
    ("D0", 8),
    ("D1", 6),
    ("D2", 17),
    ("D3", 20),
    ("D4", 22),
    ("D5", 24),
    ("D6", 32),
    ("D7", 11),
    ("D8", 36),
    ("D9", 38),
    ("D10", 9),
    ("D14", 43),
    ("D15", 45),
    ("D16", 10),
    ("D18", 47),
    ("D19", 2),
    ("D20", 29),
    ("D21", 31),
];

const RESET_PIN: i64 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinId {
    pub port: u8,
    pub pin: u8,
}

impl PinId {
    /// A usable pin: `ValueError` for no such pin or the reset pin.
    pub fn new(n: i64) -> Result<Self, Error> {
        if !(0..48).contains(&n) || n == RESET_PIN {
            return Err(Error::ValueError);
        }
        Ok(Self {
            port: (n / 32) as u8,
            pin: (n % 32) as u8,
        })
    }

    fn mask(self) -> u32 {
        1 << self.pin
    }
}

fn port(p: u8) -> &'static pac::p0::RegisterBlock {
    // SAFETY: P0's and P1's registers (the same layout); pins are set with
    // OUTSET/OUTCLR and their own PIN_CNF, so users don't disturb each other
    unsafe {
        if p == 0 {
            &*pac::P0::ptr()
        } else {
            &*pac::P1::ptr()
        }
    }
}

/// PIN_CNF: DIR (bit 0), INPUT disconnected (bit 1), PULL (bits 2-3: 1
/// down, 3 up), DRIVE (bits 8-10: 6 is S0D1, open drain).
fn cnf(mode: i64) -> Result<u32, Error> {
    Ok(match mode {
        OUT => 1,
        IN => 0,
        IN_PULLUP => 3 << 2,
        IN_PULLDOWN => 1 << 2,
        OUT_OD => 1 | 6 << 8,
        OUT_OD_PULLUP => 1 | 3 << 2 | 6 << 8,
        _ => return Err(Error::ValueError),
    })
}

pub fn pin_mode(n: i64, mode: i64) -> Result<(), Error> {
    let id = PinId::new(n)?;
    let bits = cnf(mode)?;
    // SAFETY: the pin's own PIN_CNF
    port(id.port).pin_cnf[id.pin as usize].write(|w| unsafe { w.bits(bits) });
    Ok(())
}

/// The pin's reset state: an input, disconnected (no current drawn).
#[allow(dead_code)] // peripherals give pins back (step 5)
pub fn release(id: PinId) {
    // SAFETY: the pin's own PIN_CNF
    port(id.port).pin_cnf[id.pin as usize].write(|w| unsafe { w.bits(2) });
}

pub fn write(id: PinId, high: bool) {
    let p = port(id.port);
    // SAFETY: OUTSET/OUTCLR change only the bits written as 1
    unsafe {
        if high {
            p.outset.write(|w| w.bits(id.mask()));
        } else {
            p.outclr.write(|w| w.bits(id.mask()));
        }
    }
}

pub fn toggle(id: PinId) {
    let high = port(id.port).out.read().bits() & id.mask() != 0;
    write(id, !high);
}

pub fn read(id: PinId) -> bool {
    port(id.port).in_.read().bits() & id.mask() != 0
}

/// The pin's port OUT register and its bit (`bench`'s register test).
pub fn dout_reg(id: PinId) -> (*mut u32, u32) {
    (port(id.port).out.as_ptr(), id.mask())
}

/// The pin's port IN register and its bit.
pub fn din_reg(id: PinId) -> (*const u32, u32) {
    (port(id.port).in_.as_ptr() as *const u32, id.mask())
}
