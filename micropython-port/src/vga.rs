//! The board-independent part of the `vga` module: a framebuffer canvas for
//! VGA output from resistors (one byte per pixel: RGB222 plus the two sync
//! bits, which a board streams to its pins by DMA) and the module's drawing
//! functions, the same as the TTGO's `display` module (RGB565 colours,
//! embedded-graphics shapes and fonts), so a script can draw on either:
//!
//! ```text
//! import vga
//! vga.init()                              # the board starts its output
//! vga.fill(vga.BLACK)
//! vga.fill_rect(10, 10, 100, 40, vga.rgb(0, 128, 255))
//! vga.text(20, 22, 'Hello, VGA', vga.WHITE)
//! vga.circle(160, 120, 50, vga.YELLOW)
//! ```
//!
//! A pixel byte: bits 0-1 red, 2-3 green, 4-5 blue (the high bit of each
//! drives the 470 Ohm resistor, the low one the 1 kOhm), 6 HSYNC, 7 VSYNC
//! (both 1 in the picture: the syncs are pulses of 0 in the blanking). The
//! colour is RGB565 rounded down to 2 bits per channel: 64 colours; with only
//! the high bits wired, 8. `swap` maps a pixel's column to its byte (the
//! ESP32's I2S sends bytes swapped in 16-bit halves: `x ^ 2`).

use core::convert::Infallible;

use embedded_graphics::mono_font::ascii::{FONT_10X20, FONT_6X10, FONT_8X13};
use embedded_graphics::mono_font::{MonoFont, MonoTextStyleBuilder};
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, Line, PrimitiveStyle, Rectangle, Triangle};
use embedded_graphics::text::{Baseline, Text};
use micropython_rs::{Arg, Error};

pub const HSYNC_BIT: u8 = 1 << 6;
pub const VSYNC_BIT: u8 = 1 << 7;
/// Both syncs idle: OR'ed into every pixel byte.
pub const SYNC_IDLE: u8 = HSYNC_BIT | VSYNC_BIT;

/// A pixel's byte for `c`: the top 2 bits of each channel, syncs idle.
pub fn encode(c: Rgb565) -> u8 {
    SYNC_IDLE | (c.r() >> 3) | (c.g() >> 4) << 2 | (c.b() >> 3) << 4
}

/// The RGB565 colour a pixel byte shows (each 2-bit level scaled up).
pub fn decode(byte: u8) -> Rgb565 {
    let level = |v: u8, max: u8| (v as u16 * max as u16 / 3) as u8;
    Rgb565::new(
        level(byte & 3, 31),
        level(byte >> 2 & 3, 63),
        level(byte >> 4 & 3, 31),
    )
}

/// A script's RGB565 integer as a colour.
pub fn color(value: u16) -> Rgb565 {
    RawU16::new(value).into()
}

/// 8-bit components as RGB565, like MicroPython's `color565()`.
pub fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    Rgb565::new(r >> 3, g >> 2, b >> 3).into_storage()
}

/// A framebuffer of `width * height` pixel bytes, row by row.
pub struct Canvas<'a> {
    buf: &'a mut [u8],
    width: usize,
    height: usize,
    swap: usize,
}

impl<'a> Canvas<'a> {
    /// `swap`: XOR applied to a column to find its byte (0: none; below 4,
    /// so it only reorders bytes within groups of 4: fills stay contiguous).
    pub fn new(buf: &'a mut [u8], width: usize, height: usize, swap: usize) -> Self {
        assert!(buf.len() >= width * height && swap < 4 && width.is_multiple_of(4));
        Self {
            buf,
            width,
            height,
            swap,
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    #[inline(always)]
    fn index(&self, x: usize, y: usize) -> usize {
        y * self.width + (x ^ self.swap)
    }

    /// The colour at (x, y), `None` off the canvas.
    pub fn get(&self, x: i32, y: i32) -> Option<Rgb565> {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return None;
        }
        Some(decode(self.buf[self.index(x as usize, y as usize)]))
    }

    /// Writes a pixel byte directly (`byte` from `encode`), clipped.
    #[inline(always)]
    pub fn put(&mut self, x: i32, y: i32, byte: u8) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            let i = self.index(x as usize, y as usize);
            self.buf[i] = byte;
        }
    }

    /// Moves the picture up by `dy` rows (down for a negative `dy`); the
    /// rows uncovered get `fill`.
    pub fn scroll(&mut self, dy: i32, fill: Rgb565) {
        let (w, h) = (self.width, self.height);
        let n = (dy.unsigned_abs() as usize).min(h);
        let byte = encode(fill);
        if dy > 0 {
            self.buf.copy_within(n * w..h * w, 0);
            self.buf[(h - n) * w..h * w].fill(byte);
        } else if dy < 0 {
            self.buf.copy_within(0..(h - n) * w, n * w);
            self.buf[..n * w].fill(byte);
        }
    }

    /// Draws `w * h` pixels of big-endian RGB565 (2 bytes each, as
    /// MicroPython's `framebuf.RGB565` and st7789 drivers take them).
    pub fn blit(&mut self, x: i32, y: i32, w: usize, h: usize, data: &[u8]) -> Result<(), Error> {
        if data.len() < w * h * 2 {
            return Err(Error::ValueError);
        }
        for row in 0..h {
            for col in 0..w {
                let i = (row * w + col) * 2;
                let c = color(u16::from_be_bytes([data[i], data[i + 1]]));
                self.put(x + col as i32, y + row as i32, encode(c));
            }
        }
        Ok(())
    }
}

