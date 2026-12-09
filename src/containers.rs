// ============================================================================
// CONTAINERS: list, tuple, dict, set and range objects on the heap
// ============================================================================
//
// A container is a heap object (`Value::Obj`): a 4-byte length followed by
// encoded values ("slots", 9 bytes each: a tag and 8 bytes of payload). A
// list grows by reallocating its object, which keeps its handle, so every
// variable referring to the list sees the change. A dict stores key/value
// slot pairs in insertion order and finds keys by linear search: dicts on a
// microcontroller are small. A set is its elements in insertion order, one
// slot each, found the same way as a dict's keys (and with the same hash
// index when it's big).
//
// Slots can't hold references into the script source, so a source string
// (`Value::Str`) is copied to the heap when it's stored in a container.
//
// The collector traces through containers: a reachable list keeps its
// elements alive (see `collect`).

use core::cmp::Ordering as CmpOrdering;

use super::{Interpreter, Value};
use crate::ast_parser::{BinOp, CmpOp};
use crate::heap::{HeapView, Kind, ObjRef, MARK_WORK};
use crate::{Error, HardwareBridge, Output};

/// Bytes before the first slot: the number of elements (or pairs).
const HEADER: usize = 4;
/// Bytes per stored value.
const SLOT: usize = 9;
/// Nesting depth up to which containers are printed (deeper: `[...]`).
const MAX_RENDER_DEPTH: usize = 8;

/// Dicts this big (entries) get a hash index; smaller ones are searched in
/// turn (faster for a few keys, and no memory for an index).
const INDEX_FROM: usize = 32;
/// Hash indexes kept at once (the most recently made ones).
pub(super) const DICT_INDEXES: usize = 4;

/// A dict's hash index (see "dicts" below).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DictIndex {
    dict: Option<ObjRef>,
    /// A `Bytes` object: a power of two of u32 entries
    table: ObjRef,
    /// Pairs `0..indexed` are in the table
    indexed: u32,
}

impl DictIndex {
    pub(super) const NONE: DictIndex = DictIndex {
        dict: None,
        table: ObjRef::from_index(0),
        indexed: 0,
    };

    pub(super) fn is_some(&self) -> bool {
        self.dict.is_some()
    }
}

/// FNV-1a: strings and bytes as dict keys.
fn fnv1a(data: &[u8]) -> u32 {
    data.iter().fold(0x811C_9DC5, |h: u32, &b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    })
}

/// A 64-bit value to 32 well-mixed bits (splitmix64's finalizer).
fn mix(x: u64) -> u32 {
    let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (x ^ (x >> 31)) as u32
}

const T_NONE: u8 = 0;
const T_FALSE: u8 = 1;
const T_TRUE: u8 = 2;
const T_INT: u8 = 3;
const T_HSTR: u8 = 4;
const T_HBYTES: u8 = 5;
const T_OBJ: u8 = 6;
const T_MODULE: u8 = 7;
const T_NATIVE: u8 = 8;
const T_EMPTY_STR: u8 = 9;
const T_EMPTY_BYTES: u8 = 10;
const T_EXC_CLASS: u8 = 11;
const T_FUNC: u8 = 12;
const T_BUILTIN: u8 = 13;
const T_GLOBALS: u8 = 14;
const T_FLOAT: u8 = 15;

/// Encodes a value for a slot. Source strings must be copied to the heap
/// first (`Interpreter::stored`); only empty ones are encoded directly.
fn encode(v: Value<'_>) -> [u8; SLOT] {
    let mut slot = [0u8; SLOT];
    let (tag, payload): (u8, u64) = match v {
        Value::None => (T_NONE, 0),
        Value::Bool(false) => (T_FALSE, 0),
        Value::Bool(true) => (T_TRUE, 0),
        Value::Int(n) => (T_INT, n as u64),
        Value::HStr(r) => (T_HSTR, r.index() as u64),
        Value::HBytes(r) => (T_HBYTES, r.index() as u64),
        Value::Obj(r) => (T_OBJ, r.index() as u64),
        Value::Module(m) => (T_MODULE, m as u64),
        Value::NativeFn { module, func } => (T_NATIVE, (module as u64) << 8 | func as u64),
        Value::ExcClass(c) => (T_EXC_CLASS, c as u64),
        Value::Func(f) => (T_FUNC, f as u64),
        Value::Builtin(b) => (T_BUILTIN, b as u64),
        Value::Globals => (T_GLOBALS, 0),
        Value::Float(f) => (T_FLOAT, crate::float_bits(f)),
        Value::Str(_) => (T_EMPTY_STR, 0),
        Value::Bytes(_) => (T_EMPTY_BYTES, 0),
    };
    slot[0] = tag;
    slot[1..].copy_from_slice(&payload.to_le_bytes());
    slot
}

fn decode<'a>(slot: &[u8]) -> Value<'a> {
    let mut payload = [0u8; 8];
    payload.copy_from_slice(&slot[1..SLOT]);
    let n = u64::from_le_bytes(payload);
    let r = || ObjRef::from_index(n as usize);
    match slot[0] {
        T_FALSE => Value::Bool(false),
        T_TRUE => Value::Bool(true),
        T_INT => Value::Int(n as i64),
        T_HSTR => Value::HStr(r()),
        T_HBYTES => Value::HBytes(r()),
        T_OBJ => Value::Obj(r()),
        T_MODULE => Value::Module(n as u8),
        T_NATIVE => Value::NativeFn {
            module: (n >> 8) as u8,
            func: n as u8,
        },
        T_EMPTY_STR => Value::Str(""),
        T_EMPTY_BYTES => Value::Bytes(b""),
        T_EXC_CLASS => Value::ExcClass(n as u8),
        T_FUNC => Value::Func(n as u8),
        T_BUILTIN => Value::Builtin(n as u8),
        T_GLOBALS => Value::Globals,
        T_FLOAT => Value::Float(crate::float_from_bits(n)),
        _ => Value::None,
    }
}

/// Number of elements (pairs for a dict) of a container.
pub(super) fn count(view: &HeapView<'_>, r: ObjRef) -> usize {
    let b = view.bytes(r);
    u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
}

/// Slot `i` of a container (for a dict, slot `2k` is a key, `2k + 1` its value).
pub(super) fn slot<'a>(view: &HeapView<'_>, r: ObjRef, i: usize) -> Value<'a> {
    let at = HEADER + i * SLOT;
    decode(&view.bytes(r)[at..at + SLOT])
}

fn range_parts(view: &HeapView<'_>, r: ObjRef) -> (i64, i64, i64) {
    let b = view.bytes(r);
    let part = |i: usize| {
        let mut x = [0u8; 8];
        x.copy_from_slice(&b[i * 8..i * 8 + 8]);
        i64::from_le_bytes(x)
    };
    (part(0), part(1), part(2))
}

fn range_len((start, stop, step): (i64, i64, i64)) -> usize {
    let (span, step) = if step > 0 {
        (stop as i128 - start as i128, step as i128)
    } else {
        (start as i128 - stop as i128, -(step as i128))
    };
    if span <= 0 {
        0
    } else {
        ((span + step - 1) / step) as usize
    }
}

/// Python index rules: negative counts from the end; `None` if out of range.
/// The indexes `a..b` that `[start:end]` covers in a sequence of `n`,
/// clamped like Python's (`b` is never below `a`).
pub(super) fn clamp_slice(start: Option<i64>, end: Option<i64>, n: usize) -> (usize, usize) {
    let n = n as i64;
    let clamp = |i: i64| (if i < 0 { i + n } else { i }).clamp(0, n) as usize;
    let a = start.map_or(0, clamp);
    (a, end.map_or(n as usize, clamp).max(a))
}

fn norm_index(i: i64, len: usize) -> Option<usize> {
    let i = if i < 0 { i + len as i64 } else { i };
    (0..len as i64).contains(&i).then_some(i as usize)
}

