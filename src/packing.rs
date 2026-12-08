// ============================================================================
// STRUCT: values packed into bytes and back (`import struct`, or `ustruct`)
// ============================================================================
//
// CPython's format strings. An optional first character gives the byte
// order: `<` little-endian, `>` or `!` big-endian (network order), `=`
// native order without alignment, `@` (the default) native order with each
// item aligned to its size. Then items, each an optional repeat count and a
// code; spaces between items are ignored:
//
//   x pad byte (no value)    c bytes of length 1    ? bool
//   b/B 1-byte int           h/H 2-byte int         i/I, l/L 4-byte int
//   q/Q 8-byte int           f float (4 bytes)      d float (8 bytes)
//   s bytes: `4s` is one value of 4 bytes (cut, or padded with zeros)
//
// Lower case is signed, upper case unsigned. Native is little-endian with a
// 32-bit board's sizes: `l` and `L` are 4 bytes everywhere (on a 64-bit PC
// CPython's native `l` is 8), so files and protocols should give `<` or `>`.
// `f` and `d` need floats (the medium level and up).
//
// Errors are CPython's `struct.error` as ValueError (a bad format, a value
// out of range, the wrong number of values, a buffer of the wrong size), or
// TypeError (a value of the wrong type). `Q` values above 2**63-1 can't be
// unpacked (ints are 64-bit signed): OverflowError.
//
// `struct.Struct(fmt)` keeps a format for its methods (`s.pack(...)`,
// `s.unpack(data)`, ..., `s.size`, `s.format`). `iter_unpack(fmt, data)`
// gives a list of the tuples (CPython: an iterator), one per `calcsize(fmt)`
// bytes. (MicroPython has neither.)

use super::{Interpreter, Value, CORE_MODULES, MAX_CALL_ARGS};
use crate::heap::{Kind, ObjRef};
use crate::{Error, HardwareBridge, HwFn, Module, Output};

/// `import struct`.
pub(crate) const STRUCT: Module = Module {
    name: "struct",
    doc: "Values to bytes and back (registers, packets, file records)",
    functions: &[
        HwFn::new("calcsize", "fmt", "how many bytes fmt takes"),
        HwFn::with_args(
            "pack",
            1,
            u8::MAX,
            "fmt, v1, v2, ...",
            "the values as bytes",
        ),
        HwFn::with_args(
            "pack_into",
            3,
            u8::MAX,
            "fmt, buffer, offset, v1, ...",
            "the values into a bytearray at offset",
        ),
        HwFn::new(
            "unpack",
            "fmt, data",
            "a tuple of the values in data (calcsize(fmt) bytes)",
        ),
        HwFn::with_args(
            "unpack_from",
            2,
            3,
            "fmt, data, [offset]",
            "a tuple of the values at offset (0)",
        ),
        HwFn::new(
            "iter_unpack",
            "fmt, data",
            "a list of the tuples in data, calcsize(fmt) bytes each",
        ),
        HwFn::new(
            "Struct",
            "fmt",
            "fmt kept: s.pack(...), s.unpack(data), s.size",
        ),
    ],
    constants: &[],
};

/// `struct.Struct`, the type of its objects.
pub(super) fn struct_type<'a>() -> Value<'a> {
    let index = |found: Option<usize>| found.unwrap_or(0) as u8;
    Value::NativeFn {
        module: index(CORE_MODULES.iter().position(|m| m.name == STRUCT.name)),
        func: index(STRUCT.functions.iter().position(|f| f.name == "Struct")),
    }
}

/// One item of a format: its code, repeat count and offset.
#[derive(Clone, Copy)]
struct Item {
    code: u8,
    count: usize,
    at: usize,
}

/// Reads a format item by item. It doesn't keep the text, which may be a
/// heap string: each step is given it again (the heap may have moved).
struct Format {
    i: usize,
    big: bool,
    align: bool,
    /// The size so far.
    at: usize,
}

impl Format {
    fn new(fmt: &[u8]) -> Self {
        let (big, align, i) = match fmt.first() {
            Some(b'<' | b'=') => (false, false, 1),
            Some(b'>' | b'!') => (true, false, 1),
            Some(b'@') => (false, true, 1),
            _ => (false, true, 0),
        };
        Format {
            i,
            big,
            align,
            at: 0,
        }
    }

