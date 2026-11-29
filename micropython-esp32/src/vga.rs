//! VGA output on the ESP32 from GPIO pins and resistors: I2S1 in its 8-bit
//! parallel (LCD) mode streams one byte per pixel from a framebuffer, by
//! DMA, without the CPU. The byte's bits drive the pins:
//!
//! | bit | 0    | 1    | 2    | 3    | 4    | 5    | 6     | 7     |
//! |-----|------|------|------|------|------|------|-------|-------|
//! |     | R lo | R hi | G lo | G hi | B lo | B hi | HSYNC | VSYNC |
//! | pin | 26   | 25   | 32   | 27   | 13   | 33   | 17    | 15    |
//!
//! Each colour's two pins go through 1 kOhm (lo) and 470 Ohm (hi) to the
//! VGA connector's colour pin (1, 2, 3): with the monitor's 75 Ohm, 0, 0.23,
//! 0.45 or 0.63 V. The syncs go straight (or through 100 Ohm) to pins 13
//! and 14. Wiring only the "hi" pins (with 270 Ohm) gives 8 colours.
//!
//! The timing is VGA 640x480 at 60 Hz with every pixel doubled: 320x240.
//! The pixel clock is 160 MHz / (2 * DIV): 13.333 MHz, an integer divider,
//! so the pixels don't jitter. A line is 424 clocks (31.8 us, 31.45 kHz), a frame 525 lines
//! (59.9 Hz): within 0.1 % of the standard 31.469 kHz / 59.94 Hz.
//!
//! The DMA runs a ring of descriptors that never ends (the owner bit isn't
//! checked): per visible line the framebuffer's row (each row twice, or 4
//! times) and a shared tail with the right border, front porch, HSYNC pulse,
//! back porch and left border; 10 + 33 blank lines and 2 VSYNC lines around
//! them. Syncs are negative (640x480's): their bits are 1 except in a pulse.
//!
//! Memory: the framebuffer (75 KB) and the 1005 descriptors (12 KB) go
//! mostly into `dram2`; the TTGO's main stack is 74 KB with them. Not with
//! Wi-Fi: its heap and driver leave the stack at 52 KB, and the firmware
//! overflowed it while booting (the ESP32-S3 with PSRAM is the board for
//! both).
//!
//! The I2S bus sends bytes swapped in 16-bit halves (A B C D goes out as
//! C D A B), so stream byte `i` is stored at `i ^ 2` (`SWAP`).

use core::sync::atomic::{AtomicBool, Ordering};

use esp_hal::dma::{
    BurstConfig, DmaDescriptor, DmaTxBuffer, Owner, Preparation, TransferDirection,
};
use esp_hal::gpio::{AnyPin, NoPin};
use esp_hal::i2s::parallel::{I2sParallel, I2sParallelTransfer, TxEightBits};
use esp_hal::time::Rate;
use esp_hal::Blocking;

mod geometry {
    pub const WIDTH: usize = 320;
    pub const HEIGHT: usize = 240;
    /// Each framebuffer row is this many lines.
    pub const REPEAT: usize = 2;
    /// 160 MHz / (2 * DIV): 13.333 MHz.
    pub const DIV: u32 = 6;
    /// Right border, front porch, HSYNC, back porch, left border (pixel clocks).
    pub const TAIL: [usize; 5] = [8, 12, 52, 24, 8];
}

use geometry::{DIV, REPEAT, TAIL};
pub use geometry::{HEIGHT, WIDTH};

/// Stream byte `i` is at `i ^ SWAP` in memory.
pub const SWAP: usize = 2;
/// The pins, bit 0 first (see the module docs).
pub const PINS: [u8; 8] = [26, 25, 32, 27, 13, 33, 17, 15];
pub const HSYNC_BIT: u8 = 1 << 6;
pub const VSYNC_BIT: u8 = 1 << 7;
/// A black pixel with both syncs idle (high).
pub const BLACK: u8 = HSYNC_BIT | VSYNC_BIT;