/// Writes `v` as Python's `str()` (`repr == false`) or `repr()` would.
pub(crate) fn render(
    view: &HeapView<'_>,
    modules: super::strings::ModuleLookup<'_>,
    v: Value<'_>,
    repr: bool,
    depth: usize,
    sink: &mut dyn FnMut(&str),
) {
    match v {
        Value::HStr(r) => {
            if repr {
                super::strings::write_str_repr(view.str(r), sink)
            } else {
                sink(view.str(r))
            }
        }
        Value::HBytes(r) if view.kind(r) == Kind::ByteArray => {
            sink("bytearray(");
            super::bytes::write_bytes_repr(view.bytes(r), sink);
            sink(")");
        }
        Value::HBytes(r) => super::bytes::write_bytes_repr(view.bytes(r), sink),
        Value::Obj(r) => {
            let kind = view.kind(r);
            if kind == Kind::MemoryView {
                return sink("<memory>");
            }
            if kind == Kind::Struct {
                return sink("<Struct>");
            }
            if kind == Kind::FrameBuffer {
                return sink("<FrameBuffer>");
            }
            if kind == Kind::Exception {
                // `ValueError('bad')` (repr) or `bad` (str)
                let (class, user) = match slot(view, r, 0) {
                    Value::Int(c) => (c as u8, None),
                    Value::Obj(c) => (1, Some(c)),
                    _ => (0, None),
                };
                let n = count(view, r) - 1;
                let key_error = super::exceptions::class_name(class) == "KeyError";
                if repr {
                    match user {
                        Some(c) => render(view, modules, slot(view, c, 0), false, depth + 1, sink),
                        None => sink(super::exceptions::class_name(class)),
                    }
                    sink("(");
                } else if n == 1 {
                    let arg = slot(view, r, 1);
                    return render(view, modules, arg, key_error, depth + 1, sink);
                } else if n == 0 {
                    return;
                } else if let (true, 2, Value::Int(errno)) =
                    (super::exceptions::is_os_error(class), n, slot(view, r, 1))
                {
                    // `OSError(2, 'no file')` prints as `[Errno 2] no file`
                    let mut buf = [0u8; 20];
                    sink("[Errno ");
                    sink(super::strings::format_i64(errno, &mut buf));
                    sink("] ");
                    return render(view, modules, slot(view, r, 2), false, depth + 1, sink);
                } else {
                    sink("("); // several arguments: str() is the tuple of them
                }
                for i in 0..n {
                    if i > 0 {
                        sink(", ");
                    }
                    render(view, modules, slot(view, r, i + 1), true, depth + 1, sink);
                }
                sink(")");
                return;
            }
            if kind == Kind::Class {
                sink("<class '");
                render(view, modules, slot(view, r, 0), false, depth + 1, sink);
                sink("'>");
                return;
            }
            if kind == Kind::Instance {
                // `<Point object>` (a custom `__str__` is used by print() and str())
                sink("<");
                if let Value::Obj(c) = slot(view, r, 0) {
                    render(view, modules, slot(view, c, 0), false, depth + 1, sink);
                }
                sink(" object>");
                return;
            }
            if matches!(
                kind,
                Kind::ClassMethod | Kind::StaticMethod | Kind::Property | Kind::Super
            ) {
                sink(match kind {
                    Kind::ClassMethod => "<classmethod object>",
                    Kind::StaticMethod => "<staticmethod object>",
                    Kind::Property => "<property object>",
                    _ => "<super object>",
                });
                return;
            }
            if kind == Kind::PyModule {
                sink("<module '");
                render(view, modules, slot(view, r, 0), false, depth + 1, sink);
                sink("'>");
                return;
            }
            if kind == Kind::BoundMethod {
                sink("<bound method ");
                render(view, modules, slot(view, r, 1), false, depth + 1, sink);
                sink(">");
                return;
            }
            if kind == Kind::File {
                sink("<file ");
                render(view, modules, slot(view, r, 0), true, depth + 1, sink);
                sink(">");
                return;
            }
            if kind == Kind::Range {
                let (start, stop, step) = range_parts(view, r);
                let mut buf = [0u8; 20];
                sink("range(");
                sink(super::strings::format_i64(start, &mut buf));
                sink(", ");
                sink(super::strings::format_i64(stop, &mut buf));
                if step != 1 {
                    sink(", ");
                    sink(super::strings::format_i64(step, &mut buf));
                }
                sink(")");
                return;
            }
            if kind == Kind::Set && count(view, r) == 0 {
                sink("set()");
                return;
            }
            if kind == Kind::FrozenSet && count(view, r) == 0 {
                sink("frozenset()");
                return;
            }
            let (open, close) = match kind {
                Kind::List => ("[", "]"),
                Kind::Tuple => ("(", ")"),
                Kind::FrozenSet => ("frozenset({", "})"),
                _ => ("{", "}"),
            };
            sink(open);
            if depth >= MAX_RENDER_DEPTH {
                sink("...");
                sink(close);
                return;
            }
            let n = count(view, r);
            for i in 0..n {
                if i > 0 {
                    sink(", ");
                }
                if kind == Kind::Dict {
                    render(view, modules, slot(view, r, 2 * i), true, depth + 1, sink);
                    sink(": ");
                    render(
                        view,
                        modules,
                        slot(view, r, 2 * i + 1),
                        true,
                        depth + 1,
                        sink,
                    );
                } else {
                    render(view, modules, slot(view, r, i), true, depth + 1, sink);
                }
            }
            if kind == Kind::Tuple && n == 1 {
                sink(",");
            }
            sink(close);
        }
        other => super::strings::write_plain(other, modules, repr, sink),
    }
}