    /// The next item; `None` at the end.
    fn next(&mut self, fmt: &[u8]) -> Result<Option<Item>, Error> {
        while fmt.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
        let Some(&first) = fmt.get(self.i) else {
            return Ok(None);
        };
        let mut count = 1usize;
        if first.is_ascii_digit() {
            count = 0;
            while let Some(&d) = fmt.get(self.i).filter(|d| d.is_ascii_digit()) {
                count = count
                    .checked_mul(10)
                    .and_then(|n| n.checked_add((d - b'0') as usize))
                    .ok_or(Error::ValueError)?;
                self.i += 1;
            }
        }
        // (a count without a code, or a code CPython doesn't have)
        let code = *fmt.get(self.i).ok_or(Error::ValueError)?;
        let size = size_of(code).ok_or(Error::ValueError)?;
        self.i += 1;
        if self.align {
            self.at = self.at.next_multiple_of(size);
        }
        let item = Item {
            code,
            count,
            at: self.at,
        };
        self.at = count
            .checked_mul(size)
            .and_then(|n| n.checked_add(self.at))
            .ok_or(Error::ValueError)?;
        Ok(Some(item))
    }
}

/// The size of one value of `code` (of one byte for `s`).
fn size_of(code: u8) -> Option<usize> {
    Some(match code {
        b'x' | b'c' | b'b' | b'B' | b'?' | b's' => 1,
        b'h' | b'H' => 2,
        b'i' | b'I' | b'l' | b'L' => 4,
        b'q' | b'Q' => 8,
        #[cfg(feature = "float")]
        b'f' => 4,
        #[cfg(feature = "float")]
        b'd' => 8,
        _ => return None,
    })
}

/// How many values an item takes (pack) or gives (unpack).
fn values_of(item: Item) -> usize {
    match item.code {
        b'x' => 0,
        b's' => 1,
        _ => item.count,
    }
}