const TAIL_LEN: usize = TAIL[0] + TAIL[1] + TAIL[2] + TAIL[3] + TAIL[4];
const LINE_LEN: usize = WIDTH + TAIL_LEN;
const VISIBLE_LINES: usize = HEIGHT * REPEAT; // 480
const FRONT_PORCH_LINES: usize = 10;
const VSYNC_LINES: usize = 2;
const BACK_PORCH_LINES: usize = 33;
const DESCRIPTORS: usize = VISIBLE_LINES * 2 + FRONT_PORCH_LINES + VSYNC_LINES + BACK_PORCH_LINES;

const _: () = assert!(
    WIDTH % 4 == 0 && TAIL_LEN % 4 == 0,
    "DMA buffers in whole words"
);
const _: () = assert!(VISIBLE_LINES == 480);

/// Word-aligned byte buffers (DMA reads whole words).
#[repr(C, align(4))]
struct Words<const N: usize>([u8; N]);

static mut FRAMEBUFFER: Words<{ WIDTH * HEIGHT }> = Words([BLACK; WIDTH * HEIGHT]);
/// The tail of a visible or blank line (syncs as in the module docs) and of
/// a VSYNC line (VSYNC low throughout, HSYNC pulses as usual).
static mut TAIL_NORMAL: Words<TAIL_LEN> = Words([0; TAIL_LEN]);
static mut TAIL_VSYNC: Words<TAIL_LEN> = Words([0; TAIL_LEN]);
/// Whole blank and VSYNC lines (pixels black).
static mut BLANK_LINE: Words<LINE_LEN> = Words([0; LINE_LEN]);
static mut VSYNC_LINE: Words<LINE_LEN> = Words([0; LINE_LEN]);
static mut RING: [DmaDescriptor; DESCRIPTORS] = [DmaDescriptor::EMPTY; DESCRIPTORS];

static RUNNING: AtomicBool = AtomicBool::new(false);

/// The descriptor ring as a DMA buffer that loops forever.
struct Ring(*mut DmaDescriptor);

// SAFETY: the descriptors and the buffers they point to are statics that
// stay valid for the whole program; the DMA never writes them back
unsafe impl DmaTxBuffer for Ring {
    type View = Ring;
    type Final = Ring;

    fn prepare(&mut self) -> Preparation {
        Preparation {
            start: self.0,
            direction: TransferDirection::Out,
            burst_transfer: BurstConfig::default(),
            // The ring has no end: the DMA must not stop at an owner bit
            check_owner: Some(false),
            auto_write_back: false,
        }
    }

    fn into_view(self) -> Ring {
        self
    }

    fn from_view(view: Ring) -> Ring {
        view
    }
}

static mut TRANSFER: Option<I2sParallelTransfer<'static, Ring, Blocking>> = None;

/// Stores stream bytes in memory order (see `SWAP`).
fn put(buf: &mut [u8], stream: impl Iterator<Item = u8>) {
    for (i, b) in stream.enumerate() {
        buf[i ^ SWAP] = b;
    }
}

/// A line tail's stream bytes; `vsync`: VSYNC low throughout.
fn tail_bytes(vsync: bool) -> impl Iterator<Item = u8> {
    let idle = if vsync { HSYNC_BIT } else { BLACK };
    let pulse = idle & !HSYNC_BIT;
    (0..TAIL_LEN).map(move |i| {
        let sync_from = TAIL[0] + TAIL[1];
        if (sync_from..sync_from + TAIL[2]).contains(&i) {
            pulse
        } else {
            idle
        }
    })
}

fn descriptor(d: &mut DmaDescriptor, buf: *mut u8, len: usize, next: *mut DmaDescriptor) {
    d.set_size(len);
    d.set_length(len);
    d.set_owner(Owner::Dma);
    d.set_suc_eof(false);
    d.buffer = buf;
    d.next = next;
}

