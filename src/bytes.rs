// ============================================================================
// BYTES: b'...' literals, heap bytes, operators, methods, and the core
// `binascii` module
// ============================================================================
//
// Like strings, a bytes value is either `Value::Bytes` (a literal without
// escapes, pointing into the script source) or `Value::HBytes` (created at
// runtime, on the heap). Indexing gives an `int`, as in Python.

use super::{Interpreter, Value};
use crate::heap::{Kind, ObjRef};
use crate::{Error, HardwareBridge, Output};
#[cfg(feature = "stdlib")]
use crate::{HwFn, Module};

/// `import binascii`: hex conversion, used by tools such as Thonny to move
/// file contents over the serial port, and base64 (HTTP's Basic auth, keys
/// and certificates in text).
#[cfg(feature = "stdlib")]
pub(crate) const BINASCII: Module = Module {
    name: "binascii",
    doc: "Hex and base64 conversion of bytes",
    functions: &[
        HwFn::new("hexlify", "data", "bytes -> lowercase hex digits (bytes)"),
        HwFn::new(
            "unhexlify",
            "hexdigits",
            "hex digits (bytes or str) -> bytes",
        ),
        HwFn::new(
            "b2a_base64",
            "data",
            "bytes -> base64 text and '\\n' (bytes)",
        ),
        HwFn::new(
            "a2b_base64",
            "text",
            "base64 (bytes or str; other characters skipped) -> bytes",
        ),
    ],
    constants: &[],
};

