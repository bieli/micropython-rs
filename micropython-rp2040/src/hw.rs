//! The RP2040's peripherals for `board.rs`, at the register level (the
//! datasheet's addresses): pin numbers come from scripts at run time, which
//! rp2040-hal's typed pins aren't made for.
//!
//! * GPIO: SIO for levels, IO_BANK0 for functions and interrupts, PADS_BANK0
//!   for pulls and the input buffer. GP16-19 are the W5500's SPI0 and chip
//!   select, GP23 and GP24 the board's power supply and VBUS sense: scripts
//!   can't take them (`ValueError`). Its reset (GP20) and interrupt (GP21)
//!   they may (a script holding the W5500 in reset to save power;
//!   `nic.active(True)` resets it again).
//! * ADC: GP26-29 (GP29 is VSYS/3 on the board) and the temperature sensor
//!   (channel 4), 12 bits for 0-3.3 V.
//! * PWM: pin n is slice (n / 2) % 8, channel n % 2: the two channels of a
//!   slice share its frequency.
//! * I2C and SPI in software on any free pins (MicroPython's SoftI2C,
//!   SoftSPI); the hardware SPI0 is the W5500's.
//! * UART0 and UART1 (the PL011s) on their pins, received bytes kept in a
//!   ring by their interrupts.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use micropython_rs::Error;
use rp2040_hal::pac::{self, interrupt};

use crate::clock;

const SIO: usize = 0xD000_0000;
const IO_BANK0: usize = 0x4001_4000;
const PADS_BANK0: usize = 0x4001_C000;
const RESETS: usize = 0x4000_C000;
const PWM: usize = 0x4005_0000;
const ADC: usize = 0x4004_C000;
const VREG_AND_CHIP_RESET: usize = 0x4006_4000;
const WATCHDOG: usize = 0x4005_8000;
/// The atomic set and clear aliases of a peripheral register (not SIO's).
const SET: usize = 0x2000;
const CLR: usize = 0x3000;

fn reg(addr: usize) -> *mut u32 {
    addr as *mut u32
}
fn read(addr: usize) -> u32 {
    // SAFETY: a peripheral register of this module's list
    unsafe { reg(addr).read_volatile() }
}
fn write(addr: usize, v: u32) {
    // SAFETY: as `read`
    unsafe { reg(addr).write_volatile(v) }
}

pub const OUT: i64 = 1;
pub const IN: i64 = 2;
pub const IN_PULLUP: i64 = 3;
pub const IN_PULLDOWN: i64 = 4;
pub const OUT_OD: i64 = 5;
pub const OUT_OD_PULLUP: i64 = 6;

pub const LED: u32 = 25;
/// The RP2040-Zero's WS2812 RGB LED's data pin.
pub const RGB_LED: u32 = 16;

/// A GPIO scripts may use: GP0-15, 20-22, 25 (the LED) and 26-28; 29 for
/// the ADC only. On the RP2040-Zero (no W5500, no supply pins taken): all
/// of GP0-29 (GP16 is its WS2812 RGB LED).
pub fn pin(n: i64) -> Result<u32, Error> {
    match n {
        _ if cfg!(feature = "board-zero") && (0..=29).contains(&n) => Ok(n as u32),
        0..=15 | 20..=22 | 25..=28 => Ok(n as u32),
        _ => Err(Error::ValueError),
    }
}

/// GPIO `n`'s function: 5 is SIO (software), 4 PWM, 2 UART, 0x1F none.
fn funcsel(n: u32, f: u32) {
    write(IO_BANK0 + 8 * n as usize + 4, f);
}

/// PADS_BANK0.GPIOn: OD (7), IE (6), DRIVE (5:4, 1 = 4 mA), PUE (3), PDE
/// (2), SCHMITT (1), SLEWFAST (0).
fn pad(n: u32, pull_up: bool, pull_down: bool, input: bool) {
    let v = (input as u32) << 6 | 1 << 4 | (pull_up as u32) << 3 | (pull_down as u32) << 2 | 1 << 1;
    write(PADS_BANK0 + 4 + 4 * n as usize, v);
}

/// SIO's GPIO_OE_SET / _CLR, GPIO_OUT_SET / _CLR / _XOR, GPIO_IN.
fn oe(n: u32, on: bool) {
    write(SIO + if on { 0x24 } else { 0x28 }, 1 << n);
}
pub fn set(n: u32, high: bool) {
    write(SIO + if high { 0x14 } else { 0x18 }, 1 << n);
}
pub fn get(n: u32) -> bool {
    read(SIO + 0x04) & 1 << n != 0
}
pub fn toggle(n: u32) {
    write(SIO + 0x1C, 1 << n);
}

