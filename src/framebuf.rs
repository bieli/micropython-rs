// ============================================================================
// FRAMEBUF: drawing into a bytearray (MicroPython's `framebuf`, 1 bit a pixel)
// ============================================================================
//
// `framebuf.FrameBuffer(buf, width, height, format, [stride])` draws into a
// bytearray (or a memoryview of one) that a display driver then sends, as
// `ssd1306` does. Formats: MONO_VLSB (a byte is 8 pixels down: SSD1306,
// SH1106), MONO_HLSB (8 across, the first the top bit), MONO_HMSB (8 across,
// the first the low bit). Methods: fill, pixel, hline, vline, line, rect
// (and filled), fill_rect, text (8x8 cells; X11's 5x8 "fixed" font, public
// domain, as embedded-graphics has it: ' ' to '~', '?' for the others),
// scroll (what it uncovers keeps its pixels), blit (another FrameBuffer, with
// an optional transparent colour). A colour is 0 or 1 (its lowest bit).
//
// A FrameBuffer is laid out like a tuple `(buf, width, height, format,
// stride)` (`Kind::FrameBuffer`), so the collector keeps its buffer. Not
// here: the other formats (RGB565, GS2, GS4, GS8), ellipse, poly, and
// subclassing FrameBuffer (a driver keeps one instead).

use super::{Interpreter, Value, CORE_MODULES};
use crate::heap::{Kind, ObjRef};
use crate::{Error, HardwareBridge, HwFn, Module, Output};

pub(crate) const MONO_VLSB: i64 = 0;
pub(crate) const MONO_HLSB: i64 = 3;
pub(crate) const MONO_HMSB: i64 = 4;

/// `import framebuf`.
pub(crate) const FRAMEBUF: Module = Module {
    name: "framebuf",
    doc: "Drawing into a bytearray for a display (1 bit a pixel)",
    functions: &[HwFn::with_args(
        "FrameBuffer",
        4,
        5,
        "buffer, width, height, format, [stride]",
        "fill pixel hline vline line rect fill_rect text scroll blit",
    )],
    constants: &[
        ("MONO_VLSB", MONO_VLSB),
        ("MONO_HLSB", MONO_HLSB),
        ("MONO_HMSB", MONO_HMSB),
    ],
};

/// `framebuf.FrameBuffer`, the type of its objects.
pub(super) fn framebuffer_type<'a>() -> Value<'a> {
    Value::NativeFn {
        module: CORE_MODULES
            .iter()
            .position(|m| m.name == FRAMEBUF.name)
            .unwrap_or(0) as u8,
        func: 0,
    }
}

