// ============================================================================
// MEMORYVIEW: a window on bytes or a bytearray, without copying them
// ============================================================================
//
// `memoryview(buf)` is laid out like a tuple `(buf, start, stop)` (so the
// collector keeps `buf` alive). Its slices are views too: `mv[4:]` points at
// the same bytes, so `uart.readinto(mv[n:])` or `mv[2:4] = b'ab'` fill a part
// of a bytearray in place. A view on bytes is read-only.
//
// Reading goes through `bytes_of` (which gives a view's bytes), so a view
// works wherever bytes are read: `len`, `==`, `in`, iteration, `bytes()`,
// `f.write()`, `struct.unpack()`, the board's functions. Not like CPython:
// a bytearray with views can still grow or shrink (the views see what is
// left of their range), and views can't be hashed.

use super::{Interpreter, Value};
use crate::heap::{HeapView, Kind, ObjRef};
use crate::{Error, HardwareBridge, Output};

/// The bytes of memoryview `r` (in a heap view).
pub(super) fn memoryview_bytes<'h>(view: &HeapView<'h>, r: ObjRef) -> &'h [u8] {
    let base: &'h [u8] = match super::containers::slot(view, r, 0) {
        Value::HBytes(b) => view.bytes(b),
        _ => &[], // (empty bytes)
    };
    let (a, b) = view_range(view, r, base.len());
    &base[a..b]
}