/// A set or a frozenset: the same layout, the same lookups.
fn is_set_kind(kind: Kind) -> bool {
    matches!(kind, Kind::Set | Kind::FrozenSet)
}

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    pub(super) fn obj_kind(&self, v: Value<'a>) -> Option<Kind> {
        match v {
            Value::Obj(r) => Some(self.heap.kind(r)),
            _ => None,
        }
    }

    /// `v` as a list/tuple handle, if it is one.
    fn seq(&self, v: Value<'a>) -> Option<ObjRef> {
        match v {
            Value::Obj(r) if matches!(self.heap.kind(r), Kind::List | Kind::Tuple) => Some(r),
            _ => None,
        }
    }

    fn dict(&self, v: Value<'a>) -> Option<ObjRef> {
        match v {
            Value::Obj(r) if self.heap.kind(r) == Kind::Dict => Some(r),
            _ => None,
        }
    }

    /// `v` as a set or frozenset handle, if it is one.
    fn set_ref(&self, v: Value<'a>) -> Option<ObjRef> {
        match v {
            Value::Obj(r) if is_set_kind(self.heap.kind(r)) => Some(r),
            _ => None,
        }
    }

    /// Slots per entry where keys are looked up: a dict's pairs, a set's
    /// elements.
    fn stride(&self, r: ObjRef) -> usize {
        if is_set_kind(self.heap.kind(r)) {
            1
        } else {
            2
        }
    }

    pub(super) fn count(&self, r: ObjRef) -> usize {
        count(&self.heap.view(), r)
    }

    pub(super) fn slot(&self, r: ObjRef, i: usize) -> Value<'a> {
        slot(&self.heap.view(), r, i)
    }

    pub(super) fn set_count(&mut self, r: ObjRef, n: usize) {
        self.heap.bytes_mut(r)[..HEADER].copy_from_slice(&(n as u32).to_le_bytes());
    }

    /// Writes a value that is already in stored form (see `stored`).
    pub(super) fn set_slot(&mut self, r: ObjRef, i: usize, v: Value<'a>) {
        let at = HEADER + i * SLOT;
        self.heap.bytes_mut(r)[at..at + SLOT].copy_from_slice(&encode(v));
    }

    fn slot_size(kind: Kind) -> usize {
        if kind == Kind::Dict {
            2 * SLOT
        } else {
            SLOT
        }
    }

    fn capacity(&self, r: ObjRef) -> usize {
        (self.heap.bytes(r).len() - HEADER) / Self::slot_size(self.heap.kind(r))
    }

    /// A value as it can be stored in a slot: non-empty source strings and
    /// bytes are copied to the heap (so the result must be rooted before the
    /// next allocation).
    pub(super) fn stored(&mut self, v: Value<'a>) -> Result<Value<'a>, Error> {
        match v {
            Value::Str(s) if !s.is_empty() => {
                let r = self.alloc_obj(Kind::Str, s.len())?;
                self.heap.bytes_mut(r).copy_from_slice(s.as_bytes());
                Ok(Value::HStr(r))
            }
            Value::Bytes(b) if !b.is_empty() => {
                let r = self.alloc_obj(Kind::Bytes, b.len())?;
                self.heap.bytes_mut(r).copy_from_slice(b);
                Ok(Value::HBytes(r))
            }
            other => Ok(other),
        }
    }

    /// A new empty list, tuple or dict with room for `cap` elements (pairs).
    pub(super) fn new_container(&mut self, kind: Kind, cap: usize) -> Result<ObjRef, Error> {
        let size = cap
            .checked_mul(Self::slot_size(kind))
            .and_then(|n| n.checked_add(HEADER))
            .filter(|&n| n <= self.heap.capacity())
            .ok_or(Error::OutOfMemory)?;
        self.alloc_obj(kind, size)
    }

    /// Makes room for `need` elements (`r` must be rooted).
    fn reserve(&mut self, r: ObjRef, need: usize) -> Result<(), Error> {
        let cap = self.capacity(r);
        if need <= cap {
            return Ok(());
        }
        let new_cap = need.max(cap * 2).max(4);
        let size = HEADER + new_cap * Self::slot_size(self.heap.kind(r));
        if self.heap.realloc(r, size) {
            return Ok(());
        }
        self.collect();
        if self.heap.realloc(r, size) {
            return Ok(());
        }
        // Not room to double: three quarters of the room there is (the rest
        // for other objects), at least what's needed. Growing by exactly one
        // element ran a collection for every `append` near a full heap.
        let slot = Self::slot_size(self.heap.kind(r));
        let needed = HEADER + need * slot;
        // The dicts' hash indexes are only shortcuts: their memory goes first
        if self.heap.realloc_room(r) < needed && self.drop_dict_indexes() {
            self.collect();
        }
        let room = self.heap.realloc_room(r);
        if room < needed {
            return Err(Error::OutOfMemory);
        }
        // (`realloc` gives anything up to `realloc_room`)
        let size = needed + (room - needed) / 4 * 3 / slot * slot;
        if self.heap.realloc(r, size) {
            Ok(())
        } else {
            Err(Error::OutOfMemory)
        }
    }

    /// `list.append(v)`; `r` and `v` must be rooted.
    pub(super) fn list_append(&mut self, r: ObjRef, v: Value<'a>) -> Result<(), Error> {
        let v = self.stored(v)?;
        let base = self.sp;
        self.push(v)?;
        let n = self.count(r);
        let result = self.reserve(r, n + 1);
        if result.is_ok() {
            self.set_slot(r, n, v);
            self.set_count(r, n + 1);
        }
        self.sp = base;
        result
    }

    /// A new list or tuple of the values `self.stack[from..from + n]`.
    fn build_seq(&mut self, kind: Kind, from: usize, n: usize) -> Result<Value<'a>, Error> {
        let r = self.new_container(kind, n)?;
        self.push(Value::Obj(r))?;
        for k in 0..n {
            let v = self.stored(self.stack[from + k])?;
            self.set_slot(r, k, v);
            self.set_count(r, k + 1);
        }
        self.sp -= 1;
        Ok(Value::Obj(r))
    }

    /// `BuildList` / `BuildTuple` / `BuildDict` / `BuildSet`: replaces the
    /// top `n` values (`2n` for a dict) with the new container.
    #[inline(never)]
    /// A new tuple of `items` (e.g. a `divmod()` result).
    #[cfg_attr(not(feature = "float"), allow(dead_code))]
    pub(super) fn new_tuple(&mut self, items: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let base = self.sp;
        let result = (|| {
            for &v in items {
                self.push(v)?;
            }
            self.build(Kind::Tuple, items.len())?;
            Ok(self.stack[self.sp - 1])
        })();
        self.sp = base;
        result
    }

    pub(super) fn build(&mut self, kind: Kind, n: usize) -> Result<(), Error> {
        let values = if kind == Kind::Dict { 2 * n } else { n };
        let from = self.sp - values;
        let val = if kind == Kind::Set {
            let r = self.new_container(Kind::Set, n)?;
            self.push(Value::Obj(r))?;
            for k in 0..n {
                self.set_add(r, self.stack[from + k])?;
            }
            self.sp -= 1;
            Value::Obj(r)
        } else if kind == Kind::Dict {
            let r = self.new_container(Kind::Dict, n)?;
            self.push(Value::Obj(r))?;
            for k in 0..n {
                let (key, v) = (self.stack[from + 2 * k], self.stack[from + 2 * k + 1]);
                self.dict_set(r, key, v)?;
            }
            self.sp -= 1;
            Value::Obj(r)
        } else {
            self.build_seq(kind, from, n)?
        };
        self.sp = from;
        self.push(val)
    }

    /// `Spread` (`grow` `None`): the iterable on top goes into the list,
    /// set or dict below it (a dict's `**`: the mapping's pairs). `Grow(n)`:
    /// the top `n` values (`n / 2` key/value pairs for a dict) do. The
    /// collection stays.
    pub(super) fn spread(&mut self, grow: Option<usize>) -> Result<(), Error> {
        let from = self.sp - grow.unwrap_or(1);
        let Value::Obj(r) = self.stack[from - 1] else {
            return Err(Error::TypeError);
        };
        let kind = self.heap.kind(r);
        match grow {
            None => {
                let it = self.stack[from];
                match kind {
                    Kind::Dict => {
                        // (`**x` takes a dict only)
                        if self.dict(it).is_none() {
                            return Err(Error::TypeError);
                        }
                        self.dict_method(r, "update", &[it])?;
                    }
                    Kind::Set => self.set_extend(r, it)?,
                    _ => {
                        let it = self.iterable(it)?;
                        self.push(it)?;
                        self.extend_list(r, it)?;
                    }
                }
            }
            Some(n) => {
                let n = if kind == Kind::Dict { n / 2 } else { n };
                for k in 0..n {
                    match kind {
                        Kind::Dict => {
                            let (key, v) = (self.stack[from + 2 * k], self.stack[from + 2 * k + 1]);
                            self.dict_set(r, key, v)?;
                        }
                        Kind::Set => self.set_add(r, self.stack[from + k])?,
                        _ => self.list_append(r, self.stack[from + k])?,
                    }
                }
            }
        }
        self.sp = from;
        Ok(())
    }

    // ---- dicts -------------------------------------------------------
    //
    // A dict is its pairs in insertion order. A dict of `INDEX_FROM` entries
    // or more gets a hash index when a key is set: an open-addressing table
    // (a `Bytes` object of u32s, pair number + 1, 0 for empty) that the
    // interpreter keeps for up to `DICT_INDEXES` dicts. It's a shortcut
    // only: a match is checked with `==`, and without an index (none built,
    // no room for one) keys are searched in turn. Keys are only appended, so
    // an index covers the first `indexed` pairs and catches up later;
    // `dict_remove` (which moves pairs) and `clear` drop it. A collection
    // keeps the index of a dict it keeps (and drops one of a dict it frees,
    // whose handle may be reused); an allocation that fails even after a
    // collection drops them all and collects again, so an index never
    // causes a `MemoryError`. Making one never collects.

    fn check_hashable(&self, key: Value<'a>) -> Result<(), Error> {
        if self.is_bytearray(key) {
            return Err(Error::TypeError);
        }
        match self.obj_kind(key) {
            Some(Kind::List | Kind::Dict | Kind::Set | Kind::Slice | Kind::MemoryView) => {
                Err(Error::TypeError)
            }
            Some(Kind::Tuple) => {
                let r = self.seq(key).ok_or(Error::TypeError)?;
                (0..self.count(r)).try_for_each(|i| self.check_hashable(self.slot(r, i)))
            }
            // (a frozenset: its elements are hashable already)
            _ => Ok(()),
        }
    }

    /// Index of the pair with `key` (of a set: of the element).
    pub(super) fn dict_find(&self, r: ObjRef, key: Value<'a>) -> Result<Option<usize>, Error> {
        self.check_hashable(key)?;
        let n = self.count(r);
        let st = self.stride(r);
        let Some(index) = self.dict_index_of(r) else {
            return Ok((0..n).find(|&i| self.equal(self.slot(r, st * i), key)));
        };
        let hash = self.key_hash(key, 0);
        let found = self.probe(index, hash, |i| self.equal(self.slot(r, st * i), key));
        // Pairs added since the index was brought up to date
        Ok(found.or_else(|| {
            (index.indexed as usize..n).find(|&i| self.equal(self.slot(r, st * i), key))
        }))
    }

    /// The index of dict `r`, if it has one that's still right.
    fn dict_index_of(&self, r: ObjRef) -> Option<DictIndex> {
        self.dict_index
            .iter()
            .find(|e| e.dict == Some(r))
            .filter(|e| e.indexed as usize <= self.count(r))
            .copied()
    }

    /// Looks `hash` up in `index`: the first pair `matches` accepts.
    fn probe(&self, index: DictIndex, hash: u32, matches: impl Fn(usize) -> bool) -> Option<usize> {
        let table = self.heap.bytes(index.table);
        let mask = table.len() / 4 - 1;
        let mut at = hash as usize & mask;
        loop {
            let e = &table[at * 4..at * 4 + 4];
            let entry = u32::from_le_bytes([e[0], e[1], e[2], e[3]]) as usize;
            if entry == 0 {
                return None;
            }
            if matches(entry - 1) {
                return Some(entry - 1);
            }
            at = (at + 1) & mask;
        }
    }

    /// A hash of a dict key that agrees with `==`: strings and bytes by
    /// their content, numbers by their value (`1`, `1.0` and `True` alike),
    /// tuples by their items; other objects by their kind (`==` checks them).
    fn key_hash(&self, key: Value<'a>, depth: usize) -> u32 {
        if let Some(s) = self.str_of(key) {
            return fnv1a(s.as_bytes());
        }
        if let Some(b) = self.bytes_of(key) {
            return fnv1a(b);
        }
        let number = match key {
            Value::Float(f) => Some(f),
            _ => key.as_int().map(|n| n as crate::Float),
        };
        if let Some(x) = number {
            // Through the float type, as `==` compares an int with a float
            // (a whole number hashes as that integer; `as` saturates)
            let whole = x as i64;
            // (a u32 with `float32`: the cast does something there)
            #[allow(clippy::unnecessary_cast)]
            let float_bits = x.to_bits() as u64;
            let bits = if whole as crate::Float == x {
                whole as u64
            } else {
                float_bits ^ 0x9E37_79B9_7F4A_7C15
            };
            return mix(bits);
        }
        match key {
            Value::None => 0x6E6F_6E65,
            Value::Obj(r) if self.heap.kind(r) == Kind::Tuple && depth < MAX_RENDER_DEPTH => {
                (0..self.count(r)).fold(0x7475_706C, |h, i| {
                    mix((h as u64) << 32 | self.key_hash(self.slot(r, i), depth + 1) as u64)
                })
            }
            // A frozenset: its elements' hashes, whatever their order
            Value::Obj(r) if self.heap.kind(r) == Kind::FrozenSet && depth < MAX_RENDER_DEPTH => {
                (0..self.count(r)).fold(0x6672_6F7A, |h: u32, i| {
                    h.wrapping_add(mix(self.key_hash(self.slot(r, i), depth + 1) as u64))
                })
            }
            Value::Obj(r) => self.heap.kind(r) as u32,
            _ => 1,
        }
    }

    /// Brings dict `r`'s index up to date, or makes one (when there's room:
    /// never by collecting).
    fn dict_index_update(&mut self, r: ObjRef) {
        let n = self.count(r);
        if n < INDEX_FROM {
            return;
        }
        if let Some(k) = self.dict_index.iter().position(|e| e.dict == Some(r)) {
            let index = self.dict_index[k];
            let slots = self.heap.bytes(index.table).len() / 4;
            if index.indexed as usize <= n && 2 * n <= slots {
                for i in index.indexed as usize..n {
                    self.index_insert(index, i);
                }
                self.dict_index[k].indexed = n as u32;
                return;
            }
            // Too full (or out of date): a bigger one
            self.dict_index[k] = DictIndex::NONE;
        }
        // At most half full (8-16 bytes an entry); twice as big when it is
        let slots = (2 * n).next_power_of_two();
        let Some(table) = self.heap.alloc(Kind::Bytes, 4 * slots) else {
            return; // no room: keys are searched in turn
        };
        let index = DictIndex {
            dict: Some(r),
            table,
            indexed: n as u32,
        };
        for i in 0..n {
            self.index_insert(index, i);
        }
        // A free place, or the oldest index's (they're made in list order)
        let k = match self.dict_index.iter().position(|e| e.dict.is_none()) {
            Some(k) => k,
            None => {
                self.dict_index.copy_within(1.., 0);
                DICT_INDEXES - 1
            }
        };
        self.dict_index[k] = index;
    }

    /// Adds pair `i` of the index's dict to the index.
    fn index_insert(&mut self, index: DictIndex, i: usize) {
        let Some(r) = index.dict else { return };
        let hash = self.key_hash(self.slot(r, self.stride(r) * i), 0);
        let table = self.heap.bytes_mut(index.table);
        let mask = table.len() / 4 - 1;
        let mut at = hash as usize & mask;
        while table[at * 4..at * 4 + 4] != [0; 4] {
            at = (at + 1) & mask;
        }
        table[at * 4..at * 4 + 4].copy_from_slice(&(i as u32 + 1).to_le_bytes());
    }

    /// During a collection, after marking: marks the indexes of the dicts
    /// that stay, forgets the others.
    pub(super) fn keep_dict_indexes(&mut self) {
        for k in 0..DICT_INDEXES {
            match self.dict_index[k].dict {
                Some(d) if self.heap.is_marked(d) => {
                    self.heap.mark(self.dict_index[k].table);
                }
                _ => self.dict_index[k] = DictIndex::NONE,
            }
        }
    }

    /// Forgets dict `r`'s index (its pairs moved).
    fn dict_index_drop(&mut self, r: ObjRef) {
        for e in self.dict_index.iter_mut().filter(|e| e.dict == Some(r)) {
            *e = DictIndex::NONE;
        }
    }

    /// `d[key] = v`; `r`, `key` and `v` must be rooted.
    pub(super) fn dict_set(
        &mut self,
        r: ObjRef,
        key: Value<'a>,
        v: Value<'a>,
    ) -> Result<(), Error> {
        self.dict_index_update(r);
        let found = self.dict_find(r, key)?;
        let base = self.sp;
        let result = (|| {
            let v = self.stored(v)?;
            self.push(v)?;
            match found {
                Some(i) => self.set_slot(r, 2 * i + 1, v),
                None => {
                    let k = self.stored(key)?;
                    self.push(k)?;
                    let n = self.count(r);
                    self.reserve(r, n + 1)?;
                    self.set_slot(r, 2 * n, k);
                    self.set_slot(r, 2 * n + 1, v);
                    self.set_count(r, n + 1);
                }
            }
            Ok(())
        })();
        self.sp = base;
        result
    }

    /// The value for a string key of a dict (namespaces: modules, classes,
    /// closures), or `None`.
    pub(super) fn dict_get_str(&self, dict: ObjRef, name: &str) -> Option<Value<'a>> {
        let is_name = |i: usize| self.str_of(self.slot(dict, 2 * i)) == Some(name);
        let n = self.count(dict);
        let found = match self.dict_index_of(dict) {
            Some(index) => self
                .probe(index, fnv1a(name.as_bytes()), is_name)
                .or_else(|| (index.indexed as usize..n).find(|&i| is_name(i))),
            None => (0..n).find(|&i| is_name(i)),
        };
        found.map(|i| self.slot(dict, 2 * i + 1))
    }

    /// Removes pair `i` of a dict (element `i` of a set).
    pub(super) fn dict_remove(&mut self, r: ObjRef, i: usize) {
        self.dict_index_drop(r);
        let n = self.count(r);
        let entry = self.stride(r) * SLOT;
        let from = HEADER + (i + 1) * entry;
        let to = HEADER + n * entry;
        self.heap.bytes_mut(r).copy_within(from..to, from - entry);
        self.set_count(r, n - 1);
    }

    // ---- sets --------------------------------------------------------

    /// `s.add(key)`; `r` and `key` must be rooted.
    pub(super) fn set_add(&mut self, r: ObjRef, key: Value<'a>) -> Result<(), Error> {
        self.dict_index_update(r);
        if self.dict_find(r, key)?.is_some() {
            return Ok(());
        }
        let base = self.sp;
        let result = (|| {
            let k = self.stored(key)?;
            self.push(k)?;
            let n = self.count(r);
            self.reserve(r, n + 1)?;
            self.set_slot(r, n, k);
            self.set_count(r, n + 1);
            Ok(())
        })();
        self.sp = base;
        result
    }

    /// Adds the elements of the iterable `it` (rooted) to set `r` (rooted).
    fn set_extend(&mut self, r: ObjRef, it: Value<'a>) -> Result<(), Error> {
        let it = self.iterable(it)?;
        let base = self.sp;
        self.push(it)?;
        let mut state = 0;
        let result = (|| {
            while let Some(v) = self.iter_next(it, &mut state)? {
                self.push(v)?;
                self.set_add(r, v)?;
                self.sp -= 1;
            }
            Ok(())
        })();
        self.sp = base;
        result
    }

    /// `v` as a set: itself, or a new one of its elements. Pushed (rooted):
    /// the caller resets the stack.
    fn set_of(&mut self, v: Value<'a>) -> Result<ObjRef, Error> {
        if let Some(r) = self.set_ref(v) {
            self.push(v)?;
            return Ok(r);
        }
        let r = self.new_container(Kind::Set, 0)?;
        self.push(Value::Obj(r))?;
        self.set_extend(r, v)?;
        Ok(r)
    }

    /// Whether set `y` has element `x`.
    fn set_has(&self, y: ObjRef, x: Value<'a>) -> bool {
        matches!(self.dict_find(y, x), Ok(Some(_)))
    }

    /// Every element of set `x` is in set `y`.
    fn set_subset(&self, x: ObjRef, y: ObjRef) -> bool {
        self.count(x) <= self.count(y)
            && (0..self.count(x)).all(|i| self.set_has(y, self.slot(x, i)))
    }

    /// A new set: `x | y`, `x & y`, `x - y` or `x ^ y` (both rooted); a
    /// frozenset when `x` is one (as in Python, the left operand's type).
    fn set_combine(&mut self, op: BinOp, x: ObjRef, y: ObjRef) -> Result<Value<'a>, Error> {
        let dst = self.new_container(self.heap.kind(x), 0)?;
        let base = self.sp;
        self.push(Value::Obj(dst))?;
        let result = (|| {
            let both = |me: &Self, keep: bool, from: ObjRef, other: ObjRef, i: usize| {
                me.set_has(other, me.slot(from, i)) == keep
            };
            match op {
                BinOp::BitOr => {
                    for (src, _) in [(x, ()), (y, ())] {
                        for i in 0..self.count(src) {
                            self.set_add(dst, self.slot(src, i))?;
                        }
                    }
                }
                BinOp::BitAnd | BinOp::Sub => {
                    let keep = op == BinOp::BitAnd;
                    for i in 0..self.count(x) {
                        if both(self, keep, x, y, i) {
                            self.set_add(dst, self.slot(x, i))?;
                        }
                    }
                }
                BinOp::BitXor => {
                    for (a, b) in [(x, y), (y, x)] {
                        for i in 0..self.count(a) {
                            if both(self, false, a, b, i) {
                                self.set_add(dst, self.slot(a, i))?;
                            }
                        }
                    }
                }
                _ => return Err(Error::TypeError),
            }
            Ok(Value::Obj(dst))
        })();
        self.sp = base;
        result
    }

    /// `<`, `<=`, `>`, `>=` of two sets (subsets), or `None` if `a` and `b`
    /// aren't both sets.
    pub(super) fn set_order(&self, op: CmpOp, a: Value<'a>, b: Value<'a>) -> Option<bool> {
        let (x, y) = (self.set_ref(a)?, self.set_ref(b)?);
        let (n, m) = (self.count(x), self.count(y));
        Some(match op {
            CmpOp::Lt => n < m && self.set_subset(x, y),
            CmpOp::Le => self.set_subset(x, y),
            CmpOp::Gt => m < n && self.set_subset(y, x),
            _ => self.set_subset(y, x),
        })
    }

    // ---- equality, ordering, membership --------------------------------

    /// `a == b` with Python semantics (containers compare element-wise).
    pub(super) fn equal(&self, a: Value<'a>, b: Value<'a>) -> bool {
        self.equal_at(a, b, 0)
    }

    fn equal_at(&self, a: Value<'a>, b: Value<'a>, depth: usize) -> bool {
        if let (Some(x), Some(y)) = (self.str_of(a), self.str_of(b)) {
            return x == y;
        }
        if let (Some(x), Some(y)) = (self.bytes_of(a), self.bytes_of(b)) {
            return x == y;
        }
        if let (Some(x), Some(y)) = (a.as_int(), b.as_int()) {
            return x == y;
        }
        // 1 == 1.0 (and a dict key 1 finds 1.0); NaN equals nothing
        if let Some(order) = super::floats::float_order(a, b) {
            return order == Some(core::cmp::Ordering::Equal);
        }
        match (a, b) {
            (Value::Obj(x), Value::Obj(y)) => {
                if x == y {
                    return true;
                }
                let (kx, ky) = (self.heap.kind(x), self.heap.kind(y));
                // (`{1} == frozenset({1})`)
                let sets = is_set_kind(kx) && is_set_kind(ky);
                if kx != ky && !sets || depth >= MAX_RENDER_DEPTH {
                    return false;
                }
                let view = self.heap.view();
                match kx {
                    Kind::Range => range_parts(&view, x) == range_parts(&view, y),
                    _ if sets => self.count(x) == self.count(y) && self.set_subset(x, y),
                    Kind::Dict => {
                        let n = self.count(x);
                        n == self.count(y)
                            && (0..n).all(|i| {
                                let key = self.slot(x, 2 * i);
                                (0..n).any(|j| {
                                    self.equal_at(key, self.slot(y, 2 * j), depth + 1)
                                        && self.equal_at(
                                            self.slot(x, 2 * i + 1),
                                            self.slot(y, 2 * j + 1),
                                            depth + 1,
                                        )
                                })
                            })
                    }
                    _ => {
                        let n = self.count(x);
                        n == self.count(y)
                            && (0..n)
                                .all(|i| self.equal_at(self.slot(x, i), self.slot(y, i), depth + 1))
                    }
                }
            }
            (Value::None, Value::None) => true,
            (
                Value::Module(_)
                | Value::NativeFn { .. }
                | Value::ExcClass(_)
                | Value::Func(_)
                | Value::Builtin(_)
                | Value::Globals,
                _,
            ) => a == b,
            _ => false,
        }
    }

    /// `a is b`: the same object (equal values for numbers, `None` and bools).
    pub(super) fn identical(&self, a: Value<'a>, b: Value<'a>) -> bool {
        match (a, b) {
            (Value::Str(x), Value::Str(y)) => x.as_ptr() == y.as_ptr() && x.len() == y.len(),
            (Value::Bytes(x), Value::Bytes(y)) => x.as_ptr() == y.as_ptr() && x.len() == y.len(),
            // The same float object (`nan is nan` when it's one value)
            (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
            _ => a == b,
        }
    }

    /// Ordering of two lists or two tuples (element by element).
    pub(super) fn seq_order(&self, a: Value<'a>, b: Value<'a>) -> Result<CmpOrdering, Error> {
        let (Some(x), Some(y)) = (self.seq(a), self.seq(b)) else {
            return Err(Error::TypeError);
        };
        if self.heap.kind(x) != self.heap.kind(y) {
            return Err(Error::TypeError);
        }
        let (n, m) = (self.count(x), self.count(y));
        for i in 0..n.min(m) {
            let (p, q) = (self.slot(x, i), self.slot(y, i));
            if !self.equal(p, q) {
                return Ok(if self.compare(CmpOp::Lt, p, q)? {
                    CmpOrdering::Less
                } else {
                    CmpOrdering::Greater
                });
            }
        }
        Ok(n.cmp(&m))
    }

    /// `x in container`, or `None` if `container` isn't a container.
    pub(super) fn contains(
        &self,
        container: Value<'a>,
        x: Value<'a>,
    ) -> Option<Result<bool, Error>> {
        let r = match container {
            Value::Obj(r) => r,
            Value::Globals => return Some(Ok(self.globals_contains(x))),
            _ => return None,
        };
        Some(match self.heap.kind(r) {
            Kind::List | Kind::Tuple => {
                Ok((0..self.count(r)).any(|i| self.equal(self.slot(r, i), x)))
            }
            Kind::Dict | Kind::Set | Kind::FrozenSet => self.dict_find(r, x).map(|i| i.is_some()),
            // (its items are ints: `b'ab' in mv` is False, as in CPython)
            Kind::MemoryView => Ok(x
                .as_int()
                .and_then(|n| u8::try_from(n).ok())
                .is_some_and(|b| self.bytes_of(container).is_some_and(|d| d.contains(&b)))),
            Kind::Range => {
                let (start, _, step) = range_parts(&self.heap.view(), r);
                let len = range_len(range_parts(&self.heap.view(), r));
                Ok(x.as_int().is_some_and(|n| {
                    let off = n as i128 - start as i128;
                    off % step as i128 == 0 && (0..len as i128).contains(&(off / step as i128))
                }))
            }
            _ => Err(Error::TypeError),
        })
    }

    // ---- len, indexing, slicing, assignment ----------------------------

    /// `len(v)` of a container.
    pub(super) fn container_len(&self, v: Value<'a>) -> Option<usize> {
        if v == Value::Globals {
            let n = if self.call_depth == 0 {
                self.nvars
            } else {
                self.globals_len
            };
            let funcs = self
                .funcs
                .slots()
                .iter()
                .flatten()
                .filter(|f| f.named())
                .count();
            return Some(n + funcs);
        }
        let Value::Obj(r) = v else {
            return None;
        };
        Some(match self.heap.kind(r) {
            Kind::Range => range_len(range_parts(&self.heap.view(), r)),
            Kind::MemoryView => self.bytes_of(v).map_or(0, <[u8]>::len),
            // An instance has no length of its own (its class's __len__, if any)
            Kind::Instance => return None,
            _ => self.count(r),
        })
    }

    /// `container[index]`.
    pub(super) fn container_index(
        &mut self,
        r: ObjRef,
        index: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        match self.heap.kind(r) {
            Kind::MemoryView => self.memoryview_index(r, index),
            Kind::Dict => {
                let i = self.dict_find(r, index)?.ok_or(Error::KeyError)?;
                Ok(self.slot(r, 2 * i + 1))
            }
            // 'set' object is not subscriptable
            Kind::Set | Kind::FrozenSet => Err(Error::TypeError),
            Kind::Range => {
                let parts = range_parts(&self.heap.view(), r);
                let i = index.as_int().ok_or(Error::TypeError)?;
                let i = norm_index(i, range_len(parts)).ok_or(Error::IndexError)?;
                Ok(Value::Int(parts.0 + i as i64 * parts.2))
            }
            _ => {
                let i = index.as_int().ok_or(Error::TypeError)?;
                let i = norm_index(i, self.count(r)).ok_or(Error::IndexError)?;
                Ok(self.slot(r, i))
            }
        }
    }

    /// `seq[a:b]` of a list or tuple: a new list / tuple.
    pub(super) fn container_slice(
        &mut self,
        r: ObjRef,
        start: Option<i64>,
        end: Option<i64>,
    ) -> Result<Value<'a>, Error> {
        let kind = self.heap.kind(r);
        if kind == Kind::MemoryView {
            return self.memoryview_slice(r, start, end);
        }
        if !matches!(kind, Kind::List | Kind::Tuple) {
            return Err(Error::TypeError);
        }
        let n = self.count(r) as i64;
        let clamp = |i: i64| (if i < 0 { i + n } else { i }).clamp(0, n);
        let (a, b) = (
            start.map_or(0, clamp) as usize,
            end.map_or(n, clamp) as usize,
        );
        let len = b.saturating_sub(a);
        let dst = self.new_container(kind, len)?;
        for k in 0..len {
            let v = self.slot(r, a + k);
            self.set_slot(dst, k, v);
        }
        self.set_count(dst, len);
        Ok(Value::Obj(dst))
    }

    /// `container[key] = v` (all three rooted).
    pub(super) fn set_item(
        &mut self,
        container: Value<'a>,
        key: Value<'a>,
        v: Value<'a>,
    ) -> Result<(), Error> {
        if container == Value::Globals {
            return self.globals_set(key, v);
        }
        if let Value::HBytes(r) = container {
            return self.bytearray_set(r, key, Some(v));
        }
        let Value::Obj(r) = container else {
            return Err(Error::TypeError);
        };
        match self.heap.kind(r) {
            Kind::List if self.obj_kind(key) == Some(Kind::Slice) => {
                let (a, b) = self.slice_range(key, self.count(r));
                self.list_splice(r, a, b, v)
            }
            Kind::MemoryView => self.memoryview_set(r, key, v),
            Kind::List => {
                let i = key.as_int().ok_or(Error::TypeError)?;
                let i = norm_index(i, self.count(r)).ok_or(Error::IndexError)?;
                let v = self.stored(v)?;
                self.set_slot(r, i, v);
                Ok(())
            }
            Kind::Dict => self.dict_set(r, key, v),
            // An instance: its class's __setitem__
            _ => match self.call_dunder(container, "__setitem__", &[key, v]) {
                Some(result) => result.map(|_| ()),
                None => Err(Error::TypeError),
            },
        }
    }

    /// `del container[key]`.
    pub(super) fn del_item(&mut self, container: Value<'a>, key: Value<'a>) -> Result<(), Error> {
        if container == Value::Globals {
            return self.globals_del(key);
        }
        if let Value::HBytes(r) = container {
            return self.bytearray_set(r, key, None);
        }
        let Value::Obj(r) = container else {
            return Err(Error::TypeError);
        };
        match self.heap.kind(r) {
            Kind::List if self.obj_kind(key) == Some(Kind::Slice) => {
                let (a, b) = self.slice_range(key, self.count(r));
                let empty = self.new_container(Kind::Tuple, 0)?;
                self.list_splice(r, a, b, Value::Obj(empty))
            }
            Kind::List => {
                let i = key.as_int().ok_or(Error::TypeError)?;
                let i = norm_index(i, self.count(r)).ok_or(Error::IndexError)?;
                self.list_remove_at(r, i);
                Ok(())
            }
            Kind::Dict => {
                let i = self.dict_find(r, key)?.ok_or(Error::KeyError)?;
                self.dict_remove(r, i);
                Ok(())
            }
            _ => match self.call_dunder(container, "__delitem__", &[key]) {
                Some(done) => done.map(|_| ()),
                None => Err(Error::TypeError),
            },
        }
    }

    /// `list[a:b] = items`: the elements `a..b` become those of `items`
    /// (any iterable; rooted).
    fn list_splice(
        &mut self,
        r: ObjRef,
        a: usize,
        b: usize,
        items: Value<'a>,
    ) -> Result<(), Error> {
        let base = self.sp;
        let result = (|| {
            self.push(items)?;
            // A list or tuple as it is; anything else (and the list itself)
            // as a new list first
            let src = match self.seq(items) {
                Some(src) if src != r => src,
                _ => {
                    let copy = self.collect_list(items, Kind::List)?;
                    self.push(copy)?;
                    self.seq(copy).ok_or(Error::TypeError)?
                }
            };
            let (n, m) = (self.count(r), self.count(src));
            let len = n - (b - a) + m;
            self.reserve(r, len)?;
            self.heap.bytes_mut(r).copy_within(
                HEADER + b * SLOT..HEADER + n * SLOT,
                HEADER + (a + m) * SLOT,
            );
            for k in 0..m {
                let v = self.slot(src, k);
                self.set_slot(r, a + k, v);
            }
            self.set_count(r, len);
            Ok(())
        })();
        self.sp = base;
        result
    }

    /// A slice object for `x[start:end] = v` and `del x[start:end]` (the
    /// bounds are ints, bools or None).
    pub(super) fn new_slice(
        &mut self,
        start: Value<'a>,
        end: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        let bound = |v: Value<'a>| match v {
            Value::None => Ok(None),
            other => other.as_int().map(Some).ok_or(Error::TypeError),
        };
        let (start, end) = (bound(start)?, bound(end)?);
        let r = self.alloc_obj(Kind::Slice, 17)?;
        let b = self.heap.bytes_mut(r);
        b[0] = start.is_some() as u8 | (end.is_some() as u8) << 1;
        b[1..9].copy_from_slice(&start.unwrap_or(0).to_le_bytes());
        b[9..17].copy_from_slice(&end.unwrap_or(0).to_le_bytes());
        Ok(Value::Obj(r))
    }

    /// The bounds of a slice object, `None` where they were left out.
    pub(super) fn slice_bounds(&self, key: Value<'a>) -> Option<(Option<i64>, Option<i64>)> {
        let Value::Obj(r) = key else { return None };
        if self.heap.kind(r) != Kind::Slice {
            return None;
        }
        let b = self.heap.bytes(r);
        let int = |at: usize| i64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]));
        Some((
            (b[0] & 1 != 0).then(|| int(1)),
            (b[0] & 2 != 0).then(|| int(9)),
        ))
    }

    /// The indexes `a..b` a slice object covers in a sequence of `n`,
    /// clamped like Python's (`b` is never below `a`).
    pub(super) fn slice_range(&self, key: Value<'a>, n: usize) -> (usize, usize) {
        let (start, end) = self.slice_bounds(key).unwrap_or((None, None));
        clamp_slice(start, end, n)
    }

    fn list_remove_at(&mut self, r: ObjRef, i: usize) {
        let n = self.count(r);
        let from = HEADER + (i + 1) * SLOT;
        self.heap
            .bytes_mut(r)
            .copy_within(from..HEADER + n * SLOT, from - SLOT);
        self.set_count(r, n - 1);
    }

    // ---- operators -----------------------------------------------------

    /// `+` and `*` on lists and tuples; `|`, `&`, `-` and `^` on sets.
    pub(super) fn container_binop(
        &mut self,
        op: BinOp,
        lhs: Value<'a>,
        rhs: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        if let (Some(x), Some(y)) = (self.set_ref(lhs), self.set_ref(rhs)) {
            return self.set_combine(op, x, y);
        }
        match op {
            BinOp::Add => {
                let (Some(x), Some(y)) = (self.seq(lhs), self.seq(rhs)) else {
                    return Err(Error::TypeError);
                };
                let kind = self.heap.kind(x);
                if kind != self.heap.kind(y) {
                    return Err(Error::TypeError);
                }
                let (n, m) = (self.count(x), self.count(y));
                let dst = self.new_container(kind, n + m)?;
                for i in 0..n {
                    let v = self.slot(x, i);
                    self.set_slot(dst, i, v);
                }
                for i in 0..m {
                    let v = self.slot(y, i);
                    self.set_slot(dst, n + i, v);
                }
                self.set_count(dst, n + m);
                Ok(Value::Obj(dst))
            }
            BinOp::Mul => {
                let (r, times) = match (self.seq(lhs), self.seq(rhs)) {
                    (Some(r), None) => (r, rhs.as_int().ok_or(Error::TypeError)?),
                    (None, Some(r)) => (r, lhs.as_int().ok_or(Error::TypeError)?),
                    _ => return Err(Error::TypeError),
                };
                let n = self.count(r);
                let times = times.max(0) as usize;
                let total = n.checked_mul(times).ok_or(Error::OutOfMemory)?;
                let dst = self.new_container(self.heap.kind(r), total)?;
                for k in 0..total {
                    let v = self.slot(r, k % n);
                    self.set_slot(dst, k, v);
                }
                self.set_count(dst, total);
                Ok(Value::Obj(dst))
            }
            _ => Err(Error::TypeError),
        }
    }

    // ---- iteration -----------------------------------------------------

    /// The next element of `it` (rooted) at position `state`, or `None` at
    /// the end. Works for lists, tuples, dicts (keys), sets, ranges, strings
    /// and bytes.
    pub(super) fn iter_next(
        &mut self,
        it: Value<'a>,
        state: &mut usize,
    ) -> Result<Option<Value<'a>>, Error> {
        let i = *state;
        match it {
            Value::Obj(r) if self.heap.kind(r) == Kind::Instance => self.instance_next(it),
            Value::Obj(r) => {
                let kind = self.heap.kind(r);
                let next = match kind {
                    Kind::Range => {
                        let parts = range_parts(&self.heap.view(), r);
                        (i < range_len(parts)).then(|| Value::Int(parts.0 + i as i64 * parts.2))
                    }
                    Kind::Dict => (i < self.count(r)).then(|| self.slot(r, 2 * i)),
                    Kind::List | Kind::Tuple | Kind::Set | Kind::FrozenSet => {
                        (i < self.count(r)).then(|| self.slot(r, i))
                    }
                    Kind::File => return self.file_next_line(r),
                    Kind::MemoryView => self
                        .bytes_of(it)
                        .and_then(|d| d.get(i))
                        .map(|&b| Value::Int(b as i64)),
                    _ => return Err(Error::TypeError),
                };
                *state += 1;
                Ok(next)
            }
            Value::Str(_) | Value::HStr(_) => {
                let text = self.str_of(it).unwrap_or("");
                let Some(ch) = text[i..].chars().next() else {
                    return Ok(None);
                };
                *state += ch.len_utf8();
                self.substring(it, i, i + ch.len_utf8()).map(Some)
            }
            Value::Bytes(_) | Value::HBytes(_) => {
                let data = self.bytes_of(it).unwrap_or(&[]);
                *state += 1;
                Ok(data.get(i).map(|&b| Value::Int(b as i64)))
            }
            _ => Err(Error::TypeError),
        }
    }

    /// `it`, ready for `iter_next`: `globals()` becomes a snapshot dict
    /// (which the caller must root).
    pub(super) fn iterable(&mut self, it: Value<'a>) -> Result<Value<'a>, Error> {
        match it {
            Value::Globals => self.globals_dict(),
            other if self.as_instance(other).is_some() => {
                let base = self.sp;
                self.push(other)?; // (rooted during __iter__)
                let result = self.instance_iter(other);
                self.sp = base;
                result
            }
            other => Ok(other),
        }
    }

    /// A new list with the elements of the iterable `it` (rooted).
    pub(super) fn collect_list(&mut self, it: Value<'a>, kind: Kind) -> Result<Value<'a>, Error> {
        let it = self.iterable(it)?;
        let base = self.sp;
        self.push(it)?;
        let result = self.collect_list_from(it, kind);
        self.sp = base;
        result
    }

    fn collect_list_from(&mut self, it: Value<'a>, kind: Kind) -> Result<Value<'a>, Error> {
        let cap = self.container_len(it).unwrap_or(0);
        let r = self.new_container(Kind::List, cap)?;
        let base = self.sp;
        self.push(Value::Obj(r))?;
        let result = self.extend_list(r, it);
        self.sp = base;
        result?;
        if kind == Kind::Tuple {
            // Same layout: a tuple is a list that can't change
            self.heap.set_kind(r, Kind::Tuple);
        }
        Ok(Value::Obj(r))
    }

    /// `list.extend(it)`; `r` and `it` rooted.
    fn extend_list(&mut self, r: ObjRef, it: Value<'a>) -> Result<(), Error> {
        let mut state = 0;
        while let Some(v) = self.iter_next(it, &mut state)? {
            self.list_append(r, v)?;
        }
        Ok(())
    }

    /// Unpacks `v` (rooted) into exactly `out.len()` values.
    pub(super) fn unpack(&mut self, v: Value<'a>, out: &mut [Value<'a>]) -> Result<(), Error> {
        let mut state = 0;
        let mut n = 0;
        while let Some(x) = self.iter_next(v, &mut state)? {
            if n == out.len() {
                return Err(Error::ValueError); // too many values to unpack
            }
            out[n] = x;
            n += 1;
            // Elements made while unpacking a heap string must stay rooted
            self.push(x)?;
        }
        self.sp -= n;
        if n != out.len() {
            return Err(Error::ValueError); // not enough values to unpack
        }
        Ok(())
    }

    // ---- methods -------------------------------------------------------

    /// Methods of lists, tuples and dicts; `None` if `receiver` isn't one.
    #[inline(never)]
    pub(super) fn container_method(
        &mut self,
        receiver: Value<'a>,
        name: &str,
        args: &[Value<'a>],
    ) -> Option<Result<Value<'a>, Error>> {
        let Value::Obj(r) = receiver else {
            return None;
        };
        let kind = self.heap.kind(r);
        Some(match kind {
            Kind::List | Kind::Tuple => self.seq_method(r, kind, name, args),
            Kind::Dict => self.dict_method(r, name, args),
            Kind::Set => self.set_method(r, name, args),
            // (a frozenset: the methods that don't change it)
            Kind::FrozenSet
                if !name.ends_with("update")
                    && !matches!(name, "add" | "remove" | "discard" | "pop" | "clear") =>
            {
                self.set_method(r, name, args)
            }
            _ => Err(Error::AttributeError),
        })
    }

    fn set_method(
        &mut self,
        r: ObjRef,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let base = self.sp;
        let result = (|| match (name, args) {
            ("add", [x]) => self.set_add(r, *x).map(|()| Value::None),
            ("remove" | "discard", [x]) => {
                match self.dict_find(r, *x)? {
                    Some(i) => self.dict_remove(r, i),
                    None if name == "remove" => return Err(Error::KeyError),
                    None => {}
                }
                Ok(Value::None)
            }
            ("pop", []) => {
                let n = self.count(r);
                if n == 0 {
                    return Err(Error::KeyError); // pop from an empty set
                }
                let v = self.slot(r, n - 1);
                self.dict_remove(r, n - 1);
                Ok(v)
            }
            ("clear", []) => {
                self.dict_index_drop(r);
                self.set_count(r, 0);
                Ok(Value::None)
            }
            ("copy", []) => self.set_combine(BinOp::BitOr, r, r),
            ("update", _) => {
                for &it in args {
                    self.set_extend(r, it)?;
                }
                Ok(Value::None)
            }
            ("union", _) => {
                let dst = self.set_combine(BinOp::BitOr, r, r)?;
                self.push(dst)?;
                let Value::Obj(d) = dst else {
                    return Err(Error::TypeError);
                };
                for &it in args {
                    self.set_extend(d, it)?;
                }
                Ok(dst)
            }
            ("intersection" | "difference", _) => {
                let op = if name == "intersection" {
                    BinOp::BitAnd
                } else {
                    BinOp::Sub
                };
                let mut acc = r;
                for &it in args {
                    let other = self.set_of(it)?;
                    let next = self.set_combine(op, acc, other)?;
                    self.push(next)?;
                    acc = self.set_ref(next).ok_or(Error::TypeError)?;
                }
                if args.is_empty() {
                    return self.set_combine(BinOp::BitOr, r, r);
                }
                Ok(Value::Obj(acc))
            }
            ("symmetric_difference", [it]) => {
                let other = self.set_of(*it)?;
                self.set_combine(BinOp::BitXor, r, other)
            }
            ("intersection_update" | "difference_update" | "symmetric_difference_update", _) => {
                let op = match name {
                    "intersection_update" => BinOp::BitAnd,
                    "difference_update" => BinOp::Sub,
                    _ => BinOp::BitXor,
                };
                for &it in args {
                    let other = self.set_of(it)?;
                    let next = self.set_combine(op, r, other)?;
                    self.push(next)?;
                    let n = self.set_ref(next).ok_or(Error::TypeError)?;
                    self.set_assign(r, n)?;
                }
                Ok(Value::None)
            }
            ("issubset" | "issuperset" | "isdisjoint", [it]) => {
                let other = self.set_of(*it)?;
                Ok(Value::Bool(match name {
                    "issubset" => self.set_subset(r, other),
                    "issuperset" => self.set_subset(other, r),
                    _ => (0..self.count(r)).all(|i| !self.set_has(other, self.slot(r, i))),
                }))
            }
            _ => Err(Error::AttributeError),
        })();
        self.sp = base;
        result
    }

    /// Set `r` gets the elements of set `src` (both rooted): the in-place
    /// methods and `|=`, `&=`, `-=`, `^=`.
    fn set_assign(&mut self, r: ObjRef, src: ObjRef) -> Result<(), Error> {
        self.dict_index_drop(r);
        self.set_count(r, 0);
        let n = self.count(src);
        self.reserve(r, n)?;
        for i in 0..n {
            let v = self.slot(src, i);
            self.set_slot(r, i, v);
        }
        self.set_count(r, n);
        Ok(())
    }

    /// `s |= t`, `s &= t`, `s -= t`, `s ^= t`: set `r` changed in place (as
    /// Python does: every name for the set sees it); `None` for other
    /// operators. `r` and `other` rooted.
    pub(super) fn set_update_op(
        &mut self,
        r: ObjRef,
        op: BinOp,
        other: Value<'a>,
    ) -> Option<Result<(), Error>> {
        if !matches!(
            op,
            BinOp::BitOr | BinOp::BitAnd | BinOp::Sub | BinOp::BitXor
        ) {
            return None;
        }
        let Some(y) = self.set_ref(other) else {
            return Some(Err(Error::TypeError));
        };
        let base = self.sp;
        let result = (|| {
            if op == BinOp::BitOr {
                return self.set_extend(r, other);
            }
            let next = self.set_combine(op, r, y)?;
            self.push(next)?;
            let n = self.set_ref(next).ok_or(Error::TypeError)?;
            self.set_assign(r, n)
        })();
        self.sp = base;
        Some(result)
    }

    fn seq_method(
        &mut self,
        r: ObjRef,
        kind: Kind,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let n = self.count(r);
        match (name, args) {
            ("count", [x]) => Ok(Value::Int(
                (0..n).filter(|&i| self.equal(self.slot(r, i), *x)).count() as i64,
            )),
            ("index", [x]) => (0..n)
                .find(|&i| self.equal(self.slot(r, i), *x))
                .map(|i| Value::Int(i as i64))
                .ok_or(Error::ValueError),
            _ if kind == Kind::Tuple => Err(Error::AttributeError),
            ("append", [x]) => self.list_append(r, *x).map(|()| Value::None),
            ("extend", [it]) => self.extend_list(r, *it).map(|()| Value::None),
            ("insert", [at, x]) => {
                let at = at.as_int().ok_or(Error::TypeError)?;
                let at = (if at < 0 { at + n as i64 } else { at }).clamp(0, n as i64) as usize;
                self.list_append(r, *x)?;
                let v = self.slot(r, n);
                for i in (at..n).rev() {
                    let moved = self.slot(r, i);
                    self.set_slot(r, i + 1, moved);
                }
                self.set_slot(r, at, v);
                Ok(Value::None)
            }
            ("pop", [] | [_]) => {
                let i = match args.first() {
                    Some(i) => i.as_int().ok_or(Error::TypeError)?,
                    None => -1,
                };
                let i = norm_index(i, n).ok_or(Error::IndexError)?;
                let v = self.slot(r, i);
                self.list_remove_at(r, i);
                // Still reachable from the caller's stack slot? No: keep it
                // rooted by returning it right away (no allocation follows).
                Ok(v)
            }
            ("remove", [x]) => {
                let i = (0..n)
                    .find(|&i| self.equal(self.slot(r, i), *x))
                    .ok_or(Error::ValueError)?;
                self.list_remove_at(r, i);
                Ok(Value::None)
            }
            ("clear", []) => {
                self.set_count(r, 0);
                Ok(Value::None)
            }
            ("reverse", []) => {
                for i in 0..n / 2 {
                    let (a, b) = (self.slot(r, i), self.slot(r, n - 1 - i));
                    self.set_slot(r, i, b);
                    self.set_slot(r, n - 1 - i, a);
                }
                Ok(Value::None)
            }
            ("sort", []) => self.sort_list(r, None, false).map(|()| Value::None),
            ("copy", []) => self.container_slice(r, None, None),
            _ => Err(Error::AttributeError),
        }
    }

    /// Stable insertion sort with `<` (fine for the list sizes of an MCU),
    /// optionally by `key(element)` and/or in reverse order. `r` is rooted.
    #[inline(never)]
    pub(super) fn sort_list(
        &mut self,
        r: ObjRef,
        key: Option<Value<'a>>,
        reverse: bool,
    ) -> Result<(), Error> {
        let n = self.count(r);
        let base = self.sp;
        let result = (|| {
            // The keys, in a list of their own (rooted), moved along with the elements
            let keys = match key {
                Some(f) => {
                    let k = self.new_container(Kind::List, n)?;
                    self.push(Value::Obj(k))?;
                    for i in 0..n {
                        let kv = self.call_value(f, &[self.slot(r, i)], &[])?;
                        let kv = self.stored(kv)?;
                        self.set_slot(k, i, kv);
                        self.set_count(k, i + 1);
                    }
                    Some(k)
                }
                None => None,
            };
            let by = keys.unwrap_or(r);
            for i in 1..n {
                let mut j = i;
                while j > 0 {
                    let (a, b) = (self.slot(by, j - 1), self.slot(by, j));
                    let move_left = if reverse {
                        self.compare_values(CmpOp::Lt, a, b)?
                    } else {
                        self.compare_values(CmpOp::Lt, b, a)?
                    };
                    if !move_left {
                        break;
                    }
                    for list in [Some(r), keys].into_iter().flatten() {
                        let (a, b) = (self.slot(list, j - 1), self.slot(list, j));
                        self.set_slot(list, j - 1, b);
                        self.set_slot(list, j, a);
                    }
                    j -= 1;
                }
            }
            Ok(())
        })();
        self.sp = base;
        result
    }

    /// `key=` and `reverse=` of `sorted()` and `list.sort()`.
    pub(super) fn sort_options(
        &self,
        kwargs: &[(Value<'a>, Value<'a>)],
    ) -> Result<(Option<Value<'a>>, bool), Error> {
        let mut options = (None, false);
        for &(name, v) in kwargs {
            match self.str_of(name) {
                Some("key") if v != Value::None => options.0 = Some(v),
                Some("key") => {}
                Some("reverse") => options.1 = self.truthy(v),
                _ => return Err(Error::TypeError),
            }
        }
        Ok(options)
    }

    /// `sorted(it, key=..., reverse=...)`.
    pub(super) fn sorted(
        &mut self,
        it: Value<'a>,
        kwargs: &[(Value<'a>, Value<'a>)],
    ) -> Result<Value<'a>, Error> {
        let (key, reverse) = self.sort_options(kwargs)?;
        let v = self.collect_list(it, Kind::List)?;
        let r = self.seq(v).ok_or(Error::TypeError)?;
        let base = self.sp;
        self.push(v)?;
        let result = self.sort_list(r, key, reverse);
        self.sp = base;
        result.map(|()| v)
    }

    fn dict_method(
        &mut self,
        r: ObjRef,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let n = self.count(r);
        match (name, args) {
            ("get", [key] | [key, _]) => Ok(match self.dict_find(r, *key)? {
                Some(i) => self.slot(r, 2 * i + 1),
                None => args.get(1).copied().unwrap_or(Value::None),
            }),
            ("pop", [key] | [key, _]) => match self.dict_find(r, *key)? {
                Some(i) => {
                    let v = self.slot(r, 2 * i + 1);
                    self.dict_remove(r, i);
                    Ok(v)
                }
                None => args.get(1).copied().ok_or(Error::KeyError),
            },
            ("setdefault", [key] | [key, _]) => match self.dict_find(r, *key)? {
                Some(i) => Ok(self.slot(r, 2 * i + 1)),
                None => {
                    let v = args.get(1).copied().unwrap_or(Value::None);
                    self.dict_set(r, *key, v)?;
                    let i = self.count(r) - 1;
                    Ok(self.slot(r, 2 * i + 1))
                }
            },
            ("update", [other]) => {
                let src = self.dict(*other).ok_or(Error::TypeError)?;
                for i in 0..self.count(src) {
                    let (k, v) = (self.slot(src, 2 * i), self.slot(src, 2 * i + 1));
                    self.dict_set(r, k, v)?;
                }
                Ok(Value::None)
            }
            ("clear", []) => {
                self.dict_index_drop(r);
                self.set_count(r, 0);
                Ok(Value::None)
            }
            ("copy", []) => {
                let dst = self.new_container(Kind::Dict, n)?;
                for i in 0..2 * n {
                    let v = self.slot(r, i);
                    self.set_slot(dst, i, v);
                }
                self.set_count(dst, n);
                Ok(Value::Obj(dst))
            }
            // Views would need their own type: these return lists
            ("keys" | "values", []) => {
                let dst = self.new_container(Kind::List, n)?;
                let off = (name == "values") as usize;
                for i in 0..n {
                    let v = self.slot(r, 2 * i + off);
                    self.set_slot(dst, i, v);
                }
                self.set_count(dst, n);
                Ok(Value::Obj(dst))
            }
            ("items", []) => {
                let dst = self.new_container(Kind::List, n)?;
                let base = self.sp;
                self.push(Value::Obj(dst))?;
                let result = (|| {
                    for i in 0..n {
                        let pair = self.new_container(Kind::Tuple, 2)?;
                        let (k, v) = (self.slot(r, 2 * i), self.slot(r, 2 * i + 1));
                        self.set_slot(pair, 0, k);
                        self.set_slot(pair, 1, v);
                        self.set_count(pair, 2);
                        self.set_slot(dst, i, Value::Obj(pair));
                        self.set_count(dst, i + 1);
                    }
                    Ok(Value::Obj(dst))
                })();
                self.sp = base;
                result
            }
            _ => Err(Error::AttributeError),
        }
    }

    // ---- built-in functions ----------------------------------------------

    /// Built-ins for containers and iterables; `None` if `name` isn't one.
    #[inline(never)]
    pub(super) fn container_builtin(
        &mut self,
        name: &str,
        args: &[Value<'a>],
    ) -> Option<Result<Value<'a>, Error>> {
        Some(match (name, args) {
            ("list", []) => self.new_container(Kind::List, 0).map(Value::Obj),
            ("list", [it]) => self.collect_list(*it, Kind::List),
            ("tuple", []) => self.new_container(Kind::Tuple, 0).map(Value::Obj),
            ("tuple", [it]) => match self.obj_kind(*it) {
                Some(Kind::Tuple) => Ok(*it),
                _ => self.collect_list(*it, Kind::Tuple),
            },
            ("dict", []) => self.new_container(Kind::Dict, 0).map(Value::Obj),
            ("set", []) => self.new_container(Kind::Set, 0).map(Value::Obj),
            ("frozenset", []) => self.new_container(Kind::FrozenSet, 0).map(Value::Obj),
            // (a frozenset given is the result itself, as in CPython)
            ("frozenset", [it]) if self.obj_kind(*it) == Some(Kind::FrozenSet) => Ok(*it),
            ("set" | "frozenset", [it]) => {
                let kind = if name == "set" {
                    Kind::Set
                } else {
                    Kind::FrozenSet
                };
                let base = self.sp;
                let r = self.set_of(*it).and_then(|r| {
                    // A set given is copied
                    let r = if Value::Obj(r) == *it {
                        self.set_combine(BinOp::BitOr, r, r)?
                    } else {
                        Value::Obj(r)
                    };
                    if let Value::Obj(r) = r {
                        self.heap.set_kind(r, kind);
                    }
                    Ok(r)
                });
                self.sp = base;
                r
            }
            ("dict", [d]) => match self.dict(*d) {
                Some(r) => self.dict_method(r, "copy", &[]),
                None => Err(Error::TypeError),
            },
            ("range", [_] | [_, _] | [_, _, _]) => self.range(args),
            ("sorted", [it]) => self.sorted(*it, &[]),
            ("reversed", [it]) => self.collect_list(*it, Kind::List).inspect(|&v| {
                if let Some(r) = self.seq(v) {
                    let _ = self.seq_method(r, Kind::List, "reverse", &[]);
                }
            }),
            ("sum", [it] | [it, _]) => {
                let it = *it;
                (|| {
                    // Plain `+` from left to right (ints, and floats like
                    // MicroPython: no compensated summation)
                    let mut total = args.get(1).copied().unwrap_or(Value::Int(0));
                    if total.as_int().is_none() && !matches!(total, Value::Float(_)) {
                        return Err(Error::TypeError);
                    }
                    let mut state = 0;
                    while let Some(v) = self.iter_next(it, &mut state)? {
                        if v.as_int().is_none() && !matches!(v, Value::Float(_)) {
                            return Err(Error::TypeError);
                        }
                        total = super::binop(crate::ast_parser::BinOp::Add, total, v)?;
                    }
                    // `sum([True, True])` is 2, not True
                    Ok(match total {
                        Value::Bool(b) => Value::Int(b as i64),
                        other => other,
                    })
                })()
            }
            ("any" | "all", [it]) => {
                let want = name == "any";
                let mut state = 0;
                loop {
                    match self.iter_next(*it, &mut state) {
                        Ok(Some(v)) if self.truthy(v) == want => break Ok(Value::Bool(want)),
                        Ok(Some(_)) => {}
                        Ok(None) => break Ok(Value::Bool(!want)),
                        Err(e) => break Err(e),
                    }
                }
            }
            ("min" | "max", [it]) => {
                let want = if name == "min" { CmpOp::Lt } else { CmpOp::Gt };
                let mut state = 0;
                let mut best: Option<Value<'a>> = None;
                loop {
                    match self.iter_next(*it, &mut state) {
                        Ok(Some(v)) => {
                            let better = match best {
                                None => Ok(true),
                                Some(b) => self.compare_values(want, v, b),
                            };
                            match better {
                                Ok(true) => {
                                    // Keep the candidate rooted (heap strings of a str)
                                    if best.is_some() {
                                        self.sp -= 1;
                                    }
                                    if let Err(e) = self.push(v) {
                                        break Err(e);
                                    }
                                    best = Some(v);
                                }
                                Ok(false) => {}
                                Err(e) => break Err(e),
                            }
                        }
                        Ok(None) => break best.ok_or(Error::ValueError),
                        Err(e) => break Err(e),
                    }
                }
                .inspect(|_| self.sp -= 1)
            }
            ("enumerate" | "zip", _) => self.pairs(name, args),
            _ => return None,
        })
    }

    fn range(&mut self, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let mut n = [0i64; 3];
        for (slot, v) in n.iter_mut().zip(args) {
            *slot = v.as_int().ok_or(Error::TypeError)?;
        }
        let (start, stop, step) = match args.len() {
            1 => (0, n[0], 1),
            2 => (n[0], n[1], 1),
            _ => (n[0], n[1], n[2]),
        };
        if step == 0 {
            return Err(Error::ValueError);
        }
        let r = self.alloc_obj(Kind::Range, 24)?;
        let b = self.heap.bytes_mut(r);
        for (i, x) in [start, stop, step].iter().enumerate() {
            b[i * 8..i * 8 + 8].copy_from_slice(&x.to_le_bytes());
        }
        Ok(Value::Obj(r))
    }

    /// `enumerate(it, [start])` and `zip(a, b, ...)` as lists of tuples
    /// (there are no lazy iterators).
    fn pairs(&mut self, name: &str, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let (sources, start) = match (name, args) {
            ("enumerate", [_]) => (&args[..1], 0),
            ("enumerate", [_, s]) => (&args[..1], s.as_int().ok_or(Error::TypeError)?),
            ("zip", [_, ..]) if args.len() <= 4 => (args, 0),
            _ => return Err(Error::TypeError),
        };
        let width = if name == "enumerate" {
            2
        } else {
            sources.len()
        };
        let dst = self.new_container(Kind::List, 0)?;
        let base = self.sp;
        self.push(Value::Obj(dst))?;
        let result = (|| {
            let mut states = [0usize; 4];
            let mut index = start;
            'outer: loop {
                let tuple = self.new_container(Kind::Tuple, width)?;
                self.push(Value::Obj(tuple))?;
                let mut k = 0;
                if name == "enumerate" {
                    self.set_slot(tuple, 0, Value::Int(index));
                    self.set_count(tuple, 1);
                    k = 1;
                }
                for (s, src) in sources.iter().enumerate() {
                    let Some(v) = self.iter_next(*src, &mut states[s])? else {
                        break 'outer;
                    };
                    let v = self.stored(v)?;
                    self.set_slot(tuple, k, v);
                    k += 1;
                    self.set_count(tuple, k);
                }
                self.list_append(dst, Value::Obj(tuple))?;
                self.sp -= 1;
                index += 1;
            }
            Ok(Value::Obj(dst))
        })();
        self.sp = base;
        result
    }

    // ---- garbage collection ----------------------------------------------

    /// Marks `v` and everything reachable from it.
    pub(super) fn mark_value(
        &mut self,
        v: Value<'a>,
        work: &mut [ObjRef; MARK_WORK],
        n: &mut usize,
    ) {
        let r = match v {
            Value::HStr(r) | Value::HBytes(r) => {
                self.heap.mark(r);
                return;
            }
            Value::Func(i) => {
                let (word, bit) = (i as usize / 128, 1u128 << (i % 128));
                if self.func_marks[word] & bit == 0 {
                    self.func_marks[word] |= bit;
                    if let Some(f) = self.funcs.slots()[i as usize] {
                        self.mark_value(f.defaults, work, n);
                        self.mark_value(f.module, work, n);
                    }
                }
                return;
            }
            Value::Obj(r) => r,
            _ => return,
        };
        if self.heap.mark(r) && self.heap.kind(r).is_container() {
            if *n < work.len() {
                work[*n] = r;
                *n += 1;
            } else {
                // The work list is full: `collect` picks it up later
                self.heap.defer(r);
            }
        }
    }

    /// Marks the contents of the containers in `work` (and theirs).
    pub(super) fn trace(&mut self, work: &mut [ObjRef; MARK_WORK], n: &mut usize) {
        while *n > 0 {
            *n -= 1;
            let r = work[*n];
            let slots = self.count(r)
                * if self.heap.kind(r) == Kind::Dict {
                    2
                } else {
                    1
                };
            for i in 0..slots {
                let v = self.slot(r, i);
                self.mark_value(v, work, n);
            }
        }
    }
}