impl DrawTarget for Canvas<'_> {
    type Color = Rgb565;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        for Pixel(p, c) in pixels {
            self.put(p.x, p.y, encode(c));
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Rgb565) -> Result<(), Infallible> {
        let area = area.intersection(&self.bounding_box());
        let Some(bottom_right) = area.bottom_right() else {
            return Ok(());
        };
        let byte = encode(color);
        let (x0, x1) = (area.top_left.x as usize, bottom_right.x as usize + 1);
        // Whole groups of 4 bytes hold the same 4 columns, swapped or not:
        // single pixels up to the first group and after the last, one fill
        // for the groups between
        let (a, b) = ((x0 + 3) & !3, x1 & !3);
        for y in area.top_left.y as usize..=bottom_right.y as usize {
            let row = y * self.width;
            if a >= b {
                for x in x0..x1 {
                    self.buf[row + (x ^ self.swap)] = byte;
                }
                continue;
            }
            for x in (x0..a).chain(b..x1) {
                self.buf[row + (x ^ self.swap)] = byte;
            }
            self.buf[row + a..row + b].fill(byte);
        }
        Ok(())
    }

    fn clear(&mut self, color: Rgb565) -> Result<(), Infallible> {
        let n = self.width * self.height;
        self.buf[..n].fill(encode(color));
        Ok(())
    }
}

impl OriginDimensions for Canvas<'_> {
    fn size(&self) -> Size {
        Size::new(self.width as u32, self.height as u32)
    }
}

/// The text font (`font(n)`), kept between calls.
pub struct Pen {
    font: &'static MonoFont<'static>,
}

impl Pen {
    pub const fn new() -> Self {
        Self { font: &FONT_6X10 }
    }

    fn char_width(&self) -> i32 {
        (self.font.character_size.width + self.font.character_spacing) as i32
    }
}

impl Default for Pen {
    fn default() -> Self {
        Self::new()
    }
}

/// The drawing functions (the `display` module's) and any of the board's
/// (`init`, `mirror`, ...), as one list for `Module::functions`.
#[macro_export]
macro_rules! vga_functions {
    ($($extra:expr),* $(,)?) => {
        &[
            micropython_rs::HwFn::new("fill", "color", "Fill the screen"),
            micropython_rs::HwFn::with_args("pixel", 2, 3, "x, y, [color]", "Set one pixel"),
            micropython_rs::HwFn::new("get_pixel", "x, y", "The RGB565 colour at x, y (-1 off the screen)"),
            micropython_rs::HwFn::with_args("line", 4, 5, "x0, y0, x1, y1, [color]", "Line between two points"),
            micropython_rs::HwFn::with_args("hline", 3, 4, "x, y, w, [color]", "Horizontal line"),
            micropython_rs::HwFn::with_args("vline", 3, 4, "x, y, h, [color]", "Vertical line"),
            micropython_rs::HwFn::with_args("rect", 4, 5, "x, y, w, h, [color]", "Rectangle outline"),
            micropython_rs::HwFn::with_args("fill_rect", 4, 5, "x, y, w, h, [color]", "Filled rectangle"),
            micropython_rs::HwFn::with_args("circle", 3, 4, "x, y, r, [color]", "Circle outline around x, y"),
            micropython_rs::HwFn::with_args("fill_circle", 3, 4, "x, y, r, [color]", "Filled circle"),
            micropython_rs::HwFn::with_args("triangle", 6, 7, "x0, y0, x1, y1, x2, y2, [color]", "Triangle outline"),
            micropython_rs::HwFn::with_args("fill_triangle", 6, 7, "x0, y0, x1, y1, x2, y2, [color]", "Filled triangle"),
            micropython_rs::HwFn::with_args("text", 3, 5, "x, y, s, [color], [bg]", "Text, top-left at x, y (bg -1: transparent)"),
            micropython_rs::HwFn::with_args("number", 3, 5, "x, y, n, [color], [bg]", "Draw an integer; returns its width"),
            micropython_rs::HwFn::new("font", "size", "Text font: 1 = 6x10, 2 = 8x13, 3 = 10x20"),
            micropython_rs::HwFn::new("text_width", "s", "Width in pixels of s in the current font"),
            micropython_rs::HwFn::new("number_width", "n", "Width in pixels of n in the current font"),
            micropython_rs::HwFn::new("font_height", "", "Height in pixels of the current font"),
            micropython_rs::HwFn::new("rgb", "r, g, b", "RGB565 colour from 0-255 components"),
            micropython_rs::HwFn::with_args("scroll", 1, 2, "dy, [color]", "Move the picture up dy rows (down if negative)"),
            micropython_rs::HwFn::new("blit", "x, y, w, h, data", "Draw w*h pixels of big-endian RGB565 bytes"),
            micropython_rs::HwFn::new("row", "y", "Row y's pixels, left to right, as RGB222 bytes (screenshots)").returning_bytes(),
            $($extra),*
        ]
    };
}

