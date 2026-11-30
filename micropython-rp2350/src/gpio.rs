//! GPIO through the RP2350's SIO, IO_BANK0 and PADS_BANK0 (rp235x-pac,
//! from Raspberry Pi's SVD): GP0-GP29 (the RP2350A), `Pin(n)` = GPn, also as
//! the XIAO's D0-D10, LED (GP25, the yellow user LED, lit when low) and
//! RGB (GP22, the WS2812's data).
//!
//! The RP2350's pads have an isolation latch (PADS_BANK0 GPIOn.ISO, set
//! after reset): a pin is configured, then ISO cleared, as the datasheet
//! says (section 9.7). With the `uart-console` feature, GP0/GP1 (D6/D7)
//! are the console's: refused.

use micropython_rs::Error;
use rp235x_hal::pac;

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

pub const LED: i64 = 25;

/// The XIAO RP2350's labels (Zephyr's seeed_xiao_connector.dtsi).
pub const LABELS: &[(&str, i64)] = &[
    ("D0", 26),
    ("D1", 27),
    ("D2", 28),
    ("D3", 5),
    ("D4", 6),
    ("D5", 7),
    ("D6", 0),
    ("D7", 1),
    ("D8", 2),
    ("D9", 4),
    ("D10", 3),
    ("LED", LED),
    ("RGB", 22),
];

#[derive(Clone, Copy)]
pub struct PinId(u32);

impl PinId {
    pub fn new(n: i64) -> Result<Self, Error> {
        if cfg!(feature = "uart-console") && (n == 0 || n == 1) {
            return Err(Error::ValueError);
        }
        Self::any(n)
    }

    pub fn any(n: i64) -> Result<Self, Error> {
        match n {
            0..=29 => Ok(Self(n as u32)),
            _ => Err(Error::ValueError),
        }
    }

    fn mask(self) -> u32 {
        1 << self.0
    }
}

fn sio() -> &'static pac::sio::RegisterBlock {
    // SAFETY: SIO's GPIO registers are set/clear/xor (no read-modify-write);
    // one core runs
    unsafe { &*pac::SIO::ptr() }
}

/// The pin to `funcsel` (5: SIO, 2: UART) with its pad set: input enabled,
/// `pull` (0 none, 1 up, 2 down), then the isolation latch released.
pub fn function(id: PinId, funcsel: u8, pull: u8) {
    // SAFETY: IO_BANK0 and PADS_BANK0's registers for this pin only
    unsafe {
        let pads = &*pac::PADS_BANK0::ptr();
        let io = &*pac::IO_BANK0::ptr();
        pads.gpio(id.0 as usize).modify(|_, w| {
            w.ie()
                .set_bit()
                .od()
                .clear_bit()
                .pue()
                .bit(pull == 1)
                .pde()
                .bit(pull == 2)
        });
        io.gpio(id.0 as usize)
            .gpio_ctrl()
            .write(|w| w.funcsel().bits(funcsel));
        pads.gpio(id.0 as usize).modify(|_, w| w.iso().clear_bit());
    }
}

/// Open drain: the output enable follows the value (low drives, high
/// floats); these pins are remembered.
static mut OPEN_DRAIN: u32 = 0;

fn od_pins() -> u32 {
    // SAFETY: only the interpreter's thread uses it
    unsafe { *core::ptr::addr_of!(OPEN_DRAIN) }
}

pub fn pin_mode(n: i64, mode: i64) -> Result<(), Error> {
    let id = PinId::new(n)?;
    let (pull, out, od) = match mode {
        OUT => (0, true, false),
        OUT_OD => (0, true, true),
        OUT_OD_PULLUP => (1, true, true),
        IN => (0, false, false),
        IN_PULLUP => (1, false, false),
        IN_PULLDOWN => (2, false, false),
        _ => return Err(Error::ValueError),
    };
    // SAFETY: only the interpreter's thread uses it
    unsafe {
        let p = &mut *core::ptr::addr_of_mut!(OPEN_DRAIN);
        *p = if od { *p | id.mask() } else { *p & !id.mask() };
    }
    if !out {
        // SAFETY: GPIO_OE_CLR: only this pin's bit
        sio().gpio_oe_clr().write(|w| unsafe { w.bits(id.mask()) });
    } else if od {
        sio().gpio_out_clr().write(|w| unsafe { w.bits(id.mask()) });
        sio().gpio_oe_clr().write(|w| unsafe { w.bits(id.mask()) });
    } else {
        sio().gpio_oe_set().write(|w| unsafe { w.bits(id.mask()) });
    }
    function(id, 5, pull);
    Ok(())
}

pub fn write(id: PinId, high: bool) {
    let m = id.mask();
    if od_pins() & m != 0 {
        // Open drain: low drives, high releases
        if high {
            sio().gpio_oe_clr().write(|w| unsafe { w.bits(m) });
        } else {
            sio().gpio_oe_set().write(|w| unsafe { w.bits(m) });
        }
    } else if high {
        sio().gpio_out_set().write(|w| unsafe { w.bits(m) });
    } else {
        sio().gpio_out_clr().write(|w| unsafe { w.bits(m) });
    }
}

pub fn read(id: PinId) -> bool {
    sio().gpio_in().read().bits() & id.mask() != 0
}

pub fn toggle(id: PinId) {
    let m = id.mask();
    if od_pins() & m != 0 {
        sio().gpio_oe_xor().write(|w| unsafe { w.bits(m) });
    } else {
        sio().gpio_out_xor().write(|w| unsafe { w.bits(m) });
    }
}

/// The LED (GP25, lit when low) an output, on or off.
pub fn led(on: bool) {
    let id = PinId(LED as u32);
    write(id, !on);
    sio().gpio_oe_set().write(|w| unsafe { w.bits(id.mask()) });
    function(id, 5, 0);
}

/// The output and input registers, for the GPIO speed test (it writes
/// GPIO_OUT read-modify-write).
pub fn out_reg(id: PinId) -> (*mut u32, u32) {
    (sio().gpio_out().as_ptr(), id.mask())
}

pub fn in_reg(id: PinId) -> (*const u32, u32) {
    (sio().gpio_in().as_ptr() as *const u32, id.mask())
}