/// Builds the sync buffers and the descriptor ring (once; idempotent).
fn build_ring() -> *mut DmaDescriptor {
    // SAFETY: the statics are only touched here while the DMA is stopped
    unsafe {
        let tail = &mut (*core::ptr::addr_of_mut!(TAIL_NORMAL)).0;
        put(tail, tail_bytes(false));
        let tail_vs = &mut (*core::ptr::addr_of_mut!(TAIL_VSYNC)).0;
        put(tail_vs, tail_bytes(true));
        let blank = &mut (*core::ptr::addr_of_mut!(BLANK_LINE)).0;
        put(blank, (0..WIDTH).map(|_| BLACK).chain(tail_bytes(false)));
        let vs = &mut (*core::ptr::addr_of_mut!(VSYNC_LINE)).0;
        put(vs, (0..WIDTH).map(|_| HSYNC_BIT).chain(tail_bytes(true)));

        let ring = &mut *core::ptr::addr_of_mut!(RING);
        let base = ring.as_mut_ptr();
        let fb = (*core::ptr::addr_of_mut!(FRAMEBUFFER)).0.as_mut_ptr();
        let mut i = 0;
        let next = |i: usize| base.add((i + 1) % DESCRIPTORS);
        for line in 0..VISIBLE_LINES {
            let row = fb.add(line / REPEAT * WIDTH);
            descriptor(&mut ring[i], row, WIDTH, next(i));
            i += 1;
            descriptor(&mut ring[i], tail.as_mut_ptr(), TAIL_LEN, next(i));
            i += 1;
        }
        for _ in 0..FRONT_PORCH_LINES {
            descriptor(&mut ring[i], blank.as_mut_ptr(), LINE_LEN, next(i));
            i += 1;
        }
        for _ in 0..VSYNC_LINES {
            descriptor(&mut ring[i], vs.as_mut_ptr(), LINE_LEN, next(i));
            i += 1;
        }
        for _ in 0..BACK_PORCH_LINES {
            descriptor(&mut ring[i], blank.as_mut_ptr(), LINE_LEN, next(i));
            i += 1;
        }
        debug_assert_eq!(i, DESCRIPTORS);
        base
    }
}

/// The framebuffer: `WIDTH * HEIGHT` bytes, row by row, each pixel at
/// `x ^ SWAP` within its row. The DMA reads it continuously.
pub fn framebuffer() -> &'static mut [u8] {
    // SAFETY: one user (the vga module); the DMA only reads it, and a byte
    // written while it's being sent shows up a frame later at worst
    unsafe { &mut (*core::ptr::addr_of_mut!(FRAMEBUFFER)).0 }
}

pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// Starts the output (I2S1 and its DMA channel; nothing else in the
/// firmware uses them). Already running: nothing to do.
pub fn start() {
    if running() {
        return;
    }
    let ring = build_ring();
    // SAFETY: I2S1, its DMA channel and the 8 pins are only used here (the
    // board's pin functions refuse the VGA pins while it runs)
    unsafe {
        let pins = PINS.map(|p| AnyPin::steal(p));
        let [d0, d1, d2, d3, d4, d5, d6, d7] = pins;
        let bus = TxEightBits::new(d0, d1, d2, d3, d4, d5, d6, d7);
        let i2s = I2sParallel::new(
            esp_hal::peripherals::I2S1::steal(),
            esp_hal::peripherals::DMA_I2S1::steal(),
            Rate::from_mhz(13),
            bus,
            NoPin,
        );
        // The pixel clock from integer dividers only: CLKM = 160 MHz / DIV,
        // no fraction (div_b 0, div_a 1), the bit clock half of it
        let regs = esp_hal::peripherals::I2S1::regs();
        regs.clkm_conf()
            .modify(|r, w| w.bits(r.bits() & !0x000F_FFFF | DIV | 1 << 14));
        regs.sample_rate_conf()
            .modify(|_, w| w.tx_bck_div_num().bits(2));
        match i2s.send(Ring(ring)) {
            Ok(t) => {
                *core::ptr::addr_of_mut!(TRANSFER) = Some(t);
                RUNNING.store(true, Ordering::Relaxed);
            }
            Err(_) => {}
        }
    }
}