/// Open-drain pins: low drives, high lets go (the output enable carries the level).
static OPEN_DRAIN: AtomicU32 = AtomicU32::new(0);

pub fn pin_mode(n: u32, mode: i64) -> Result<(), Error> {
    ws2812_release(n);
    let (up, down) = match mode {
        IN_PULLUP | OUT_OD_PULLUP => (true, false),
        IN_PULLDOWN => (false, true),
        OUT | IN | OUT_OD => (false, false),
        _ => return Err(Error::ValueError),
    };
    let od_bit = 1u32 << n;
    let od = OPEN_DRAIN.load(Ordering::Relaxed);
    OPEN_DRAIN.store(
        if matches!(mode, OUT_OD | OUT_OD_PULLUP) {
            od | od_bit
        } else {
            od & !od_bit
        },
        Ordering::Relaxed,
    );
    pad(n, up, down, true);
    match mode {
        OUT => {
            set(n, false);
            oe(n, true);
        }
        OUT_OD | OUT_OD_PULLUP => {
            set(n, false);
            oe(n, false); // released: high through the pull-up
        }
        _ => oe(n, false),
    }
    funcsel(n, 5);
    Ok(())
}

pub fn pin_write(n: u32, high: bool) {
    if OPEN_DRAIN.load(Ordering::Relaxed) & 1 << n != 0 {
        oe(n, !high);
    } else {
        set(n, high);
    }
}

pub fn pin_toggle(n: u32) {
    if OPEN_DRAIN.load(Ordering::Relaxed) & 1 << n != 0 {
        write(SIO + 0x2C, 1 << n); // GPIO_OE_XOR
    } else {
        toggle(n);
    }
}

/// A pin back to its reset state: an input with its pull-down, no function.
pub fn release(n: u32) {
    oe(n, false);
    funcsel(n, 0x1F);
    pad(n, false, true, true);
}

/// Releases a peripheral from reset (RESETS.RESET bit `bit`) and waits for it.
fn unreset(bit: u32) {
    write(RESETS + CLR, 1 << bit);
    while read(RESETS + 0x08) & 1 << bit == 0 {}
}

// ---- pin interrupts ------------------------------------------------------------

/// Pins whose edge interrupt fired and isn't handled yet (bit per pin).
static PENDING: AtomicU32 = AtomicU32::new(0);

/// `trigger`: 1 rising, 2 falling, 3 both, 0 off (IO_BANK0's EDGE_HIGH /
/// EDGE_LOW bits, 4 bits per pin, 8 pins per register).
pub fn pin_irq(n: u32, trigger: i64) -> Result<(), Error> {
    if !(0..=3).contains(&trigger) {
        return Err(Error::ValueError);
    }
    let (r, shift) = (n as usize / 8 * 4, (n % 8) * 4);
    let edges = ((trigger as u32 & 1) << 3 | (trigger as u32 >> 1 & 1) << 2) << shift;
    cortex_m::interrupt::free(|_| {
        write(IO_BANK0 + 0x100 + r + CLR, 0xC << shift); // PROC0_INTE: off
        write(IO_BANK0 + 0x0F0 + r, 0xC << shift); // INTR: old edges cleared (W1C)
        PENDING.store(
            PENDING.load(Ordering::Relaxed) & !(1 << n),
            Ordering::Relaxed,
        );
        if edges != 0 {
            write(IO_BANK0 + 0x100 + r + SET, edges);
        }
    });
    // SAFETY: the handler below only records pins
    unsafe { pac::NVIC::unmask(pac::Interrupt::IO_IRQ_BANK0) };
    Ok(())
}

#[interrupt]
fn IO_IRQ_BANK0() {
    let mut fired = PENDING.load(Ordering::Relaxed);
    for r in 0..4 {
        // PROC0_INTS: the enabled ones that fired; cleared through INTR (W1C)
        let ints = read(IO_BANK0 + 0x120 + 4 * r);
        if ints == 0 {
            continue;
        }
        write(IO_BANK0 + 0x0F0 + 4 * r, ints & 0xCCCC_CCCC);
        for p in 0..8 {
            if ints >> (4 * p) & 0xC != 0 {
                fired |= 1 << (8 * r + p);
            }
        }
    }
    PENDING.store(fired, Ordering::Relaxed);
}