/// The colour constants (the `display` module's) and the board's.
#[macro_export]
macro_rules! vga_constants {
    ($($extra:expr),* $(,)?) => {
        &[
            ("BLACK", 0x0000),
            ("WHITE", 0xFFFF),
            ("RED", 0xF800),
            ("GREEN", 0x07E0),
            ("BLUE", 0x001F),
            ("YELLOW", 0xFFE0),
            ("CYAN", 0x07FF),
            ("MAGENTA", 0xF81F),
            ("ORANGE", 0xFD20),
            ("GRAY", 0x8410),
            $($extra),*
        ]
    };
}

/// Coordinates and sizes beyond this are refused, so a typo like
/// `circle(0, 0, 10**9)` can't keep the board busy for hours.
const MAX_EXTENT: i64 = 4096;

/// Runs a drawing function (`vga_functions!`'s); `UnknownIdentifier` for
/// the board's own.
pub fn call(
    canvas: &mut Canvas<'_>,
    pen: &mut Pen,
    name: &str,
    args: &[Arg<'_>],
) -> Result<Option<i64>, Error> {
    let coord = |i: usize| -> Result<i32, Error> {
        let v = args[i].int()?;
        if (-MAX_EXTENT..=MAX_EXTENT).contains(&v) {
            Ok(v as i32)
        } else {
            Err(Error::ValueError)
        }
    };
    let size = |i: usize| -> Result<u32, Error> {
        let v = args[i].int()?;
        if (0..=MAX_EXTENT).contains(&v) {
            Ok(v as u32)
        } else {
            Err(Error::ValueError)
        }
    };
    let point = |i: usize| -> Result<Point, Error> { Ok(Point::new(coord(i)?, coord(i + 1)?)) };
    let color_at = |i: usize, default: u16| -> Result<Rgb565, Error> {
        let v = args.get(i).map_or(Ok(default as i64), |a| a.int())?;
        u16::try_from(v).map(color).map_err(|_| Error::ValueError)
    };
    // A background: -1 transparent (the default for text: black, as on the TFT)
    let background = |i: usize| -> Result<Option<Rgb565>, Error> {
        match args.get(i).map_or(Ok(0), |a| a.int())? {
            -1 => Ok(None),
            v => u16::try_from(v)
                .map(|v| Some(color(v)))
                .map_err(|_| Error::ValueError),
        }
    };
    let style = |c: Rgb565, fill: bool| {
        if fill {
            PrimitiveStyle::with_fill(c)
        } else {
            PrimitiveStyle::with_stroke(c, 1)
        }
    };
    let text_at = |canvas: &mut Canvas<'_>,
                   pen: &Pen,
                   x: i32,
                   y: i32,
                   s: &str,
                   fg: Rgb565,
                   bg: Option<Rgb565>| {
        let mut b = MonoTextStyleBuilder::new().font(pen.font).text_color(fg);
        if let Some(bg) = bg {
            b = b.background_color(bg);
        }
        let _ = Text::with_baseline(s, Point::new(x, y), b.build(), Baseline::Top).draw(canvas);
    };
    const WHITE: u16 = 0xFFFF;
    match name {
        "fill" => {
            let _ = canvas.clear(color_at(0, 0)?);
        }
        "pixel" => canvas.put(coord(0)?, coord(1)?, encode(color_at(2, WHITE)?)),
        "get_pixel" => {
            let c = canvas.get(coord(0)?, coord(1)?);
            return Ok(Some(c.map_or(-1, |c| c.into_storage() as i64)));
        }
        "line" => {
            let _ = Line::new(point(0)?, point(2)?)
                .into_styled(style(color_at(4, WHITE)?, false))
                .draw(canvas);
        }
        "hline" | "vline" => {
            let (x, y, n) = (coord(0)?, coord(1)?, size(2)?);
            let s = if name == "hline" {
                Size::new(n, 1)
            } else {
                Size::new(1, n)
            };
            let _ = canvas.fill_solid(&Rectangle::new(Point::new(x, y), s), color_at(3, WHITE)?);
        }
        "rect" | "fill_rect" => {
            let r = Rectangle::new(point(0)?, Size::new(size(2)?, size(3)?));
            let _ = r
                .into_styled(style(color_at(4, WHITE)?, name == "fill_rect"))
                .draw(canvas);
        }
        "circle" | "fill_circle" => {
            let c = Circle::with_center(point(0)?, 2 * size(2)? + 1);
            let _ = c
                .into_styled(style(color_at(3, WHITE)?, name == "fill_circle"))
                .draw(canvas);
        }
        "triangle" | "fill_triangle" => {
            let t = Triangle::new(point(0)?, point(2)?, point(4)?);
            let _ = t
                .into_styled(style(color_at(6, WHITE)?, name == "fill_triangle"))
                .draw(canvas);
        }
        "text" => {
            let (fg, bg) = (color_at(3, WHITE)?, background(4)?);
            text_at(canvas, pen, coord(0)?, coord(1)?, args[2].str()?, fg, bg);
        }
        "number" => {
            let (fg, bg) = (color_at(3, WHITE)?, background(4)?);
            let mut buf = [0u8; 20];
            let s = format_i64(args[2].int()?, &mut buf);
            text_at(canvas, pen, coord(0)?, coord(1)?, s, fg, bg);
            return Ok(Some(s.len() as i64 * pen.char_width() as i64));
        }
        "font" => {
            pen.font = match args[0].int()? {
                1 => &FONT_6X10,
                2 => &FONT_8X13,
                3 => &FONT_10X20,
                _ => return Err(Error::ValueError),
            };
        }
        "text_width" => {
            let n = args[0].str()?.chars().count() as i64;
            return Ok(Some(n * pen.char_width() as i64));
        }
        "number_width" => {
            let mut buf = [0u8; 20];
            let n = format_i64(args[0].int()?, &mut buf).len() as i64;
            return Ok(Some(n * pen.char_width() as i64));
        }
        "font_height" => return Ok(Some(pen.font.character_size.height as i64)),
        "rgb" => {
            let c = |i: usize| u8::try_from(args[i].int()?).map_err(|_| Error::ValueError);
            return Ok(Some(rgb565(c(0)?, c(1)?, c(2)?) as i64));
        }
        "scroll" => canvas.scroll(coord(0)?, color_at(1, 0)?),
        "blit" => {
            let (w, h) = (size(2)? as usize, size(3)? as usize);
            canvas.blit(coord(0)?, coord(1)?, w, h, args[4].bytes()?)?;
        }
        _ => return Err(Error::UnknownIdentifier),
    }
    Ok(None)
}

/// The functions that return bytes: `row(y)`, a row's pixels left to right
/// as RGB222 (bits 0-1 red, 2-3 green, 4-5 blue), for screenshots
/// (`tools/vga_snapshot.py` makes a PNG of them).
pub fn call_bytes(
    canvas: &Canvas<'_>,
    name: &str,
    args: &[Arg<'_>],
    out: &mut [u8],
) -> Result<usize, Error> {
    match name {
        "row" => {
            let y = usize::try_from(args[0].int()?).map_err(|_| Error::ValueError)?;
            if y >= canvas.height || out.len() < canvas.width {
                return Err(Error::ValueError);
            }
            for (x, slot) in out[..canvas.width].iter_mut().enumerate() {
                *slot = canvas.buf[canvas.index(x, y)] & 0x3F;
            }
            Ok(canvas.width)
        }
        _ => Err(Error::UnknownIdentifier),
    }
}

/// Decimal text of `n` (20 bytes fit any i64).
fn format_i64(n: i64, buf: &mut [u8; 20]) -> &str {
    let mut i = buf.len();
    let mut v = n.unsigned_abs();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    if n < 0 {
        i -= 1;
        buf[i] = b'-';
    }
    core::str::from_utf8(&buf[i..]).unwrap_or("?")
}