/// Stops the output and gives the pins back as plain GPIO inputs (a
/// script's `Pin()` on one of them works again: found by the hardware
/// regression tests, where a pin still routed to I2S read back 0).
pub fn stop() {
    if !running() {
        return;
    }
    // SAFETY: dropping the transfer stops the DMA and I2S1; then each pad is
    // reset to GPIO (Flex::new disconnects it from I2S1's signal)
    unsafe {
        *core::ptr::addr_of_mut!(TRANSFER) = None;
        for p in PINS {
            let mut pin = esp_hal::gpio::Flex::new(AnyPin::steal(p));
            pin.set_output_enable(false);
        }
    }
    RUNNING.store(false, Ordering::Relaxed);
}

/// The line the DMA is sending (0-479 visible, 480-524 blanking), from the
/// descriptor I2S1's DMA is on.
pub fn current_line() -> usize {
    let regs = esp_hal::peripherals::I2S1::regs();
    let at = regs.outlink_dscr().read().bits() as usize;
    // Only the ring's address is taken
    let base = core::ptr::addr_of!(RING) as usize;
    let d = at.wrapping_sub(base) / core::mem::size_of::<DmaDescriptor>();
    if d < VISIBLE_LINES * 2 {
        d / 2
    } else {
        (VISIBLE_LINES + d - VISIBLE_LINES * 2).min(524)
    }
}

/// IO_MUX register offsets of the ESP32's pads (TRM 4.12), for `probe`.
fn io_mux_offset(pin: u8) -> Option<usize> {
    Some(match pin {
        0 => 0x44,
        2 => 0x40,
        4 => 0x48,
        5 => 0x6C,
        12 => 0x34,
        13 => 0x38,
        14 => 0x30,
        15 => 0x3C,
        16 => 0x4C,
        17 => 0x50,
        18 => 0x70,
        19 => 0x74,
        21 => 0x7C,
        22 => 0x80,
        23 => 0x8C,
        25 => 0x24,
        26 => 0x28,
        27 => 0x2C,
        32 => 0x1C,
        33 => 0x20,
        _ => return None,
    })
}

/// Measures a pin, even one a peripheral drives (its pad's input is
/// switched on): falling edges and the share of samples that read high
/// (per mille) over `ms` milliseconds, and the sample count. For checking
/// the VGA timing on the board itself, without a scope.
pub fn probe(pin: u8, ms: u32) -> Option<(u32, u32, u32)> {
    let off = io_mux_offset(pin)?;
    // SAFETY: IO_MUX's FUN_IE (bit 9) of the pad; GPIO_IN / GPIO_IN1 reads
    unsafe {
        let mux = (0x3FF4_9000 + off) as *mut u32;
        mux.write_volatile(mux.read_volatile() | 1 << 9);
        let (reg, bit) = if pin < 32 {
            (0x3FF4_403C as *const u32, 1u32 << pin)
        } else {
            (0x3FF4_4040 as *const u32, 1u32 << (pin - 32))
        };
        let start = esp_hal::time::Instant::now();
        let until = esp_hal::time::Duration::from_millis(ms as u64);
        let (mut falls, mut high, mut n) = (0u32, 0u32, 0u32);
        let mut last = true;
        while start.elapsed() < until {
            for _ in 0..256 {
                let v = reg.read_volatile() & bit != 0;
                high += v as u32;
                falls += (last && !v) as u32;
                last = v;
            }
            n += 256;
        }
        Some((falls, (high as u64 * 1000 / n.max(1) as u64) as u32, n))
    }
}

// ---- the `vga` module's board side ------------------------------------------

use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
#[cfg(feature = "tft")]
use micropython_port::vga::encode;
use micropython_port::vga::{Canvas, Pen};
use micropython_rs::{Arg, Error, Module, Returns};

const BOARD_FUNCTIONS_DOC: &str =
    "VGA from resistors on 8 pins (I2S1 + DMA): 640x480 at 60 Hz, pixels doubled";