/// The range of an int code.
fn int_range(code: u8) -> (i64, i64) {
    match code {
        b'b' => (i8::MIN.into(), i8::MAX.into()),
        b'B' => (0, u8::MAX.into()),
        b'h' => (i16::MIN.into(), i16::MAX.into()),
        b'H' => (0, u16::MAX.into()),
        b'i' | b'l' => (i32::MIN.into(), i32::MAX.into()),
        b'I' | b'L' => (0, u32::MAX.into()),
        b'Q' => (0, i64::MAX),
        _ => (i64::MIN, i64::MAX),
    }
}

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    /// The text of a format: a str (or bytes, as CPython allows).
    fn format_text(&self, v: Value<'a>) -> Result<&[u8], Error> {
        match self.str_of(v) {
            Some(s) => Ok(s.as_bytes()),
            None => self.bytes_of(v).ok_or(Error::TypeError),
        }
    }

    /// The size and the number of values of format `fmt`.
    fn measure(&self, fmt: Value<'a>) -> Result<(usize, usize), Error> {
        let text = self.format_text(fmt)?;
        let mut f = Format::new(text);
        let mut values = 0;
        while let Some(item) = f.next(text)? {
            values += values_of(item);
        }
        Ok((f.at, values))
    }

    /// The functions of `struct`.
    pub(super) fn struct_call(
        &mut self,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let fmt = args[0];
        let (size, count) = self.measure(fmt)?;
        match name {
            "calcsize" => Ok(Value::Int(size as i64)),
            "pack" => {
                if args.len() - 1 != count {
                    return Err(Error::ValueError);
                }
                let r = self.alloc_obj(Kind::Bytes, size)?;
                self.pack_values(fmt, r, 0, &args[1..])?;
                Ok(Value::HBytes(r))
            }
            "pack_into" => {
                // (a bytearray, or a memoryview on one; bytes can't change)
                let buffer = args[1];
                let (r, start, _) = self.writable(buffer).ok_or(Error::TypeError)?;
                if args.len() - 3 != count {
                    return Err(Error::ValueError);
                }
                let at = start + self.struct_offset(buffer, args[2], size)?;
                self.heap.bytes_mut(r)[at..at + size].fill(0);
                self.pack_values(fmt, r, at, &args[3..])?;
                Ok(Value::None)
            }
            "unpack" => {
                if self.bytes_of(args[1]).ok_or(Error::TypeError)?.len() != size {
                    return Err(Error::ValueError);
                }
                self.unpack_values(fmt, args[1], 0, count)
            }
            "unpack_from" => {
                let at = self.struct_offset(
                    args[1],
                    args.get(2).copied().unwrap_or(Value::Int(0)),
                    size,
                )?;
                self.unpack_values(fmt, args[1], at, count)
            }
            "iter_unpack" => {
                let len = self.bytes_of(args[1]).ok_or(Error::TypeError)?.len();
                if size == 0 || len % size != 0 {
                    return Err(Error::ValueError);
                }
                let list = self.new_container(Kind::List, len / size)?;
                self.push(Value::Obj(list))?; // rooted while tuples are made
                let result = (|| {
                    for i in 0..len / size {
                        let t = self.unpack_values(fmt, args[1], i * size, count)?;
                        self.set_slot(list, i, t);
                        self.set_count(list, i + 1);
                    }
                    Ok(Value::Obj(list))
                })();
                self.sp -= 1;
                result
            }
            "Struct" => {
                let fmt = self.stored(fmt)?; // (a literal's text goes to the heap)
                let s = self.new_tuple(&[fmt])?;
                if let Value::Obj(r) = s {
                    self.heap.set_kind(r, Kind::Struct);
                }
                Ok(s)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    /// `s.pack(...)` and the other functions, with the format of Struct `r`.
    pub(super) fn struct_method(
        &mut self,
        r: ObjRef,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let spec = STRUCT
            .functions
            .iter()
            .find(|f| f.name == name && !matches!(name, "calcsize" | "Struct"))
            .ok_or(Error::AttributeError)?;
        let mut all = [Value::None; MAX_CALL_ARGS + 1];
        let all = all
            .get_mut(..args.len() + 1)
            .ok_or(Error::TooManyArguments)?;
        all[0] = self.slot(r, 0);
        all[1..].copy_from_slice(args);
        if all.len() < spec.min_args as usize || all.len() > spec.max_args as usize {
            return Err(Error::TypeError);
        }
        self.struct_call(name, all)
    }

    /// `s.size` and `s.format` of Struct `r`.
    pub(super) fn struct_attr(&self, r: ObjRef, name: &str) -> Result<Option<Value<'a>>, Error> {
        let fmt = self.slot(r, 0);
        Ok(match name {
            "size" => Some(Value::Int(self.measure(fmt)?.0 as i64)),
            "format" => Some(fmt),
            _ => None,
        })
    }

    /// Where `size` bytes start in `buffer` at `offset` (from the end when
    /// negative); ValueError if they don't fit.
    fn struct_offset(
        &self,
        buffer: Value<'a>,
        offset: Value<'a>,
        size: usize,
    ) -> Result<usize, Error> {
        let len = self.bytes_of(buffer).ok_or(Error::TypeError)?.len() as i64;
        let mut at = offset.as_int().ok_or(Error::TypeError)?;
        if at < 0 {
            at += len;
        }
        if at < 0 || at.saturating_add(size as i64) > len {
            return Err(Error::ValueError);
        }
        Ok(at as usize)
    }

    /// Writes `values` as format `fmt` into `r` from byte `base` (zeros
    /// there already).
    fn pack_values(
        &mut self,
        fmt: Value<'a>,
        r: ObjRef,
        base: usize,
        values: &[Value<'a>],
    ) -> Result<(), Error> {
        let mut f = Format::new(self.format_text(fmt)?);
        let mut values = values.iter().copied();
        while let Some(item) = f.next(self.format_text(fmt)?)? {
            let at = base + item.at;
            match item.code {
                b'x' => {}
                b's' => {
                    let v = values.next().ok_or(Error::ValueError)?;
                    let len = self.bytes_of(v).ok_or(Error::TypeError)?.len();
                    self.copy_into(v, 0, len.min(item.count), r, at);
                }
                code => {
                    let size = size_of(code).unwrap_or(1);
                    for k in 0..item.count {
                        let v = values.next().ok_or(Error::ValueError)?;
                        let mut bytes = self.item_bytes(code, v)?;
                        let bytes = &mut bytes[..size];
                        if f.big {
                            bytes.reverse();
                        }
                        let at = at + k * size;
                        self.heap.bytes_mut(r)[at..at + size].copy_from_slice(bytes);
                    }
                }
            }
        }
        Ok(())
    }

    /// One value of `code`, little-endian.
    fn item_bytes(&self, code: u8, v: Value<'a>) -> Result<[u8; 8], Error> {
        let mut out = [0u8; 8];
        match code {
            b'c' => match self.bytes_of(v).ok_or(Error::TypeError)? {
                &[b] => out[0] = b,
                _ => return Err(Error::ValueError),
            },
            b'?' => out[0] = self.truthy(v) as u8,
            #[cfg(feature = "float")]
            b'f' => {
                let x = crate::float_to_f64(super::floats::as_float(v).ok_or(Error::TypeError)?);
                let y = x as f32;
                if y.is_infinite() && x.is_finite() {
                    return Err(Error::Overflow); // too large for 4 bytes
                }
                out[..4].copy_from_slice(&y.to_le_bytes());
            }
            #[cfg(feature = "float")]
            b'd' => {
                let x = super::floats::as_float(v).ok_or(Error::TypeError)?;
                out = crate::float_to_f64(x).to_le_bytes();
            }
            _ => {
                let n = v.as_int().ok_or(Error::TypeError)?;
                let (low, high) = int_range(code);
                if n < low || n > high {
                    return Err(Error::ValueError);
                }
                out = n.to_le_bytes();
            }
        }
        Ok(out)
    }

    /// The tuple of the `count` values of format `fmt` in `data` from byte
    /// `base` (the bytes are there).
    fn unpack_values(
        &mut self,
        fmt: Value<'a>,
        data: Value<'a>,
        base: usize,
        count: usize,
    ) -> Result<Value<'a>, Error> {
        let t = self.new_container(Kind::Tuple, count)?;
        self.push(Value::Obj(t))?; // rooted while bytes values are made
        let result = (|| {
            let mut f = Format::new(self.format_text(fmt)?);
            let mut k = 0;
            while let Some(item) = f.next(self.format_text(fmt)?)? {
                let at = base + item.at;
                let v = match item.code {
                    b'x' => continue,
                    b's' => {
                        let r = self.alloc_obj(Kind::Bytes, item.count)?;
                        self.copy_into(data, at, at + item.count, r, 0);
                        self.set_slot(t, k, Value::HBytes(r));
                        k += 1;
                        self.set_count(t, k);
                        continue;
                    }
                    code => code,
                };
                let size = size_of(v).unwrap_or(1);
                for j in 0..item.count {
                    let at = at + j * size;
                    let value = if v == b'c' {
                        let r = self.alloc_obj(Kind::Bytes, 1)?;
                        self.copy_into(data, at, at + 1, r, 0);
                        Value::HBytes(r)
                    } else {
                        let mut bytes = [0u8; 8];
                        bytes[..size].copy_from_slice(
                            &self.bytes_of(data).ok_or(Error::TypeError)?[at..at + size],
                        );
                        if f.big {
                            bytes[..size].reverse();
                        }
                        item_value(v, size, bytes)?
                    };
                    self.set_slot(t, k, value);
                    k += 1;
                    self.set_count(t, k);
                }
            }
            Ok(Value::Obj(t))
        })();
        self.sp -= 1;
        result
    }
}

/// A value of `code` from its `size` little-endian bytes.
#[allow(clippy::unnecessary_cast)] // (a float's type is f32 or f64)
fn item_value<'a>(code: u8, size: usize, bytes: [u8; 8]) -> Result<Value<'a>, Error> {
    let raw = u64::from_le_bytes(bytes);
    Ok(match code {
        b'?' => Value::Bool(raw != 0),
        #[cfg(feature = "float")]
        b'f' => Value::Float(f32::from_bits(raw as u32) as crate::Float),
        #[cfg(feature = "float")]
        b'd' => Value::Float(f64::from_bits(raw) as crate::Float),
        b'b' | b'h' | b'i' | b'l' | b'q' => {
            let shift = 64 - 8 * size as u32;
            Value::Int(((raw << shift) as i64) >> shift)
        }
        _ => Value::Int(i64::try_from(raw).map_err(|_| Error::Overflow)?),
    })
}