/// The letters ' ' to '~': 5 columns each, bit 0 at the top.
const FONT: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x00, 0x00, 0x5e, 0x00, 0x00], // '!'
    [0x00, 0x0e, 0x00, 0x0e, 0x00], // '"'
    [0x14, 0x7f, 0x14, 0x7f, 0x14], // '#'
    [0x04, 0x2a, 0x7f, 0x2a, 0x10], // '$'
    [0x00, 0x16, 0x08, 0x34, 0x00], // '%'
    [0x36, 0x49, 0x36, 0x40, 0x00], // '&'
    [0x00, 0x00, 0x0e, 0x00, 0x00], // "'"
    [0x00, 0x3c, 0x42, 0x00, 0x00], // '('
    [0x00, 0x42, 0x3c, 0x00, 0x00], // ')'
    [0x54, 0x38, 0x38, 0x54, 0x00], // '*'
    [0x10, 0x10, 0x7c, 0x10, 0x10], // '+'
    [0x00, 0x80, 0x60, 0x20, 0x00], // ','
    [0x10, 0x10, 0x10, 0x10, 0x00], // '-'
    [0x00, 0x40, 0xe0, 0x40, 0x00], // '.'
    [0x60, 0x10, 0x08, 0x06, 0x00], // '/'
    [0x00, 0x3c, 0x42, 0x3c, 0x00], // '0'
    [0x00, 0x44, 0x7e, 0x40, 0x00], // '1'
    [0x64, 0x52, 0x52, 0x4c, 0x00], // '2'
    [0x22, 0x4a, 0x4e, 0x32, 0x00], // '3'
    [0x18, 0x14, 0x7e, 0x10, 0x00], // '4'
    [0x2e, 0x4a, 0x4a, 0x32, 0x00], // '5'
    [0x3c, 0x4a, 0x4a, 0x30, 0x00], // '6'
    [0x02, 0x62, 0x1a, 0x06, 0x00], // '7'
    [0x34, 0x4a, 0x4a, 0x34, 0x00], // '8'
    [0x0c, 0x52, 0x52, 0x3c, 0x00], // '9'
    [0x00, 0x6c, 0x6c, 0x00, 0x00], // ':'
    [0x00, 0x80, 0x6c, 0x2c, 0x00], // ';'
    [0x00, 0x18, 0x24, 0x42, 0x00], // '<'
    [0x28, 0x28, 0x28, 0x28, 0x00], // '='
    [0x00, 0x42, 0x24, 0x18, 0x00], // '>'
    [0x00, 0x04, 0x52, 0x0c, 0x00], // '?'
    [0x3c, 0x42, 0x99, 0xa5, 0x1e], // '@'
    [0x7c, 0x12, 0x12, 0x7c, 0x00], // 'A'
    [0x7e, 0x4a, 0x4a, 0x34, 0x00], // 'B'
    [0x3c, 0x42, 0x42, 0x24, 0x00], // 'C'
    [0x7e, 0x42, 0x42, 0x3c, 0x00], // 'D'
    [0x7e, 0x4a, 0x4a, 0x42, 0x00], // 'E'
    [0x7e, 0x0a, 0x0a, 0x02, 0x00], // 'F'
    [0x3c, 0x42, 0x52, 0x34, 0x00], // 'G'
    [0x7e, 0x08, 0x08, 0x7e, 0x00], // 'H'
    [0x00, 0x42, 0x7e, 0x42, 0x00], // 'I'
    [0x20, 0x42, 0x3e, 0x02, 0x00], // 'J'
    [0x7e, 0x08, 0x34, 0x42, 0x00], // 'K'
    [0x7e, 0x40, 0x40, 0x40, 0x00], // 'L'
    [0x7e, 0x0c, 0x0c, 0x7e, 0x00], // 'M'
    [0x7e, 0x0c, 0x38, 0x7e, 0x00], // 'N'
    [0x3c, 0x42, 0x42, 0x3c, 0x00], // 'O'
    [0x7e, 0x12, 0x12, 0x0c, 0x00], // 'P'
    [0x3c, 0x52, 0x62, 0xbc, 0x00], // 'Q'
    [0x7e, 0x12, 0x12, 0x6c, 0x00], // 'R'
    [0x24, 0x4a, 0x52, 0x24, 0x00], // 'S'
    [0x00, 0x02, 0x7e, 0x02, 0x00], // 'T'
    [0x3e, 0x40, 0x40, 0x3e, 0x00], // 'U'
    [0x1e, 0x60, 0x60, 0x1e, 0x00], // 'V'
    [0x7e, 0x30, 0x30, 0x7e, 0x00], // 'W'
    [0x66, 0x18, 0x18, 0x66, 0x00], // 'X'
    [0x06, 0x08, 0x70, 0x08, 0x06], // 'Y'
    [0x62, 0x52, 0x4a, 0x46, 0x00], // 'Z'
    [0x00, 0x7e, 0x42, 0x42, 0x00], // '['
    [0x06, 0x08, 0x10, 0x60, 0x00], // '\\'
    [0x00, 0x42, 0x42, 0x7e, 0x00], // ']'
    [0x00, 0x04, 0x02, 0x04, 0x00], // '^'
    [0x80, 0x80, 0x80, 0x80, 0x00], // '_'
    [0x00, 0x02, 0x04, 0x00, 0x00], // '`'
    [0x30, 0x48, 0x48, 0x78, 0x00], // 'a'
    [0x7e, 0x48, 0x48, 0x30, 0x00], // 'b'
    [0x00, 0x30, 0x48, 0x48, 0x00], // 'c'
    [0x30, 0x48, 0x48, 0x7e, 0x00], // 'd'
    [0x30, 0x68, 0x58, 0x10, 0x00], // 'e'
    [0x10, 0x7c, 0x12, 0x04, 0x00], // 'f'
    [0x10, 0xa8, 0xa8, 0x70, 0x00], // 'g'
    [0x7e, 0x08, 0x08, 0x70, 0x00], // 'h'
    [0x00, 0x48, 0x7a, 0x40, 0x00], // 'i'
    [0x00, 0x40, 0x80, 0x7a, 0x00], // 'j'
    [0x7e, 0x10, 0x10, 0x68, 0x00], // 'k'
    [0x00, 0x42, 0x7e, 0x40, 0x00], // 'l'
    [0x78, 0x08, 0x70, 0x08, 0x70], // 'm'
    [0x78, 0x08, 0x08, 0x70, 0x00], // 'n'
    [0x30, 0x48, 0x48, 0x30, 0x00], // 'o'
    [0xf8, 0x28, 0x28, 0x10, 0x00], // 'p'
    [0x10, 0x28, 0x28, 0xf8, 0x00], // 'q'
    [0x78, 0x10, 0x08, 0x10, 0x00], // 'r'
    [0x00, 0x50, 0x58, 0x28, 0x00], // 's'
    [0x08, 0x3e, 0x48, 0x20, 0x00], // 't'
    [0x38, 0x40, 0x40, 0x78, 0x00], // 'u'
    [0x00, 0x38, 0x40, 0x38, 0x00], // 'v'
    [0x38, 0x40, 0x30, 0x40, 0x38], // 'w'
    [0x48, 0x30, 0x30, 0x48, 0x00], // 'x'
    [0x58, 0xa0, 0xa0, 0x78, 0x00], // 'y'
    [0x48, 0x68, 0x58, 0x48, 0x00], // 'z'
    [0x08, 0x2a, 0x55, 0x41, 0x00], // '{'
    [0x00, 0x00, 0x7e, 0x00, 0x00], // '|'
    [0x41, 0x55, 0x2a, 0x08, 0x00], // '}'
    [0x04, 0x02, 0x04, 0x02, 0x00], // '~'
];