#[cfg(feature = "tft")]
pub const MODULE: Module = Module {
    name: "vga",
    doc: BOARD_FUNCTIONS_DOC,
    functions: micropython_port::vga_functions!(
        micropython_rs::HwFn::new(
            "init",
            "",
            "Start the output (R 26,25; G 32,27; B 13,33; HSYNC 17; VSYNC 15)"
        ),
        micropython_rs::HwFn::new("deinit", "", "Stop the output"),
        micropython_rs::HwFn::new(
            "mirror",
            "on",
            "Also draw everything the TFT shows (centred, in a frame)"
        ),
        micropython_rs::HwFn::new(
            "wait_vsync",
            "",
            "Wait for the next vertical blank (draw without tearing)"
        ),
        micropython_rs::HwFn::new(
            "scanline",
            "",
            "The line being sent: 0-479 visible, 480-524 blanking"
        ),
        micropython_rs::HwFn::new("bars", "", "Test picture: 8 colour bars"),
        micropython_rs::HwFn::new(
            "probe",
            "pin, ms",
            "(falling edges, high per mille, samples) of a pin: checks the timing"
        )
        .returning_values(),
    ),
    constants: micropython_port::vga_constants!(("WIDTH", WIDTH as i64), ("HEIGHT", HEIGHT as i64)),
};

#[cfg(not(feature = "tft"))]
pub const MODULE: Module = Module {
    name: "vga",
    doc: BOARD_FUNCTIONS_DOC,
    functions: micropython_port::vga_functions!(
        micropython_rs::HwFn::new(
            "init",
            "",
            "Start the output (R 26,25; G 32,27; B 13,33; HSYNC 17; VSYNC 15)"
        ),
        micropython_rs::HwFn::new("deinit", "", "Stop the output"),
        micropython_rs::HwFn::new(
            "wait_vsync",
            "",
            "Wait for the next vertical blank (draw without tearing)"
        ),
        micropython_rs::HwFn::new(
            "scanline",
            "",
            "The line being sent: 0-479 visible, 480-524 blanking"
        ),
        micropython_rs::HwFn::new("bars", "", "Test picture: 8 colour bars"),
        micropython_rs::HwFn::new(
            "probe",
            "pin, ms",
            "(falling edges, high per mille, samples) of a pin: checks the timing"
        )
        .returning_values(),
    ),
    constants: micropython_port::vga_constants!(("WIDTH", WIDTH as i64), ("HEIGHT", HEIGHT as i64)),
};

/// The text font between calls (one user: the REPL's script).
struct PenCell(core::cell::UnsafeCell<Pen>);
// SAFETY: only the main code (the interpreter's calls) uses it
unsafe impl Sync for PenCell {}
static PEN: PenCell = PenCell(core::cell::UnsafeCell::new(Pen::new()));

fn canvas() -> Canvas<'static> {
    Canvas::new(framebuffer(), WIDTH, HEIGHT, SWAP)
}

/// Waits until the DMA starts the vertical blank (line 480): drawing then
/// has 45 lines (1.4 ms) before the picture is sent again, and a frame
/// (16.7 ms) before it's seen. Ctrl-C stops the wait.
fn wait_vsync() -> Result<(), Error> {
    if !running() {
        return Err(Error::ValueError);
    }
    let abort = || micropython_port::ABORT.load(Ordering::Relaxed);
    while current_line() >= VISIBLE_LINES {
        if abort() {
            return Err(Error::Interrupted);
        }
    }
    while current_line() < VISIBLE_LINES {
        if abort() {
            return Err(Error::Interrupted);
        }
    }
    Ok(())
}

pub fn call(name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
    match name {
        "init" => start(),
        "deinit" => {
            #[cfg(feature = "tft")]
            set_mirror(false);
            stop();
        }
        "wait_vsync" => wait_vsync()?,
        "scanline" => return Ok(Some(current_line() as i64)),
        "bars" => {
            let mut c = canvas();
            for k in 0..8u16 {
                let color = Rgb565::new(
                    (k & 1) as u8 * 31,
                    (k >> 1 & 1) as u8 * 63,
                    (k >> 2 & 1) as u8 * 31,
                );
                let x = (k as usize * WIDTH / 8) as i32;
                let r = Rectangle::new(
                    Point::new(x, 0),
                    Size::new((WIDTH / 8) as u32, HEIGHT as u32),
                );
                let _ = r.into_styled(PrimitiveStyle::with_fill(color)).draw(&mut c);
            }
        }
        _ => {
            // SAFETY: the main code is the only user (see PenCell)
            let pen = unsafe { &mut *PEN.0.get() };
            return micropython_port::vga::call(&mut canvas(), pen, name, args);
        }
    }
    Ok(None)
}