/// The range of memoryview `r` in its base of `len` bytes now.
fn view_range(view: &HeapView<'_>, r: ObjRef, len: usize) -> (usize, usize) {
    let bound = |i| match super::containers::slot(view, r, i) {
        Value::Int(n) => (n as usize).min(len),
        _ => 0,
    };
    let a = bound(1);
    (a, bound(2).max(a))
}

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    pub(super) fn is_memoryview(&self, v: Value<'a>) -> bool {
        self.obj_kind(v) == Some(Kind::MemoryView)
    }

    /// The base of memoryview `r`, and the range it sees.
    pub(super) fn view_parts(&self, r: ObjRef) -> (Value<'a>, usize, usize) {
        let base = self.slot(r, 0);
        let len = self.bytes_of(base).map_or(0, <[u8]>::len);
        let (a, b) = view_range(&self.heap.view(), r, len);
        (base, a, b)
    }

    /// `memoryview(obj)`: of bytes, a bytearray or another memoryview.
    pub(super) fn memoryview_builtin(&mut self, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let &[v] = args else {
            return Err(Error::TypeError);
        };
        if let Value::Obj(r) = v {
            if !self.is_memoryview(v) {
                return Err(Error::TypeError);
            }
            let (base, a, b) = self.view_parts(r);
            return self.new_view(base, a, b);
        }
        let len = self.bytes_of(v).ok_or(Error::TypeError)?.len();
        self.new_view(v, 0, len)
    }

    /// A view on bytes `a..b` of `base` (bytes or a bytearray, rooted).
    fn new_view(&mut self, base: Value<'a>, a: usize, b: usize) -> Result<Value<'a>, Error> {
        let base = self.stored(base)?; // (a literal's bytes go to the heap)
        let view = self.new_tuple(&[base, Value::Int(a as i64), Value::Int(b as i64)])?;
        if let Value::Obj(r) = view {
            self.heap.set_kind(r, Kind::MemoryView);
        }
        Ok(view)
    }

    /// `mv[i]`: the byte as an int.
    pub(super) fn memoryview_index(&self, r: ObjRef, index: Value<'a>) -> Result<Value<'a>, Error> {
        let data = memoryview_bytes(&self.heap.view(), r);
        let i = index.as_int().ok_or(Error::TypeError)?;
        let i = if i < 0 { i + data.len() as i64 } else { i };
        usize::try_from(i)
            .ok()
            .and_then(|i| data.get(i))
            .map(|&b| Value::Int(b as i64))
            .ok_or(Error::IndexError)
    }

    /// `mv[a:b]`: a view on the same bytes.
    pub(super) fn memoryview_slice(
        &mut self,
        r: ObjRef,
        start: Option<i64>,
        end: Option<i64>,
    ) -> Result<Value<'a>, Error> {
        let (base, a, b) = self.view_parts(r);
        let (x, y) = super::containers::clamp_slice(start, end, b - a);
        self.new_view(base, a + x, a + y)
    }

    /// `mv[i] = x` and `mv[a:b] = data` (exactly `b - a` bytes): into the
    /// bytearray it views; TypeError for a view on bytes.
    pub(super) fn memoryview_set(
        &mut self,
        r: ObjRef,
        key: Value<'a>,
        v: Value<'a>,
    ) -> Result<(), Error> {
        let (target, a, n) = self.writable(Value::Obj(r)).ok_or(Error::TypeError)?;
        if self.slice_bounds(key).is_some() {
            let (x, y) = self.slice_range(key, n);
            if self.bytes_of(v).ok_or(Error::TypeError)?.len() != y - x {
                return Err(Error::ValueError); // a view can't change its size
            }
            self.copy_into(v, 0, y - x, target, a + x);
            return Ok(());
        }
        let i = key.as_int().ok_or(Error::TypeError)?;
        let i = if i < 0 { i + n as i64 } else { i };
        if i < 0 || i >= n as i64 {
            return Err(Error::IndexError);
        }
        self.heap.bytes_mut(target)[a + i as usize] = super::bytes::byte_value(v)?;
        Ok(())
    }

    /// The bytes a reader may fill (`readinto`, `struct.pack_into`): the
    /// bytearray, and the start and length of the part, for a bytearray or
    /// a memoryview on one.
    pub(super) fn writable(&self, v: Value<'a>) -> Option<(ObjRef, usize, usize)> {
        match v {
            Value::HBytes(r) if self.heap.kind(r) == Kind::ByteArray => {
                Some((r, 0, self.heap.bytes(r).len()))
            }
            Value::Obj(r) if self.heap.kind(r) == Kind::MemoryView => match self.view_parts(r) {
                (Value::HBytes(t), a, b) if self.heap.kind(t) == Kind::ByteArray => {
                    Some((t, a, b - a))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// `mv.nbytes`, `mv.readonly`, `mv.obj`; `itemsize` and `format` (a
    /// view's items are bytes: 1 and 'B').
    pub(super) fn view_attr(&self, r: ObjRef, name: &str) -> Option<Value<'a>> {
        let (base, a, b) = self.view_parts(r);
        Some(match name {
            "nbytes" => Value::Int((b - a) as i64),
            "readonly" => Value::Bool(self.writable(Value::Obj(r)).is_none()),
            "obj" => base,
            "itemsize" => Value::Int(1),
            "format" => Value::Str("B"),
            _ => return None,
        })
    }

    /// The methods of a memoryview: `tobytes()`, `hex()`, `tolist()`,
    /// `release()` (does nothing: views don't lock).
    pub(super) fn memoryview_method(
        &mut self,
        v: Value<'a>,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        match (name, args) {
            ("tobytes", []) => self.copy_bytes(Kind::Bytes, v),
            ("hex", []) => {
                let base = self.sp;
                let result = (|| {
                    let bytes = self.copy_bytes(Kind::Bytes, v)?;
                    self.push(bytes)?;
                    self.bytes_method(bytes, "hex", &[])
                })();
                self.sp = base;
                result
            }
            ("tolist", []) => {
                let n = self.bytes_of(v).map_or(0, <[u8]>::len);
                let list = self.new_container(Kind::List, n)?;
                for i in 0..n {
                    let b = self.bytes_of(v).map_or(0, |d| d[i]);
                    self.set_slot(list, i, Value::Int(b as i64));
                    self.set_count(list, i + 1);
                }
                Ok(Value::Obj(list))
            }
            ("release", []) => Ok(Value::None),
            _ => Err(Error::AttributeError),
        }
    }
}
