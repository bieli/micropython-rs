//! GPIO on ports P0-P3 (nrf-pac's secure instances: OUTSET, OUTCLR, IN,
//! DIRSET, DIRCLR, PIN_CNF). `Pin(n)`: n = port * 32 + pin (P1.08 = 40),
//! also as the XIAO's D0-D23 (Zephyr's seeed_xiao_connector.dtsi) and the
//! LEDs: LED/BLUE (P1.23), RED (P1.22), GREEN (P1.24), lit when low; the
//! user button BUTTON (P0.09).
//!
//! Taken: P1.10/P1.11 (UART20, the console, to the on-board SAMD11's USB
//! bridge), P2 (the on-board SPI flash).

use micropython_rs::Error;
use nrf_pac as pac;
use pac::gpio::vals;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

pub const BLUE: i64 = 32 + 23;
pub const RED: i64 = 32 + 22;
pub const GREEN: i64 = 32 + 24;
pub const TX: i64 = 32 + 11;
pub const RX: i64 = 32 + 10;

/// The XIAO nRF54LM20A's labels and LEDs.
pub const LABELS: &[(&str, i64)] = &[
    ("D0", 32),
    ("D1", 32 + 31),
    ("D2", 32 + 30),
    ("D3", 32 + 29),
    ("D4", 32 + 3),
    ("D5", 32 + 7),
    ("D6", 32 + 8),
    ("D7", 32 + 9),
    ("D8", 32 + 4),
    ("D9", 32 + 5),
    ("D10", 32 + 6),
    ("D11", 96),
    ("D12", 97),
    ("D13", 98),
    ("D14", 99),
    ("D15", 100),
    ("D16", 101),
    ("D17", 102),
    ("D18", 103),
    ("D19", 0),
    ("D20", 1),
    ("D21", 2),
    ("D22", 3),
    ("D23", 4),
    ("LED", BLUE),
    ("BLUE", BLUE),
    ("RED", RED),
    ("GREEN", GREEN),
    ("BUTTON", 9),
];

#[derive(Clone, Copy)]
pub struct PinId {
    port: pac::gpio::Gpio,
    pin: usize,
}

impl PinId {
    pub fn new(n: i64) -> Result<Self, Error> {
        if n == TX || n == RX || (64..96).contains(&n) {
            return Err(Error::ValueError);
        }
        Self::any(n)
    }

    pub fn any(n: i64) -> Result<Self, Error> {
        let port = match n / 32 {
            0 => pac::P0_S,
            1 => pac::P1_S,
            2 => pac::P2_S,
            3 => pac::P3_S,
            _ => return Err(Error::ValueError),
        };
        if n < 0 {
            return Err(Error::ValueError);
        }
        Ok(Self {
            port,
            pin: (n % 32) as usize,
        })
    }

    fn mask(self) -> u32 {
        1 << self.pin
    }
}

/// PIN_CNF: direction, input buffer, pull; drive standard (S0S1) or open
/// drain (S0D1: drives low, floats high).
fn configure(id: PinId, out: bool, pull: vals::Pull, open_drain: bool) {
    id.port.pin_cnf(id.pin).write(|w| {
        w.set_dir(if out {
            vals::Dir::Output
        } else {
            vals::Dir::Input
        });
        w.set_input(vals::Input::Connect);
        w.set_pull(pull);
        // Open drain: '1' disconnected (S0D1)
        w.set_drive0(vals::Drive::S);
        w.set_drive1(if open_drain {
            vals::Drive::D
        } else {
            vals::Drive::S
        });
    });
}

pub fn pin_mode(n: i64, mode: i64) -> Result<(), Error> {
    let id = PinId::new(n)?;
    match mode {
        OUT => configure(id, true, vals::Pull::Disabled, false),
        OUT_OD => configure(id, true, vals::Pull::Disabled, true),
        OUT_OD_PULLUP => configure(id, true, vals::Pull::Pullup, true),
        IN => configure(id, false, vals::Pull::Disabled, false),
        IN_PULLUP => configure(id, false, vals::Pull::Pullup, false),
        IN_PULLDOWN => configure(id, false, vals::Pull::Pulldown, false),
        _ => return Err(Error::ValueError),
    }
    Ok(())
}

/// A pin an output at `high` (for the drivers: the console's TX too).
pub fn output(n: i64, high: bool) -> Result<(), Error> {
    let id = PinId::any(n)?;
    write(id, high);
    configure(id, true, vals::Pull::Disabled, false);
    Ok(())
}

/// A pin an input with its pull-up (the console's RX).
pub fn input_pullup(n: i64) -> Result<(), Error> {
    configure(PinId::any(n)?, false, vals::Pull::Pullup, false);
    Ok(())
}

pub fn write(id: PinId, high: bool) {
    if high {
        id.port
            .outset()
            .write_value(pac::gpio::regs::Outset(id.mask()));
    } else {
        id.port
            .outclr()
            .write_value(pac::gpio::regs::Outclr(id.mask()));
    }
}

pub fn read(id: PinId) -> bool {
    id.port.in_().read().0 & id.mask() != 0
}

pub fn toggle(id: PinId) {
    let high = id.port.out().read().0 & id.mask() != 0;
    write(id, !high);
}

/// The output and input registers, for the GPIO speed test.
pub fn out_reg(id: PinId) -> (*mut u32, u32) {
    (id.port.out().as_ptr() as *mut u32, id.mask())
}

pub fn in_reg(id: PinId) -> (*const u32, u32) {
    (id.port.in_().as_ptr() as *const u32, id.mask())
}
