//! GPIO: ports A (PA0-PA15) and B (PB0-PB23), as `Pin(n)` with n 0-15 for
//! PA0-PA15 and 16-39 for PB0-PB23 (also the constants PA0 ... PB23).
//! Which exist depends on the package (CH585M QFN48: 40 GPIOs, CH585F
//! QFN32: 24, CH585C: 17, CH585D QFN20: 12); a missing one reads 0.
//!
//! Registers (datasheet "GPIO", WCH's `GPIOA_ModeCfg`): per port DIR, PIN,
//! OUT, CLR, PU, PD_DRV (pull-down for an input, 20 mA drive for an
//! output), SET; PA at 0x400010A0, PB at 0x400010C0. No open-drain mode.
//! PA8/PA9 are the console (UART1): refused.

use micropython_rs::Error;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

const PA: usize = 0x4000_10A0;
const PB: usize = 0x4000_10C0;
const DIR: usize = 0x00;
const PIN: usize = 0x04;
const OUTR: usize = 0x08;
const CLR: usize = 0x0C;
const PU: usize = 0x10;
const PD_DRV: usize = 0x14;
const SET: usize = 0x18;

/// The console's pins: PA8 (RXD1), PA9 (TXD1).
const CONSOLE: [i64; 2] = [8, 9];

/// The names scripts may use: PA0..PA15 = 0..15, PB0..PB23 = 16..39.
pub const NAMES: &[(&str, i64)] = &[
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
    ("PB11", 27),
    ("PB12", 28),
    ("PB13", 29),
    ("PB14", 30),
    ("PB15", 31),
    ("PB16", 32),
    ("PB17", 33),
    ("PB18", 34),
    ("PB19", 35),
    ("PB20", 36),
    ("PB21", 37),
    ("PB22", 38),
    ("PB23", 39),
];

#[derive(Clone, Copy)]
pub struct PinId {
    port: usize,
    mask: u32,
}

impl PinId {
    pub fn new(n: i64) -> Result<Self, Error> {
        match n {
            _ if CONSOLE.contains(&n) => Err(Error::ValueError),
            0..=15 => Ok(Self {
                port: PA,
                mask: 1 << n,
            }),
            16..=39 => Ok(Self {
                port: PB,
                mask: 1 << (n - 16),
            }),
            _ => Err(Error::ValueError),
        }
    }
}

fn reg(id: PinId, off: usize) -> *mut u32 {
    (id.port + off) as *mut u32
}

fn set_bits(id: PinId, off: usize, on: bool) {
    // SAFETY: a GPIO register of port A or B; one core, and the interrupts
    // don't touch GPIO, so the read-modify-write isn't raced
    unsafe {
        let r = reg(id, off);
        let v = r.read_volatile();
        r.write_volatile(if on { v | id.mask } else { v & !id.mask });
    }
}

pub fn pin_mode(n: i64, mode: i64) -> Result<(), Error> {
    let id = PinId::new(n)?;
    match mode {
        OUT => {
            set_bits(id, PD_DRV, false); // 5 mA
            set_bits(id, DIR, true);
        }
        IN | IN_PULLUP | IN_PULLDOWN => {
            set_bits(id, PD_DRV, mode == IN_PULLDOWN);
            set_bits(id, PU, mode == IN_PULLUP);
            set_bits(id, DIR, false);
        }
        // The CH585's GPIOs have no open-drain mode
        _ => return Err(Error::ValueError),
    }
    Ok(())
}

pub fn write(id: PinId, high: bool) {
    // SAFETY: SET and CLR take a mask (write 1 to set or clear)
    unsafe { reg(id, if high { SET } else { CLR }).write_volatile(id.mask) };
}

pub fn read(id: PinId) -> bool {
    // SAFETY: a read of the port's PIN register
    unsafe { reg(id, PIN).read_volatile() & id.mask != 0 }
}

pub fn toggle(id: PinId) {
    // SAFETY: a read of the port's OUT register
    let high = unsafe { reg(id, OUTR).read_volatile() } & id.mask != 0;
    write(id, !high);
}

/// The output register and mask, for the GPIO speed test.
pub fn out_reg(id: PinId) -> (*mut u32, u32) {
    (reg(id, OUTR), id.mask)
}

/// The input register and mask, for the GPIO speed test.
pub fn in_reg(id: PinId) -> (*const u32, u32) {
    (reg(id, PIN) as *const u32, id.mask)
}

/// PA9 an output at 1 (TXD1 idles high), PA8 an input with its pull-up.
pub fn console_pins() {
    let (rx, tx) = (
        PinId {
            port: PA,
            mask: 1 << 8,
        },
        PinId {
            port: PA,
            mask: 1 << 9,
        },
    );
    write(tx, true);
    set_bits(tx, PD_DRV, false);
    set_bits(tx, DIR, true);
    set_bits(rx, PD_DRV, false);
    set_bits(rx, PU, true);
    set_bits(rx, DIR, false);
}