/// The pins whose interrupt fired since the last call.
pub fn irq_take() -> u32 {
    cortex_m::interrupt::free(|_| {
        let p = PENDING.load(Ordering::Relaxed);
        PENDING.store(0, Ordering::Relaxed);
        p
    })
}

pub fn irq_waiting() -> bool {
    PENDING.load(Ordering::Relaxed) != 0
}

/// Every pin interrupt off (a soft reset).
pub fn irq_reset() {
    for r in 0..4 {
        write(IO_BANK0 + 0x100 + 4 * r, 0);
        write(IO_BANK0 + 0x0F0 + 4 * r, 0xCCCC_CCCC);
    }
    PENDING.store(0, Ordering::Relaxed);
}

// ---- ADC ---------------------------------------------------------------------------

/// The ADC channel of `n`: GP26-29 (GP29: VSYS/3 on the board), or the
/// channel number itself as MicroPython's ADC(0)-ADC(4) (4: the temperature
/// sensor).
pub fn adc_channel(n: i64) -> Result<u32, Error> {
    match n {
        26..=29 => Ok(n as u32 - 26),
        0..=4 => Ok(n as u32),
        _ => Err(Error::ValueError),
    }
}

/// One 12-bit conversion of `channel` (about 2 us at 48 MHz).
pub fn adc_read(channel: u32) -> u16 {
    static READY: AtomicU32 = AtomicU32::new(0);
    if READY.load(Ordering::Relaxed) == 0 {
        unreset(0);
        // CS: EN, TS_EN (the temperature sensor's bias)
        write(ADC, 1 | 1 << 1);
        while read(ADC) & 1 << 8 == 0 {}
        READY.store(1, Ordering::Relaxed);
    }
    if channel < 4 {
        // The pad: no digital input, no pulls, no function
        let n = 26 + channel;
        funcsel(n, 0x1F);
        pad(n, false, false, false);
    }
    // CS: AINSEL (14:12), START_ONCE (2); READY (8) when done
    write(ADC, 1 | 1 << 1 | channel << 12 | 1 << 2);
    while read(ADC) & 1 << 8 == 0 {}
    (read(ADC + 0x04) & 0xFFF) as u16
}

// ---- PWM ---------------------------------------------------------------------------

/// Starts PWM on pin `n`: `freq` Hz (8 Hz to 31 MHz at 125 MHz), duty
/// 0-65535. The slice's other pin keeps its duty but takes the frequency.
pub fn pwm(n: u32, freq: u32, duty_u16: u32, sys_hz: u32) -> Result<(), Error> {
    if freq == 0 || freq > sys_hz / 4 || duty_u16 > 65535 {
        return Err(Error::ValueError);
    }
    static STARTED: AtomicU32 = AtomicU32::new(0);
    if STARTED.load(Ordering::Relaxed) == 0 {
        unreset(14);
        STARTED.store(1, Ordering::Relaxed);
    }
    let (slice, ch) = ((n / 2) % 8, n % 2);
    let base = PWM + 0x14 * slice as usize;
    // The period in clock cycles = (TOP + 1) * DIV, with DIV = INT + FRAC/16
    // (1.0-255.9375): the smallest divider that gets TOP within 16 bits
    let cycles = sys_hz as u64 * 16 / freq as u64; // in 1/16 cycles
    let div16 = cycles.div_ceil(65536).clamp(16, 0xFFF);
    let top = (cycles / div16).clamp(1, 65536) as u32 - 1;
    write(base + 0x04, div16 as u32); // DIV: INT in 11:4, FRAC in 3:0
    write(base + 0x10, top);
    let level = ((top as u64 + 1) * duty_u16 as u64 / 65535) as u32;
    let cc = read(base + 0x0C);
    let cc = if ch == 0 {
        cc & 0xFFFF_0000 | level
    } else {
        cc & 0xFFFF | level << 16
    };
    write(base + 0x0C, cc);
    write(base, 1); // CSR: EN, free-running
    pad(n, false, false, true);
    funcsel(n, 4);
    PWM_PINS.store(PWM_PINS.load(Ordering::Relaxed) | 1 << n, Ordering::Relaxed);
    Ok(())
}