pub fn call_bytes(name: &str, args: &[Arg<'_>], out: &mut [u8]) -> Result<usize, Error> {
    micropython_port::vga::call_bytes(&canvas(), name, args, out)
}

pub fn call_values(name: &str, args: &[Arg<'_>], out: &mut Returns<'_>) -> Result<(), Error> {
    match name {
        "probe" => {
            let pin = u8::try_from(args[0].int()?).map_err(|_| Error::ValueError)?;
            let ms = u32::try_from(args[1].int()?)
                .map_err(|_| Error::ValueError)?
                .min(5000);
            let (falls, high, n) = probe(pin, ms).ok_or(Error::ValueError)?;
            out.begin_tuple()?;
            out.int(falls as i64)?;
            out.int(high as i64)?;
            out.int(n as i64)?;
            out.end()
        }
        _ => Err(Error::UnknownIdentifier),
    }
}

// ---- mirroring the TFT ---------------------------------------------------------

#[cfg(feature = "tft")]
static MIRROR: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "tft")]
/// The TFT (240x135) on the VGA picture: 1:1 and centred at 320x240, every
/// second pixel (120x67) at 160x120.
const MIRROR_SHIFT: u32 = if WIDTH >= 240 { 0 } else { 1 };
#[cfg(feature = "tft")]
const MIRROR_W: i32 = 240 >> MIRROR_SHIFT;
#[cfg(feature = "tft")]
const MIRROR_H: i32 = 135 >> MIRROR_SHIFT;
#[cfg(feature = "tft")]
const MIRROR_X: i32 = (WIDTH as i32 - MIRROR_W) / 2;
#[cfg(feature = "tft")]
const MIRROR_Y: i32 = (HEIGHT as i32 - MIRROR_H) / 2;

#[cfg(feature = "tft")]
/// Mirroring on: the VGA screen is cleared and the TFT's area framed (the
/// TFT's picture so far isn't known: what's drawn from now on shows).
pub fn set_mirror(on: bool) {
    if on && running() {
        let mut c = canvas();
        let _ = c.clear(Rgb565::BLACK);
        let frame = Rectangle::new(
            Point::new(MIRROR_X - 2, MIRROR_Y - 2),
            Size::new(MIRROR_W as u32 + 4, MIRROR_H as u32 + 4),
        );
        let _ = frame
            .into_styled(PrimitiveStyle::with_stroke(Rgb565::new(16, 32, 16), 1))
            .draw(&mut c);
    }
    MIRROR.store(on && running(), Ordering::Relaxed);
}

#[cfg(feature = "tft")]
#[inline(always)]
pub fn mirroring() -> bool {
    MIRROR.load(Ordering::Relaxed)
}

#[cfg(feature = "tft")]
/// A TFT pixel, on VGA too.
#[inline(always)]
pub fn mirror_pixel(p: Point, color: Rgb565) {
    if (0..240).contains(&p.x) && (0..135).contains(&p.y) {
        let (x, y) = (
            (p.x >> MIRROR_SHIFT) + MIRROR_X,
            (p.y >> MIRROR_SHIFT) + MIRROR_Y,
        );
        let i = y as usize * WIDTH + (x as usize ^ SWAP);
        framebuffer()[i] = encode(color);
    }
}

#[cfg(feature = "tft")]
/// A filled TFT rectangle, on VGA too.
pub fn mirror_fill(area: &Rectangle, color: Rgb565) {
    let area = area.intersection(&Rectangle::new(Point::zero(), Size::new(240, 135)));
    if area.is_zero_sized() {
        return;
    }
    let tl = Point::new(
        (area.top_left.x >> MIRROR_SHIFT) + MIRROR_X,
        (area.top_left.y >> MIRROR_SHIFT) + MIRROR_Y,
    );
    let size = Size::new(
        (area.size.width >> MIRROR_SHIFT).max(1),
        (area.size.height >> MIRROR_SHIFT).max(1),
    );
    let _ = canvas().fill_solid(&Rectangle::new(tl, size), color);
}