/// The pixels of a frame buffer's bytes.
struct Canvas<'b> {
    buf: &'b mut [u8],
    w: i64,
    h: i64,
    stride: i64,
    format: i64,
}

impl Canvas<'_> {
    /// The byte and the bit of pixel (x, y) (on the canvas).
    fn at(&self, x: i64, y: i64) -> (usize, u8) {
        match self.format {
            MONO_VLSB => (((y >> 3) * self.stride + x) as usize, 1 << (y & 7)),
            MONO_HLSB => (((y * self.stride + x) >> 3) as usize, 0x80 >> (x & 7)),
            _ => (((y * self.stride + x) >> 3) as usize, 1 << (x & 7)),
        }
    }

    fn get(&self, x: i64, y: i64) -> Option<u8> {
        if !(0..self.w).contains(&x) || !(0..self.h).contains(&y) {
            return None;
        }
        let (i, bit) = self.at(x, y);
        Some((self.buf[i] & bit != 0) as u8)
    }

    fn set(&mut self, x: i64, y: i64, c: bool) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            let (i, bit) = self.at(x, y);
            if c {
                self.buf[i] |= bit;
            } else {
                self.buf[i] &= !bit;
            }
        }
    }

    fn fill_rect(&mut self, x: i64, y: i64, w: i64, h: i64, c: bool) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = (
            x.saturating_add(w).min(self.w),
            y.saturating_add(h).min(self.h),
        );
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if self.format != MONO_VLSB {
            for y in y0..y1 {
                for x in x0..x1 {
                    self.set(x, y, c);
                }
            }
            return;
        }
        // A page (8 rows) at a time: one mask for its bytes
        for page in (y0 >> 3)..=((y1 - 1) >> 3) {
            let top = (y0 - page * 8).max(0);
            let bottom = (y1 - page * 8).min(8);
            let mask = ((1u16 << (bottom - top)) - 1) as u8;
            let mask = mask << top;
            let base = (page * self.stride) as usize;
            for b in &mut self.buf[base + x0 as usize..base + x1 as usize] {
                if c {
                    *b |= mask;
                } else {
                    *b &= !mask;
                }
            }
        }
    }

    /// Bresenham's line, both ends drawn.
    fn line(&mut self, mut x1: i64, mut y1: i64, x2: i64, y2: i64, c: bool) {
        let (dx, dy) = ((x2 - x1).abs(), -(y2 - y1).abs());
        let (sx, sy) = (if x1 < x2 { 1 } else { -1 }, if y1 < y2 { 1 } else { -1 });
        let mut err = dx + dy;
        loop {
            self.set(x1, y1, c);
            if x1 == x2 && y1 == y2 {
                return;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x1 += sx;
            }
            if e2 <= dx {
                err += dx;
                y1 += sy;
            }
        }
    }

    /// Only the set pixels of each letter, in 8x8 cells.
    fn text(&mut self, s: &str, mut x: i64, y: i64, c: bool) {
        for ch in s.chars() {
            let glyph = match ch {
                ' '..='~' => FONT[ch as usize - 32],
                _ => FONT[31], // '?'
            };
            for (k, &bits) in glyph.iter().enumerate() {
                for row in 0..8 {
                    if bits >> row & 1 != 0 {
                        self.set(x + 1 + k as i64, y + row, c);
                    }
                }
            }
            x += 8;
        }
    }

    /// Moves the picture by (dx, dy); what it uncovers keeps its pixels.
    fn scroll(&mut self, dx: i64, dy: i64) {
        let (w, h) = (self.w, self.h);
        // Sideways, then up or down: each pass from the side it moves to
        if dx != 0 && dx.abs() < w {
            for y in 0..h {
                for k in 0..w - dx.abs() {
                    let x = if dx > 0 { w - 1 - k } else { k };
                    let v = self.get(x - dx, y) == Some(1);
                    self.set(x, y, v);
                }
            }
        }
        if dy != 0 && dy.abs() < h {
            for k in 0..h - dy.abs() {
                let y = if dy > 0 { h - 1 - k } else { k };
                for x in 0..w {
                    let v = self.get(x, y - dy) == Some(1);
                    self.set(x, y, v);
                }
            }
        }
    }
}