/// The pins with PWM on (bit per pin).
static PWM_PINS: AtomicU32 = AtomicU32::new(0);

/// PWM off on every pin (a soft reset).
pub fn pwm_reset() {
    let pins = PWM_PINS.load(Ordering::Relaxed);
    for p in 0..30 {
        if pins & 1 << p != 0 {
            pwm_stop(p);
            release(p);
        }
    }
}

pub fn pwm_stop(n: u32) {
    let (slice, ch) = ((n / 2) % 8, n % 2);
    let base = PWM + 0x14 * slice as usize;
    let cc = read(base + 0x0C);
    let pins = PWM_PINS.load(Ordering::Relaxed) & !(1 << n);
    PWM_PINS.store(pins, Ordering::Relaxed);
    // The channel's level 0 unless another pin still uses it (GP n and n+16
    // share one); the slice off when none of its pins is left
    let same_channel = (0..30).any(|p| pins & 1 << p != 0 && (p / 2) % 8 == slice && p % 2 == ch);
    if !same_channel {
        write(
            base + 0x0C,
            if ch == 0 {
                cc & 0xFFFF_0000
            } else {
                cc & 0xFFFF
            },
        );
    }
    if !(0..30).any(|p| pins & 1 << p != 0 && (p / 2) % 8 == slice) {
        write(base, 0);
    }
    funcsel(n, 5);
    set(n, false);
    oe(n, true);
}

// ---- I2C and SPI in software -----------------------------------------------------

/// A half period of `hz`, in CPU cycles.
fn half_period(hz: u32, sys_hz: u32) -> u32 {
    (sys_hz / hz.max(1) / 2).max(1)
}

pub struct SoftI2c {
    sda: u32,
    scl: u32,
    half: u32,
}

impl SoftI2c {
    /// SDA and SCL as open drain with the internal pull-ups (an external
    /// pull-up of a few kOhm is still needed above 100 kHz).
    pub fn new(sda: u32, scl: u32, hz: u32, sys_hz: u32) -> Result<Self, Error> {
        if sda == scl {
            return Err(Error::ValueError);
        }
        for p in [sda, scl] {
            pin_mode(p, OUT_OD_PULLUP)?;
        }
        Ok(Self {
            sda,
            scl,
            half: half_period(hz, sys_hz),
        })
    }

    fn wait(&self) {
        cortex_m::asm::delay(self.half);
    }
    /// Lets SCL go high, waiting while a device stretches the clock (1 ms at most).
    fn scl_high(&self) -> Result<(), Error> {
        oe(self.scl, false);
        let start = clock::now_us();
        while !get(self.scl) {
            if clock::now_us() - start > 1000 {
                return Err(Error::IoError);
            }
        }
        Ok(())
    }
    fn sda(&self, high: bool) {
        oe(self.sda, !high);
    }

    fn start(&self) -> Result<(), Error> {
        self.sda(true);
        self.scl_high()?;
        self.wait();
        self.sda(false);
        self.wait();
        oe(self.scl, true);
        Ok(())
    }
    fn stop(&self) -> Result<(), Error> {
        self.sda(false);
        self.wait();
        self.scl_high()?;
        self.wait();
        self.sda(true);
        self.wait();
        Ok(())
    }
    /// Sends a byte; `Ok(true)` if the device acknowledged it.
    fn write_byte(&self, b: u8) -> Result<bool, Error> {
        for i in (0..8).rev() {
            self.sda(b >> i & 1 != 0);
            self.wait();
            self.scl_high()?;
            self.wait();
            oe(self.scl, true);
        }
        self.sda(true);
        self.wait();
        self.scl_high()?;
        let ack = !get(self.sda);
        self.wait();
        oe(self.scl, true);
        Ok(ack)
    }
    fn read_byte(&self, ack: bool) -> Result<u8, Error> {
        let mut b = 0u8;
        self.sda(true);
        for _ in 0..8 {
            self.wait();
            self.scl_high()?;
            b = b << 1 | get(self.sda) as u8;
            self.wait();
            oe(self.scl, true);
        }
        self.sda(!ack);
        self.wait();
        self.scl_high()?;
        self.wait();
        oe(self.scl, true);
        self.sda(true);
        Ok(b)
    }