const HEX: &[u8; 16] = b"0123456789abcdef";

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    pub(super) fn bytes_of(&self, v: Value<'a>) -> Option<&[u8]> {
        match v {
            Value::Bytes(b) => Some(b),
            Value::HBytes(r) => Some(self.heap.bytes(r)),
            Value::Obj(r) if self.heap.kind(r) == Kind::MemoryView => {
                Some(super::views::memoryview_bytes(&self.heap.view(), r))
            }
            _ => None,
        }
    }

    pub(super) fn is_bytes(v: Value<'a>) -> bool {
        matches!(v, Value::Bytes(_) | Value::HBytes(_))
    }

    /// A `b'...'` literal: zero-copy unless it contains escape sequences.
    pub(super) fn bytes_literal(&mut self, raw: &'a str) -> Result<Value<'a>, Error> {
        if !raw.is_ascii() {
            return Err(Error::InvalidSyntax); // like Python: bytes literals are ASCII
        }
        if !raw.contains('\\') {
            return Ok(Value::Bytes(raw.as_bytes()));
        }
        let mut len = 0;
        decode_bytes_escapes(raw, &mut |_| len += 1)?;
        let r = self.alloc_obj(Kind::Bytes, len)?;
        let dst = self.heap.bytes_mut(r);
        let mut at = 0;
        decode_bytes_escapes(raw, &mut |b| {
            dst[at] = b;
            at += 1;
        })?;
        Ok(Value::HBytes(r))
    }

    /// New heap bytes filled by `fill`.
    fn new_bytes(&mut self, len: usize, fill: impl FnOnce(&mut [u8])) -> Result<Value<'a>, Error> {
        let r = self.alloc_obj(Kind::Bytes, len)?;
        fill(self.heap.bytes_mut(r));
        Ok(Value::HBytes(r))
    }

    /// `b[i]`: the byte as an `int`.
    pub(super) fn bytes_index(
        &mut self,
        obj: Value<'a>,
        index: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        let i = index.as_int().ok_or(Error::TypeError)?;
        let data = self.bytes_of(obj).ok_or(Error::TypeError)?;
        let n = data.len() as i64;
        let i = if i < 0 { i + n } else { i };
        if i < 0 || i >= n {
            return Err(Error::IndexError);
        }
        Ok(Value::Int(data[i as usize] as i64))
    }

    /// `b[a:b]`, clamped like Python.
    pub(super) fn bytes_slice(
        &mut self,
        obj: Value<'a>,
        start: Option<i64>,
        end: Option<i64>,
    ) -> Result<Value<'a>, Error> {
        let n = self.bytes_of(obj).ok_or(Error::TypeError)?.len();
        let (a, b) = super::containers::clamp_slice(start, end, n);
        let kind = self.bytes_kind(obj);
        match obj {
            Value::Bytes(data) => Ok(Value::Bytes(&data[a..b])),
            _ if a == b && kind == Kind::Bytes => Ok(Value::Bytes(b"")),
            _ => {
                let r = self.alloc_obj(kind, b - a)?;
                self.copy_into(obj, a, b, r, 0);
                Ok(Value::HBytes(r))
            }
        }
    }

    /// True for a `bytearray`.
    pub(super) fn is_bytearray(&self, v: Value<'a>) -> bool {
        matches!(v, Value::HBytes(r) if self.heap.kind(r) == Kind::ByteArray)
    }

    /// The kind of what a slice, `+` or `*` of bytes `v` makes: a
    /// bytearray's is a bytearray, as in Python.
    pub(super) fn bytes_kind(&self, v: Value<'a>) -> Kind {
        if self.is_bytearray(v) {
            Kind::ByteArray
        } else {
            Kind::Bytes
        }
    }

    /// A new object of `kind` with the bytes of `v` (rooted).
    pub(super) fn copy_bytes(&mut self, kind: Kind, v: Value<'a>) -> Result<Value<'a>, Error> {
        let n = self.bytes_of(v).ok_or(Error::TypeError)?.len();
        let r = self.alloc_obj(kind, n)?;
        self.copy_into(v, 0, n, r, 0);
        Ok(Value::HBytes(r))
    }

    /// `bytearray()`, `bytearray(n)` (zeros), `bytearray(b)`,
    /// `bytearray(s, 'utf-8')`, `bytearray([1, 2])`: always a new one.
    pub(super) fn bytearray_builtin(&mut self, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let v = match args {
            [] => Value::Bytes(b""),
            [v] if Self::is_bytes(*v) => *v,
            _ => self.bytes_builtin(args)?,
        };
        match v {
            // Made just now by `bytes()`: it becomes the bytearray
            Value::HBytes(r) if !args.contains(&v) => {
                self.heap.set_kind(r, Kind::ByteArray);
                Ok(v)
            }
            _ => {
                let base = self.sp;
                let result = self
                    .push(v)
                    .and_then(|()| self.copy_bytes(Kind::ByteArray, v));
                self.sp = base;
                result
            }
        }
    }

    /// The bytes of `v` for writing into a bytearray: bytes and bytearrays
    /// as they are, other iterables of ints 0-255 as new bytes (`v` and
    /// the result rooted by the caller: it pushes what this returns).
    fn bytes_source(&mut self, v: Value<'a>, into: ObjRef) -> Result<Value<'a>, Error> {
        match v {
            // The bytearray itself: a copy first (its bytes are about to move)
            Value::HBytes(r) if r == into => self.copy_bytes(Kind::Bytes, v),
            _ if Self::is_bytes(v) => Ok(v),
            _ if self.obj_kind(v).is_some() => self.bytes_builtin(&[v]),
            _ => Err(Error::TypeError),
        }
    }

    /// Makes bytearray `r` `len` bytes long (new bytes are zeros); may collect.
    fn bytes_resize(&mut self, r: ObjRef, len: usize) -> Result<(), Error> {
        if self.heap.realloc(r, len) {
            return Ok(());
        }
        self.collect();
        if self.heap.realloc(r, len) {
            return Ok(());
        }
        if self.drop_dict_indexes() {
            self.collect();
        }
        if self.heap.realloc(r, len) {
            Ok(())
        } else {
            Err(Error::OutOfMemory)
        }
    }

    /// Replaces bytes `a..b` of bytearray `r` with `m` bytes, to be written
    /// at `a` (they are zeros until then); may collect.
    fn bytearray_room(&mut self, r: ObjRef, a: usize, b: usize, m: usize) -> Result<(), Error> {
        let n = self.heap.bytes(r).len();
        let len = n - (b - a) + m;
        if len > n {
            self.bytes_resize(r, len)?;
        }
        self.heap.bytes_mut(r).copy_within(b..n, a + m);
        if len < n {
            self.heap.realloc(r, len);
        }
        Ok(())
    }

    /// Replaces bytes `a..b` of bytearray `r` with those of `v` (rooted).
    fn bytearray_splice(
        &mut self,
        r: ObjRef,
        a: usize,
        b: usize,
        v: Value<'a>,
    ) -> Result<(), Error> {
        let base = self.sp;
        let result = (|| {
            let src = self.bytes_source(v, r)?;
            self.push(src)?;
            let m = self.bytes_of(src).map_or(0, <[u8]>::len);
            self.bytearray_room(r, a, b, m)?;
            self.copy_into(src, 0, m, r, a);
            Ok(())
        })();
        self.sp = base;
        result
    }

    /// `ba[i] = x`, `ba[a:b] = data`, and with `v` `None`, `del ba[i]` and
    /// `del ba[a:b]`. Not for bytes (TypeError: they can't change).
    pub(super) fn bytearray_set(
        &mut self,
        r: ObjRef,
        key: Value<'a>,
        v: Option<Value<'a>>,
    ) -> Result<(), Error> {
        if self.heap.kind(r) != Kind::ByteArray {
            return Err(Error::TypeError);
        }
        let n = self.heap.bytes(r).len();
        if self.slice_bounds(key).is_some() {
            let (a, b) = self.slice_range(key, n);
            return match v {
                Some(v) => self.bytearray_splice(r, a, b, v),
                None => self.bytearray_room(r, a, b, 0),
            };
        }
        let i = key.as_int().ok_or(Error::TypeError)?;
        let i = if i < 0 { i + n as i64 } else { i };
        if i < 0 || i >= n as i64 {
            return Err(Error::IndexError);
        }
        let i = i as usize;
        match v {
            Some(v) => {
                self.heap.bytes_mut(r)[i] = byte_value(v)?;
                Ok(())
            }
            None => self.bytearray_room(r, i, i + 1, 0),
        }
    }

    /// Methods that change a bytearray; `None` for the others (those of bytes).
    fn bytearray_method(
        &mut self,
        r: ObjRef,
        name: &str,
        args: &[Value<'a>],
    ) -> Option<Result<Value<'a>, Error>> {
        if !matches!(
            name,
            "append" | "extend" | "insert" | "pop" | "remove" | "clear" | "copy"
        ) {
            return None;
        }
        Some(self.bytearray_call(r, name, args))
    }

    fn bytearray_call(
        &mut self,
        r: ObjRef,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let n = self.heap.bytes(r).len();
        match (name, args) {
            ("append", [x]) => {
                let x = byte_value(*x)?;
                self.bytearray_room(r, n, n, 1)?;
                self.heap.bytes_mut(r)[n] = x;
                Ok(Value::None)
            }
            ("extend", [it]) => self.bytearray_splice(r, n, n, *it).map(|()| Value::None),
            ("insert", [at, x]) => {
                let at = at.as_int().ok_or(Error::TypeError)?;
                let at = (if at < 0 { at + n as i64 } else { at }).clamp(0, n as i64) as usize;
                let x = byte_value(*x)?;
                self.bytearray_room(r, at, at, 1)?;
                self.heap.bytes_mut(r)[at] = x;
                Ok(Value::None)
            }
            ("pop", [] | [_]) => {
                let i = match args.first() {
                    Some(i) => i.as_int().ok_or(Error::TypeError)?,
                    None => -1,
                };
                let i = if i < 0 { i + n as i64 } else { i };
                if i < 0 || i >= n as i64 {
                    return Err(Error::IndexError);
                }
                let x = self.heap.bytes(r)[i as usize];
                self.bytearray_room(r, i as usize, i as usize + 1, 0)?;
                Ok(Value::Int(x as i64))
            }
            ("remove", [x]) => {
                let x = byte_value(*x)?;
                let i = self.heap.bytes(r).iter().position(|&b| b == x);
                let i = i.ok_or(Error::ValueError)?;
                self.bytearray_room(r, i, i + 1, 0)?;
                Ok(Value::None)
            }
            ("clear", []) => {
                self.heap.realloc(r, 0);
                Ok(Value::None)
            }
            ("copy", []) => self.copy_bytes(Kind::ByteArray, Value::HBytes(r)),
            _ => Err(Error::TypeError),
        }
    }

    /// `b.method(args)` for bytes.
    pub(super) fn bytes_method(
        &mut self,
        v: Value<'a>,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        if let Value::HBytes(r) = v {
            if self.heap.kind(r) == Kind::ByteArray {
                if let Some(result) = self.bytearray_method(r, name, args) {
                    return result;
                }
            }
        }
        let data = self.bytes_of(v).ok_or(Error::TypeError)?;
        let needle = args.first().and_then(|&a| self.bytes_of(a));
        match (name, args.len()) {
            ("hex", 0) => {
                let len = data.len() * 2;
                let r = self.alloc_obj(Kind::Str, len)?;
                self.copy_hex(v, r);
                Ok(Value::HStr(r))
            }
            ("decode", 0 | 1) => {
                if core::str::from_utf8(data).is_err() {
                    return Err(Error::ValueError); // UnicodeDecodeError in Python
                }
                match v {
                    Value::Bytes(b) => Ok(Value::Str(core::str::from_utf8(b).unwrap_or(""))),
                    _ => {
                        let r = self.alloc_obj(Kind::Str, data.len())?;
                        self.copy_into(v, 0, usize::MAX, r, 0);
                        Ok(Value::HStr(r))
                    }
                }
            }
            ("startswith", 1) => Ok(Value::Bool(
                data.starts_with(needle.ok_or(Error::TypeError)?),
            )),
            ("endswith", 1) => Ok(Value::Bool(data.ends_with(needle.ok_or(Error::TypeError)?))),
            ("find", 1) => {
                let needle = needle.ok_or(Error::TypeError)?;
                Ok(Value::Int(
                    find_bytes(data, needle).map_or(-1, |i| i as i64),
                ))
            }
            ("rfind", 1) => {
                let needle = needle.ok_or(Error::TypeError)?;
                let last = (0..=data.len().saturating_sub(needle.len()))
                    .rev()
                    .find(|&i| data[i..].starts_with(needle));
                Ok(Value::Int(last.map_or(-1, |i| i as i64)))
            }
            _ => Err(Error::AttributeError),
        }
    }

    /// Writes the hex digits of bytes `v` into string/bytes object `dst`.
    fn copy_hex(&mut self, v: Value<'a>, dst: crate::heap::ObjRef) {
        match v {
            Value::Bytes(data) => hex_into(data, self.heap.bytes_mut(dst)),
            Value::HBytes(src) => {
                let (data, out) = self.heap.src_dst(src, dst);
                hex_into(data, out);
            }
            // A memoryview: a byte at a time (the heap is borrowed in turn)
            _ => {
                let n = self.bytes_of(v).map_or(0, <[u8]>::len);
                for i in 0..n {
                    let b = self.bytes_of(v).map_or(0, |d| d[i]);
                    hex_into(&[b], &mut self.heap.bytes_mut(dst)[2 * i..2 * i + 2]);
                }
            }
        }
    }

    /// `bytes()`, `bytes(n)`, `bytes(b)`, `bytes(s, 'utf-8')`.
    pub(super) fn bytes_builtin(&mut self, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        match args {
            [] => Ok(Value::Bytes(b"")),
            [v] if self.is_bytearray(*v) || self.is_memoryview(*v) => {
                self.copy_bytes(Kind::Bytes, *v)
            }
            [v] if Self::is_bytes(*v) => Ok(*v),
            [n] if n.as_int().is_some() => {
                let n = n.as_int().unwrap_or(0);
                if n < 0 {
                    return Err(Error::ValueError);
                }
                if n as usize > self.heap.capacity() {
                    return Err(Error::OutOfMemory);
                }
                self.new_bytes(n as usize, |_| {})
            }
            [s, _encoding] if Self::is_str(*s) => self.encode(*s),
            // `bytes([0x00, 0xAF])`, `bytes(range(16))`: from integers 0-255
            [it] if self.obj_kind(*it).is_some() => {
                let n = self.container_len(*it).ok_or(Error::TypeError)?;
                let r = self.alloc_obj(Kind::Bytes, n)?;
                let mut state = 0;
                for i in 0..n {
                    let v = self.iter_next(*it, &mut state)?.ok_or(Error::ValueError)?;
                    let b = v.as_int().ok_or(Error::TypeError)?;
                    let b = u8::try_from(b).map_err(|_| Error::ValueError)?;
                    self.heap.bytes_mut(r)[i] = b;
                }
                Ok(Value::HBytes(r))
            }
            _ => Err(Error::TypeError),
        }
    }

    /// `s.encode()`: the UTF-8 bytes of a string (zero-copy for source strings).
    pub(super) fn encode(&mut self, s: Value<'a>) -> Result<Value<'a>, Error> {
        match s {
            Value::Str(text) => Ok(Value::Bytes(text.as_bytes())),
            Value::HStr(_) => {
                let len = self.str_of(s).map_or(0, str::len);
                let r = self.alloc_obj(Kind::Bytes, len)?;
                self.copy_into(s, 0, usize::MAX, r, 0);
                Ok(Value::HBytes(r))
            }
            _ => Err(Error::TypeError),
        }
    }

    /// Functions of the core modules (`binascii`).
    pub(super) fn core_module_call(
        &mut self,
        module: &str,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        match (module, name, args) {
            ("os", _, _) => self.os_call(name, args),
            ("gc", "collect", _) => {
                // Everything that can go: the dicts' hash indexes too
                self.drop_dict_indexes();
                self.collect();
                Ok(Value::None)
            }
            ("gc", "mem_free", _) => {
                Ok(Value::Int((self.heap.capacity() - self.heap.used()) as i64))
            }
            ("gc", "mem_alloc", _) => Ok(Value::Int(self.heap.used() as i64)),
            ("gc", "objects_free", _) => Ok(Value::Int(
                (self.heap.table_len() - self.heap.objects()) as i64,
            )),
            ("gc", "isenabled", _) => Ok(Value::Bool(true)),
            ("gc", "enable" | "disable", _) => Ok(Value::None),
            ("math", _, _) => self.math_call(name, args),
            #[cfg(feature = "stdlib")]
            ("struct", _, _) => self.struct_call(name, args),
            #[cfg(feature = "stdlib")]
            ("_stdin", _, _) => self.stdin_call(name, args),
            #[cfg(feature = "framebuf")]
            ("framebuf", _, _) => self.framebuf_call(args),
            ("sys", "exit", _) => {
                let class = super::exceptions::class_by_name("SystemExit").unwrap_or(0);
                Err(self.raise_new(class, args.first().copied()))
            }
            ("binascii", "hexlify", [v]) => {
                let len = self.bytes_of(*v).ok_or(Error::TypeError)?.len() * 2;
                let r = self.alloc_obj(Kind::Bytes, len)?;
                self.copy_hex(*v, r);
                Ok(Value::HBytes(r))
            }
            ("binascii", "unhexlify", [v]) => {
                let digits: &[u8] = match self.bytes_of(*v) {
                    Some(b) => b,
                    None => self.str_of(*v).ok_or(Error::TypeError)?.as_bytes(),
                };
                if !digits.len().is_multiple_of(2) || !digits.iter().all(u8::is_ascii_hexdigit) {
                    return Err(Error::ValueError); // binascii.Error in Python
                }
                let len = digits.len() / 2;
                let r = self.alloc_obj(Kind::Bytes, len)?;
                // Re-read the digits after the allocation (the heap may have moved)
                let v = *v;
                for i in 0..len {
                    let pair = match self.bytes_of(v) {
                        Some(b) => [b[2 * i], b[2 * i + 1]],
                        None => {
                            let s = self.str_of(v).unwrap_or("").as_bytes();
                            [s[2 * i], s[2 * i + 1]]
                        }
                    };
                    self.heap.bytes_mut(r)[i] = hex_value(pair[0]) << 4 | hex_value(pair[1]);
                }
                Ok(Value::HBytes(r))
            }
            ("binascii", "b2a_base64", [v]) => {
                let n = self.bytes_of(*v).ok_or(Error::TypeError)?.len();
                self.base64_convert(*v, n.div_ceil(3) * 4 + 1, base64_encode)
            }
            ("binascii", "a2b_base64", [v]) => {
                let text = match self.bytes_of(*v) {
                    Some(b) => b,
                    None => self.str_of(*v).ok_or(Error::TypeError)?.as_bytes(),
                };
                // binascii.Error in Python (a ValueError)
                let n = base64_decoded_len(text).ok_or(Error::ValueError)?;
                self.base64_convert(*v, n, base64_decode)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    /// `convert(v's bytes or text, out)` into new bytes of `len` (`v` read
    /// after the allocation: the heap may move).
    fn base64_convert(
        &mut self,
        v: Value<'a>,
        len: usize,
        convert: fn(&[u8], &mut [u8]),
    ) -> Result<Value<'a>, Error> {
        let base = self.sp;
        let result = (|| {
            // A memoryview: its bytes copied first
            let v = if self.is_memoryview(v) {
                let copy = self.copy_bytes(Kind::Bytes, v)?;
                self.push(copy)?;
                copy
            } else {
                v
            };
            let r = self.alloc_obj(Kind::Bytes, len)?;
            match v {
                Value::Bytes(d) => convert(d, self.heap.bytes_mut(r)),
                Value::Str(t) => convert(t.as_bytes(), self.heap.bytes_mut(r)),
                Value::HBytes(src) | Value::HStr(src) => {
                    let (d, out) = self.heap.src_dst(src, r);
                    convert(d, out);
                }
                _ => return Err(Error::TypeError),
            }
            Ok(Value::HBytes(r))
        })();
        self.sp = base;
        result
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `data` as base64 with `=` padding and a `\n`, into `out` (its length).
fn base64_encode(data: &[u8], out: &mut [u8]) {
    for (i, chunk) in data.chunks(3).enumerate() {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for j in 0..4 {
            out[4 * i + j] = if j <= chunk.len() {
                BASE64[(n >> (18 - 6 * j) & 63) as usize]
            } else {
                b'='
            };
        }
    }
    if let Some(last) = out.last_mut() {
        *last = b'\n';
    }
}

fn base64_value(c: u8) -> Option<u8> {
    BASE64.iter().position(|&x| x == c).map(|i| i as u8)
}

/// The bytes base64 `text` holds, or `None` if its padding is wrong (as
/// CPython, characters outside the alphabet are skipped; the data ends at
/// the first `=`).
fn base64_decoded_len(text: &[u8]) -> Option<usize> {
    let mut digits = 0;
    let mut pads = 0;
    for &c in text {
        if c == b'=' {
            pads += 1;
        } else if pads == 0 && base64_value(c).is_some() {
            digits += 1;
        }
    }
    match digits % 4 {
        0 => Some(digits / 4 * 3),
        1 => None,
        rem if pads >= 4 - rem => Some(digits / 4 * 3 + rem - 1),
        _ => None, // Incorrect padding
    }
}

fn base64_decode(text: &[u8], out: &mut [u8]) {
    let (mut acc, mut bits, mut at) = (0u32, 0, 0);
    for &c in text {
        if c == b'=' {
            break;
        }
        let Some(v) = base64_value(c) else { continue };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if at < out.len() {
                out[at] = (acc >> bits) as u8;
                at += 1;
            }
        }
    }
}

/// A byte given as an int (`ba[i] = x`, `ba.append(x)`).
pub(super) fn byte_value(v: Value<'_>) -> Result<u8, Error> {
    let x = v.as_int().ok_or(Error::TypeError)?;
    u8::try_from(x).map_err(|_| Error::ValueError)
}

fn hex_into(data: &[u8], out: &mut [u8]) {
    for (i, b) in data.iter().enumerate() {
        out[2 * i] = HEX[(b >> 4) as usize];
        out[2 * i + 1] = HEX[(b & 0xF) as usize];
    }
}

fn hex_value(c: u8) -> u8 {
    (c as char).to_digit(16).unwrap_or(0) as u8
}

pub(crate) fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Decodes the escape sequences of a bytes literal: `\xNN`, octal, `\n`...
/// (`\u` isn't an escape in bytes, so it stays as written, like in Python).
fn decode_bytes_escapes(raw: &str, sink: &mut dyn FnMut(u8)) -> Result<(), Error> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c != b'\\' || i == bytes.len() {
            sink(c);
            continue;
        }
        let e = bytes[i];
        i += 1;
        let simple = match e {
            b'\\' => Some(b'\\'),
            b'\'' => Some(b'\''),
            b'"' => Some(b'"'),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'a' => Some(0x07),
            b'b' => Some(0x08),
            b'f' => Some(0x0C),
            b'v' => Some(0x0B),
            _ => None,
        };
        match (simple, e) {
            (Some(b), _) => sink(b),
            (None, b'x') => {
                let hi = bytes.get(i).and_then(|&c| (c as char).to_digit(16));
                let lo = bytes.get(i + 1).and_then(|&c| (c as char).to_digit(16));
                match (hi, lo) {
                    (Some(h), Some(l)) => sink((h * 16 + l) as u8),
                    _ => return Err(Error::InvalidSyntax),
                }
                i += 2;
            }
            (None, b'0'..=b'7') => {
                let mut code = (e - b'0') as u32;
                for _ in 0..2 {
                    match bytes.get(i) {
                        Some(&d @ b'0'..=b'7') => {
                            code = code * 8 + (d - b'0') as u32;
                            i += 1;
                        }
                        _ => break,
                    }
                }
                if code > 0xFF {
                    return Err(Error::InvalidSyntax);
                }
                sink(code as u8);
            }
            (None, other) => {
                sink(b'\\');
                sink(other);
            }
        }
    }
    Ok(())
}

/// Writes bytes as a Python literal: `b'...'` with CPython's escapes.
pub(crate) fn write_bytes_repr(data: &[u8], sink: &mut dyn FnMut(&str)) {
    let quote = if data.contains(&b'\'') && !data.contains(&b'"') {
        b'"'
    } else {
        b'\''
    };
    sink("b");
    sink(if quote == b'"' { "\"" } else { "'" });
    for &b in data {
        match b {
            b'\\' => sink("\\\\"),
            b'\n' => sink("\\n"),
            b'\r' => sink("\\r"),
            b'\t' => sink("\\t"),
            b if b == quote => sink(if quote == b'\'' { "\\'" } else { "\\\"" }),
            0x20..=0x7E => {
                let one = [b];
                sink(core::str::from_utf8(&one).unwrap_or("?"));
            }
            _ => {
                let esc = [b'\\', b'x', HEX[(b >> 4) as usize], HEX[(b & 0xF) as usize]];
                sink(core::str::from_utf8(&esc).unwrap_or("?"));
            }
        }
    }
    sink(if quote == b'"' { "\"" } else { "'" });
}