/// An int argument.
fn int(v: Option<&Value<'_>>) -> Result<i64, Error> {
    v.and_then(|v| v.as_int()).ok_or(Error::TypeError)
}

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    /// `framebuf.FrameBuffer(buf, width, height, format, [stride])`.
    pub(super) fn framebuf_call(&mut self, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let (_, _, len) = self.writable(args[0]).ok_or(Error::TypeError)?;
        let (w, h, format) = (int(args.get(1))?, int(args.get(2))?, int(args.get(3))?);
        let stride = match args.get(4) {
            Some(v) => v.as_int().ok_or(Error::TypeError)?,
            None => w,
        };
        if w < 0 || h < 0 || stride < w || w > 0x7fff || h > 0x7fff || stride > 0x7fff {
            return Err(Error::ValueError);
        }
        let needed = match format {
            MONO_VLSB => (h + 7) / 8 * stride,
            MONO_HLSB | MONO_HMSB => (stride + 7) / 8 * h,
            _ => return Err(Error::ValueError), // (the other formats aren't here)
        };
        if (len as i64) < needed {
            return Err(Error::ValueError); // the buffer is too small
        }
        let stride = if format == MONO_VLSB {
            stride
        } else {
            (stride + 7) / 8 * 8
        };
        let fb = self.new_tuple(&[
            args[0],
            Value::Int(w),
            Value::Int(h),
            Value::Int(format),
            Value::Int(stride),
        ])?;
        if let Value::Obj(r) = fb {
            self.heap.set_kind(r, Kind::FrameBuffer);
        }
        Ok(fb)
    }

    /// Runs `draw` on the pixels of FrameBuffer `r`.
    fn with_canvas<T>(
        &mut self,
        r: ObjRef,
        draw: impl FnOnce(&mut Canvas<'_>) -> T,
    ) -> Result<T, Error> {
        let n = |i| self.slot(r, i).as_int().unwrap_or(0);
        let (w, h, format, stride) = (n(1), n(2), n(3), n(4));
        let (target, start, len) = self.writable(self.slot(r, 0)).ok_or(Error::TypeError)?;
        let needed = if format == MONO_VLSB {
            ((h + 7) / 8 * stride) as usize
        } else {
            (stride / 8 * h) as usize
        };
        if len < needed {
            return Err(Error::ValueError); // (its bytearray shrank)
        }
        let buf = &mut self.heap.bytes_mut(target)[start..start + needed];
        Ok(draw(&mut Canvas {
            buf,
            w,
            h,
            stride,
            format,
        }))
    }

    /// The methods of a FrameBuffer.
    pub(super) fn framebuf_method(
        &mut self,
        r: ObjRef,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let i = |k: usize| int(args.get(k));
        let c = |k: usize| int(args.get(k)).map(|c| c & 1 != 0);
        match (name, args.len()) {
            ("fill", 1) => {
                let c = c(0)?;
                self.with_canvas(r, |cv| cv.fill_rect(0, 0, cv.w, cv.h, c))?;
            }
            ("pixel", 2) => {
                let (x, y) = (i(0)?, i(1)?);
                let v = self.with_canvas(r, |cv| cv.get(x, y))?;
                return Ok(v.map_or(Value::None, |v| Value::Int(v as i64)));
            }
            ("pixel", 3) => {
                let (x, y, c) = (i(0)?, i(1)?, c(2)?);
                self.with_canvas(r, |cv| cv.set(x, y, c))?;
            }
            ("hline", 4) => {
                let (x, y, w, c) = (i(0)?, i(1)?, i(2)?, c(3)?);
                self.with_canvas(r, |cv| cv.fill_rect(x, y, w, 1, c))?;
            }
            ("vline", 4) => {
                let (x, y, h, c) = (i(0)?, i(1)?, i(2)?, c(3)?);
                self.with_canvas(r, |cv| cv.fill_rect(x, y, 1, h, c))?;
            }
            ("fill_rect", 5) | ("rect", 5 | 6) => {
                let (x, y, w, h, c) = (i(0)?, i(1)?, i(2)?, i(3)?, c(4)?);
                let filled = name == "fill_rect" || args.get(5).is_some_and(|f| self.truthy(*f));
                self.with_canvas(r, |cv| {
                    if filled {
                        cv.fill_rect(x, y, w, h, c);
                    } else {
                        // (four edges, as MicroPython draws them, w or h 0 too)
                        cv.fill_rect(x, y, w, 1, c);
                        cv.fill_rect(x, y + h - 1, w, 1, c);
                        cv.fill_rect(x, y, 1, h, c);
                        cv.fill_rect(x + w - 1, y, 1, h, c);
                    }
                })?;
            }
            ("line", 5) => {
                let (x1, y1, x2, y2, c) = (i(0)?, i(1)?, i(2)?, i(3)?, c(4)?);
                self.with_canvas(r, |cv| cv.line(x1, y1, x2, y2, c))?;
            }
            ("text", 3 | 4) => {
                let (x, y) = (i(1)?, i(2)?);
                let c = if args.len() == 4 { c(3)? } else { true };
                let mut copy = [0u8; 256]; // (the text, off the heap the canvas borrows)
                let s = self.str_of(args[0]).ok_or(Error::TypeError)?;
                let mut n = s.len().min(copy.len());
                while !s.is_char_boundary(n) {
                    n -= 1;
                }
                copy[..n].copy_from_slice(&s.as_bytes()[..n]);
                let s = core::str::from_utf8(&copy[..n]).unwrap_or("");
                self.with_canvas(r, |cv| cv.text(s, x, y, c))?;
            }
            ("scroll", 2) => {
                let (dx, dy) = (i(0)?, i(1)?);
                self.with_canvas(r, |cv| cv.scroll(dx, dy))?;
            }
            ("blit", 3 | 4) => {
                let Value::Obj(src) = args[0] else {
                    return Err(Error::TypeError);
                };
                if self.heap.kind(src) != Kind::FrameBuffer {
                    return Err(Error::TypeError);
                }
                let (x, y) = (i(1)?, i(2)?);
                let key = match args.get(3) {
                    Some(k) => k.as_int().ok_or(Error::TypeError)?,
                    None => -1,
                };
                let n = |i| self.slot(src, i).as_int().unwrap_or(0);
                let (sw, sh) = (n(1), n(2));
                // A pixel at a time (the source may be this frame buffer)
                for sy in 0..sh {
                    for sx in 0..sw {
                        let v = self.with_canvas(src, |cv| cv.get(sx, sy))?.unwrap_or(0);
                        if v as i64 != key {
                            self.with_canvas(r, |cv| cv.set(x + sx, y + sy, v != 0))?;
                        }
                    }
                }
            }
            (
                "fill" | "pixel" | "hline" | "vline" | "fill_rect" | "rect" | "line" | "text"
                | "scroll" | "blit",
                _,
            ) => return Err(Error::TypeError),
            _ => return Err(Error::AttributeError),
        }
        Ok(Value::None)
    }
}