    /// Writes `w` (if any), then reads into `r` (if any), with a repeated
    /// start between; neither: a probe. `IoError` when no device answers.
    pub fn xfer(&self, addr: u8, w: &[u8], r: &mut [u8]) -> Result<(), Error> {
        let result = (|| {
            if !w.is_empty() || r.is_empty() {
                self.start()?;
                if !self.write_byte(addr << 1)? {
                    return Err(Error::IoError);
                }
                for &b in w {
                    if !self.write_byte(b)? {
                        return Err(Error::IoError);
                    }
                }
            }
            if !r.is_empty() {
                self.start()?;
                if !self.write_byte(addr << 1 | 1)? {
                    return Err(Error::IoError);
                }
                let n = r.len();
                for (i, b) in r.iter_mut().enumerate() {
                    *b = self.read_byte(i + 1 < n)?;
                }
            }
            Ok(())
        })();
        let stopped = self.stop();
        result.and(stopped)
    }

    pub fn release(&self) {
        release(self.sda);
        release(self.scl);
    }
}

pub struct SoftSpi {
    sck: u32,
    mosi: u32,
    miso: Option<u32>,
    mode: u32,
    half: u32,
}

impl SoftSpi {
    pub fn new(
        sck: u32,
        mosi: u32,
        miso: Option<u32>,
        hz: u32,
        mode: u32,
        sys_hz: u32,
    ) -> Result<Self, Error> {
        if mode > 3 {
            return Err(Error::ValueError);
        }
        pin_mode(sck, OUT)?;
        pin_mode(mosi, OUT)?;
        if let Some(m) = miso {
            pin_mode(m, IN)?;
        }
        set(sck, mode >> 1 != 0); // the idle level (polarity)
        Ok(Self {
            sck,
            mosi,
            miso,
            mode,
            half: half_period(hz, sys_hz),
        })
    }

    /// Sends each byte of `tx` (or `fill`), keeping what comes in in `rx`.
    pub fn transfer(&self, tx: Option<&[u8]>, rx: Option<&mut [u8]>, n: usize, fill: u8) {
        let (pol, pha) = (self.mode >> 1 != 0, self.mode & 1 != 0);
        let mut rx = rx;
        for i in 0..n {
            let out = tx.map_or(fill, |t| t[i]);
            let mut inb = 0u8;
            for bit in (0..8).rev() {
                let b = out >> bit & 1 != 0;
                if !pha {
                    set(self.mosi, b);
                }
                cortex_m::asm::delay(self.half);
                set(self.sck, !pol); // first edge
                if pha {
                    set(self.mosi, b);
                } else if let Some(m) = self.miso {
                    inb = inb << 1 | get(m) as u8;
                }
                cortex_m::asm::delay(self.half);
                set(self.sck, pol); // second edge
                if pha {
                    if let Some(m) = self.miso {
                        inb = inb << 1 | get(m) as u8;
                    }
                }
            }
            if let Some(r) = rx.as_deref_mut() {
                r[i] = inb;
            }
        }
    }

    pub fn release(&self) {
        release(self.sck);
        release(self.mosi);
        if let Some(m) = self.miso {
            release(m);
        }
    }
}

// ---- UART ----------------------------------------------------------------------------

const UART_BASES: [usize; 2] = [0x4003_4000, 0x4003_8000];

/// Received bytes of a UART: written by its interrupt, read by the script.
struct Ring {
    buf: UnsafeCell<[u8; 512]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}
// SAFETY: one writer (the interrupt) and one reader, as in usb.rs
unsafe impl Sync for Ring {}
static UART_RX: [Ring; 2] = [
    Ring {
        buf: UnsafeCell::new([0; 512]),
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
    },
    Ring {
        buf: UnsafeCell::new([0; 512]),
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
    },
];

/// Which UART and which pins: UART0 TX on GP0, 12 or 28 (RX on 1, 13, 29),
/// UART1 TX on GP4 or 8 (RX on 5, 9); RX -1: transmit only.
pub fn uart_for(tx: i64, rx: i64) -> Result<(usize, u32, Option<u32>), Error> {
    let id = match tx {
        0 | 12 | 28 => 0,
        4 | 8 => 1,
        _ => return Err(Error::ValueError),
    };
    let rx = match rx {
        -1 => None,
        r if r == tx + 1 => Some(r as u32),
        _ => return Err(Error::ValueError), // RX is the pin after TX
    };
    Ok((id, tx as u32, rx))
}

/// Starts a UART: 8N1 at `baud`, the FIFOs on, an interrupt per byte and
/// on a pause.
pub fn uart_init(
    id: usize,
    tx: u32,
    rx: Option<u32>,
    baud: u32,
    peri_hz: u32,
) -> Result<(), Error> {
    if !(300..=3_000_000).contains(&baud) {
        return Err(Error::ValueError);
    }
    unreset(22 + id as u32);
    let base = UART_BASES[id];
    // The divider: 64ths of (clk_peri / 16 / baud)
    let div = 8 * peri_hz as u64 / baud as u64;
    let (ibrd, fbrd) = ((div >> 7) as u32, ((div & 0x7F) as u32).div_ceil(2));
    write(base + 0x030, 0); // CR: off while set up
    write(base + 0x024, ibrd.max(1));
    write(base + 0x028, fbrd);
    write(base + 0x02C, 3 << 5 | 1 << 4); // LCR_H: 8 bits, FIFOs on
    write(base + 0x034, 0); // IFLS: RX interrupt at 1/8 full
    write(base + 0x038, 1 << 4 | 1 << 6); // IMSC: RX and RX timeout
    write(base + 0x030, 1 | 1 << 8 | (rx.is_some() as u32) << 9); // CR: UARTEN, TXE, RXE
    UART_RX[id]
        .tail
        .store(UART_RX[id].head.load(Ordering::Relaxed), Ordering::Relaxed);
    pad(tx, false, false, true);
    funcsel(tx, 2);
    if let Some(r) = rx {
        pad(r, true, false, true);
        funcsel(r, 2);
    }
    // SAFETY: the handlers below only fill the rings
    unsafe {
        pac::NVIC::unmask(if id == 0 {
            pac::Interrupt::UART0_IRQ
        } else {
            pac::Interrupt::UART1_IRQ
        })
    };
    Ok(())
}

fn uart_irq(id: usize) {
    let base = UART_BASES[id];
    let ring = &UART_RX[id];
    // FR: RXFE (4) set when the FIFO is empty
    while read(base + 0x018) & 1 << 4 == 0 {
        let b = read(base) as u8;
        let head = ring.head.load(Ordering::Relaxed);
        let next = (head + 1) % 512;
        if next != ring.tail.load(Ordering::Acquire) {
            // SAFETY: the free slot at head belongs to the writer
            unsafe { (*ring.buf.get())[head] = b };
            ring.head.store(next, Ordering::Release);
        }
    }
}

#[interrupt]
fn UART0_IRQ() {
    uart_irq(0);
}

#[interrupt]
fn UART1_IRQ() {
    uart_irq(1);
}

pub fn uart_write(id: usize, data: &[u8]) {
    let base = UART_BASES[id];
    for &b in data {
        // FR: TXFF (5) while the FIFO is full
        while read(base + 0x018) & 1 << 5 != 0 {}
        write(base, b as u32);
    }
}

pub fn uart_read(id: usize) -> Option<u8> {
    let ring = &UART_RX[id];
    let tail = ring.tail.load(Ordering::Relaxed);
    if tail == ring.head.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: the slot at tail was published by the interrupt
    let b = unsafe { (*ring.buf.get())[tail] };
    ring.tail.store((tail + 1) % 512, Ordering::Release);
    Some(b)
}

pub fn uart_any(id: usize) -> usize {
    let ring = &UART_RX[id];
    (ring.head.load(Ordering::Acquire) + 512 - ring.tail.load(Ordering::Relaxed)) % 512
}

pub fn uart_off(id: usize) {
    write(UART_BASES[id] + 0x038, 0);
    write(UART_BASES[id] + 0x030, 0);
}

// ---- reset cause, the flash's ID -------------------------------------------------

pub const PWRON_RESET: i64 = 1;
pub const HARD_RESET: i64 = 2;
pub const WDT_RESET: i64 = 3;
pub const SOFT_RESET: i64 = 5;

/// What machine.reset() leaves in the watchdog's SCRATCH0 (kept over every
/// reset but a power-on one): the next boot is a soft reset.
const SOFT_MAGIC: u32 = 0x50F7_C0DE;
/// What wdt_enable() leaves in SCRATCH1: a watchdog timeout then is the
/// script's (WATCHDOG.REASON alone isn't enough: it stays from the last
/// watchdog reset, the boot ROM's included, over a software reset).
const WDT_MAGIC: u32 = 0x3D7A_11E0;
/// The boot ROM's watchdog-reboot record: SCRATCH5 = SCRATCH7 (the entry)
/// XOR -0xB007C0D3 (it starts the new firmware after `picotool load -x`).
const ROM_REBOOT_MAGIC: u32 = 0xB007_C0D3;

/// CHIP_RESET, WATCHDOG.REASON and SCRATCH0-7 as they were at boot (lscpu).
pub static mut RESET_RAW: [u32; 10] = [0; 10];

/// Why the chip started, read once at boot (our scratch words are cleared
/// after, so nothing is seen twice).
pub fn reset_cause_at_boot() -> i64 {
    let mut raw = [0u32; 10];
    raw[0] = read(VREG_AND_CHIP_RESET + 0x08);
    raw[1] = read(WATCHDOG + 0x08);
    for (i, r) in raw[2..].iter_mut().enumerate() {
        *r = read(WATCHDOG + 0x0C + 4 * i);
    }
    // SAFETY: written once, here, before anything reads it
    unsafe { *core::ptr::addr_of_mut!(RESET_RAW) = raw };
    let (chip, reason, scratch) = (raw[0], raw[1], &raw[2..]);
    for i in [0, 1, 5, 6, 7] {
        write(WATCHDOG + 0x0C + 4 * i, 0);
    }
    let rom_reboot = scratch[7] != 0 && scratch[5] == scratch[7] ^ ROM_REBOOT_MAGIC.wrapping_neg();
    // CHIP_RESET (HAD_POR 8, HAD_RUN 16) only changes at a chip-level reset:
    // after a watchdog or software reset it still shows the one before, so
    // the scratch words come first
    if scratch[0] == CRASH_MAGIC {
        // SAFETY: written once, here, before anything reads it
        unsafe { *core::ptr::addr_of_mut!(CRASHED) = true };
        HARD_RESET
    } else if scratch[0] == SOFT_MAGIC {
        SOFT_RESET
    } else if reason & 1 != 0 && scratch[1] == WDT_MAGIC {
        WDT_RESET
    } else if rom_reboot || chip & 1 << 16 != 0 {
        HARD_RESET
    } else if chip & 1 << 8 != 0 {
        PWRON_RESET
    } else {
        HARD_RESET
    }
}

/// What a crash (a panic, a fault) leaves in SCRATCH0 before it resets: the
/// next boot reports a hard reset, and lscpu "crash" (without it the sticky
/// CHIP_RESET made it look like a power on).
const CRASH_MAGIC: u32 = 0xC0DE_DEAD;
/// The boot found the crash mark.
pub static mut CRASHED: bool = false;

/// Marks the coming reset as a crash's (from the panic and fault handlers).
pub fn crash_mark() {
    write(WATCHDOG + 0x0C, CRASH_MAGIC);
}

/// wdt_enable(): marks that a watchdog timeout is the script's.
pub fn wdt_armed() {
    write(WATCHDOG + 0x10, WDT_MAGIC);
}

/// Resets the chip; the next boot reports SOFT_RESET.
pub fn soft_reset() -> ! {
    write(WATCHDOG + 0x0C, SOFT_MAGIC);
    cortex_m::peripheral::SCB::sys_reset()
}

/// The flash chip's 64-bit unique ID (MicroPython's machine.unique_id() on
/// the RP2040), read once (the flash leaves execute-in-place meanwhile).
pub fn flash_unique_id() -> [u8; 8] {
    static mut ID: Option<[u8; 8]> = None;
    // SAFETY: the ID is read with the interrupts off (nothing runs from
    // flash meanwhile; the other core is never started)
    unsafe {
        if let Some(id) = *core::ptr::addr_of!(ID) {
            return id;
        }
        let mut id = [0u8; 8];
        cortex_m::interrupt::free(|_| crate::flash::flash::flash_unique_id(&mut id, true));
        *core::ptr::addr_of_mut!(ID) = Some(id);
        id
    }
}

/// The flash's JEDEC ID (manufacturer, type, capacity).
pub fn flash_jedec_id() -> u32 {
    // SAFETY: as flash_unique_id
    cortex_m::interrupt::free(|_| unsafe { crate::flash::flash::flash_jedec_id(true) })
}

/// The temperature sensor in tenths of a degree (the datasheet's formula:
/// 27 - (V - 0.706) / 0.001721).
pub fn temp_decidegrees() -> i64 {
    let raw = adc_read(4) as i64;
    let mv10 = raw * 33_000 / 4095; // in 0.1 mV
    270 - (mv10 - 7_060) * 1000 / 1721
}

// ---- WS2812 (NeoPixel) LEDs through PIO0 -----------------------------------------
//
// State machine 0 of PIO0 runs the Pico SDK's ws2812 program (pico-examples
// ws2812.pio, assembled: T1 = 2, T2 = 5, T3 = 3 cycles, one side-set pin):
// 10 PIO cycles per bit, the clock divided to 8 MHz (800 kbit/s). Each
// 24-bit colour goes into the TX FIFO left-aligned (autopull at 24 bits,
// shifting left); the pin idles low between colours, so a pause of 50 us
// latches them. On the RP2040-Zero the LED is GP16.

const PIO0: usize = 0x5020_0000;
const WS2812_PROGRAM: [u32; 4] = [
    0x6221, // out x, 1        side 0 [2]
    0x1123, // jmp !x, 3       side 1 [1]
    0x1400, // jmp 0           side 1 [4]
    0xA442, // nop             side 0 [4]
];
static mut WS2812_PIN: Option<u32> = None;

/// PIO0's state machine 0 set up for WS2812 data on `n`.
fn ws2812_setup(n: u32, sys_hz: u32) {
    unreset(10); // PIO0
    write(PIO0, 0); // CTRL: state machines off
    for (i, &w) in WS2812_PROGRAM.iter().enumerate() {
        write(PIO0 + 0x048 + 4 * i, w); // INSTR_MEM
    }
    // SM0_CLKDIV: sys / (800 kHz * 10), 8 fraction bits
    let div256 = (sys_hz as u64 * 256 / 8_000_000) as u32;
    write(PIO0 + 0x0C8, (div256 >> 8) << 16 | (div256 & 0xFF) << 8);
    // SM0_EXECCTRL: wrap top 3, bottom 0, side-set not optional
    write(PIO0 + 0x0CC, 3 << 12);
    // SM0_SHIFTCTRL: TX FIFO joined (8 deep), autopull at 24 bits, shift left
    write(PIO0 + 0x0D0, 1 << 30 | 24 << 25 | 1 << 17);
    // SM0_PINCTRL: one side-set pin at n; SET's one pin at n (for its pindir)
    write(PIO0 + 0x0DC, 1 << 29 | 1 << 26 | n << 10 | n << 5);
    // The pin: PIO0's (function 6), an output driving 4 mA
    pad(n, false, false, false);
    funcsel(n, 6);
    write(PIO0 + 0x0D8, 0xE081); // SM0_INSTR: set pindirs, 1 (side 0)
    write(PIO0 + 0x0D8, 0x0000); // jmp 0
    write(PIO0, 1); // SM0 on
                    // SAFETY: only the interpreter's thread uses it
    unsafe { *core::ptr::addr_of_mut!(WS2812_PIN) = Some(n) };
}

/// Sends `grb` (3 bytes per LED: green, red, blue) to the WS2812s on `pin`,
/// then waits for them to latch.
pub fn ws2812_write(pin_n: i64, grb: &[u8], sys_hz: u32) -> Result<(), Error> {
    let n = pin(pin_n)?;
    // SAFETY: only the interpreter's thread uses it
    if unsafe { *core::ptr::addr_of!(WS2812_PIN) } != Some(n) {
        ws2812_setup(n, sys_hz);
    }
    for c in grb.chunks(3) {
        let word = (c[0] as u32) << 24
            | (*c.get(1).unwrap_or(&0) as u32) << 16
            | (*c.get(2).unwrap_or(&0) as u32) << 8;
        // FSTAT.TXFULL for SM0 (bit 16)
        while read(PIO0 + 0x004) & 1 << 16 != 0 {}
        write(PIO0 + 0x010, word); // TXF0
    }
    // FSTAT.TXEMPTY (bit 24), then the last bits out and the latch pause
    while read(PIO0 + 0x004) & 1 << 24 == 0 {}
    crate::clock::delay_us(60);
    Ok(())
}

/// Lets go of a pin PIO0 had (pin_mode on it afterwards makes it SIO's).
pub fn ws2812_release(n: u32) {
    // SAFETY: only the interpreter's thread uses it
    unsafe {
        if *core::ptr::addr_of!(WS2812_PIN) == Some(n) {
            write(PIO0, 0);
            *core::ptr::addr_of_mut!(WS2812_PIN) = None;
        }
    }
}
