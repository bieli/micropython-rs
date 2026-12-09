// ============================================================================
// TEXT METHODS OF BYTES: `split`, `join`, `strip`, `replace`, `upper`...
// ============================================================================
//
// What CPython's bytes and bytearray share with str, on bytes: `split`,
// `join`, `strip`/`lstrip`/`rstrip`, `replace`, `upper`/`lower`, `count`,
// `find`/`rfind`/`index`/`rindex` (with start and end), `partition`/
// `rpartition`, `isdigit`/`isalpha`/`isspace`/`isalnum`/`isupper`/
// `islower`. Letters, digits and white space are ASCII's, as in CPython. A
// bytearray's methods make bytearrays, a bytes' bytes (pieces of a source
// literal without a copy).
//
// The methods allocate as they go, and an allocation may move the heap: the
// receiver's bytes are read again after each one (by position).

use super::{Interpreter, Value};
use crate::heap::Kind;
use crate::{Error, HardwareBridge, Output};

/// White space for bytes, as CPython's: space, `\t\n\r\x0b\x0c`.
pub(super) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    /// Bytes `from..to` of `v` as a new value: a bytearray's piece is a
    /// bytearray, a source literal's a slice of it (no copy), a string's a
    /// string.
    pub(super) fn byte_slice(
        &mut self,
        v: Value<'a>,
        from: usize,
        to: usize,
    ) -> Result<Value<'a>, Error> {
        match v {
            Value::Bytes(b) => Ok(Value::Bytes(&b[from..to])),
            Value::Str(_) | Value::HStr(_) => self.substring(v, from, to),
            _ => {
                let r = self.alloc_obj(self.bytes_kind(v), to - from)?;
                self.copy_into(v, from, to, r, 0);
                Ok(Value::HBytes(r))
            }
        }
    }

    /// The bytes of argument `i` (bytes, bytearray or memoryview).
    fn arg_bytes(&self, args: &[Value<'a>], i: usize) -> Result<&[u8], Error> {
        args.get(i)
            .and_then(|&a| self.bytes_of(a))
            .ok_or(Error::TypeError)
    }

    /// The text methods of bytes `v` (rooted, as the arguments).
    #[inline(never)]
    pub(super) fn bytes_text_method(
        &mut self,
        v: Value<'a>,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let data = self.bytes_of(v).ok_or(Error::TypeError)?;
        match (name, args.len()) {
            ("split", 0..=2) => self.bytes_split(v, args),
            ("join", 1) => self.bytes_join(v, args[0]),
            ("strip" | "lstrip" | "rstrip", 0 | 1) => {
                let set = match args.first() {
                    None | Some(Value::None) => None,
                    Some(_) => Some(self.arg_bytes(args, 0)?),
                };
                let keep = |b: &u8| match set {
                    Some(set) => !set.contains(b),
                    None => !is_space(*b),
                };
                let from = match name {
                    "rstrip" => 0,
                    _ => data.iter().position(keep).unwrap_or(data.len()),
                };
                let to = match name {
                    "lstrip" => data.len(),
                    _ => data.iter().rposition(keep).map_or(from, |i| i + 1),
                };
                let to = to.max(from);
                self.byte_slice(v, from, to)
            }
            ("upper" | "lower", 0) => {
                let n = data.len();
                let r = self.alloc_obj(self.bytes_kind(v), n)?;
                self.copy_into(v, 0, n, r, 0);
                let out = self.heap.bytes_mut(r);
                if name == "upper" {
                    out.make_ascii_uppercase();
                } else {
                    out.make_ascii_lowercase();
                }
                Ok(Value::HBytes(r))
            }
            ("count", 1) => {
                let sub = self.arg_bytes(args, 0)?;
                Ok(Value::Int(if sub.is_empty() {
                    data.len() as i64 + 1
                } else {
                    let (mut n, mut pos) = (0, 0);
                    while let Some(k) = super::bytes::find_bytes(&data[pos..], sub) {
                        n += 1;
                        pos += k + sub.len();
                    }
                    n
                }))
            }
            ("isdigit" | "isalpha" | "isspace" | "isalnum" | "isupper" | "islower", 0) => {
                let test: fn(u8) -> bool = match name {
                    "isdigit" => |b| b.is_ascii_digit(),
                    "isalpha" => |b| b.is_ascii_alphabetic(),
                    "isspace" => is_space,
                    "isalnum" => |b| b.is_ascii_alphanumeric(),
                    "isupper" => |b| !b.is_ascii_lowercase(),
                    _ => |b| !b.is_ascii_uppercase(),
                };
                let cased = match name {
                    "isupper" => data.iter().any(u8::is_ascii_uppercase),
                    "islower" => data.iter().any(u8::is_ascii_lowercase),
                    _ => true,
                };
                Ok(Value::Bool(
                    !data.is_empty() && cased && data.iter().all(|&b| test(b)),
                ))
            }
            ("find" | "rfind" | "index" | "rindex", 1..=3) => {
                let sub = self.arg_bytes(args, 0)?;
                // The bounds as a slice's: negative from the end, clamped
                let n = data.len() as i64;
                let bound = |i: usize, default: i64| match args.get(i) {
                    None | Some(Value::None) => Ok(default),
                    Some(&Value::Int(x)) => Ok(if x < 0 { (x + n).max(0) } else { x.min(n) }),
                    Some(_) => Err(Error::TypeError),
                };
                let (from, to) = (bound(1, 0)? as usize, bound(2, n)? as usize);
                let found = if from > to || matches!(args.get(1), Some(&Value::Int(x)) if x > n) {
                    None
                } else if name.starts_with('r') {
                    let hay = &data[from..to];
                    (0..=hay.len().saturating_sub(sub.len()))
                        .rev()
                        .find(|&i| hay[i..].starts_with(sub))
                } else {
                    super::bytes::find_bytes(&data[from..to], sub)
                };
                match found {
                    Some(i) => Ok(Value::Int((from + i) as i64)),
                    None if name.ends_with("index") => Err(Error::ValueError), // not found
                    None => Ok(Value::Int(-1)),
                }
            }
            ("partition" | "rpartition", 1) => {
                let sep = self.arg_bytes(args, 0)?;
                if sep.is_empty() {
                    return Err(Error::ValueError); // empty separator
                }
                let at = if name == "rpartition" {
                    (0..=data.len().saturating_sub(sep.len()))
                        .rev()
                        .find(|&i| data[i..].starts_with(sep))
                } else {
                    super::bytes::find_bytes(data, sep)
                };
                let (n, sep_len) = (data.len(), sep.len());
                self.partition_tuple(v, at, n, args[0], sep_len, name == "rpartition")
            }
            ("replace", 2) => self.bytes_replace(v, args[0], args[1]),
            _ => Err(Error::AttributeError),
        }
    }

    /// The tuple of `partition` (`rpartition`: `right`) of `v`, `n` bytes
    /// long, at `at` (`None`: not found) around `sep`, `sep_len` bytes long
    /// (strings too, by their bytes).
    pub(super) fn partition_tuple(
        &mut self,
        v: Value<'a>,
        at: Option<usize>,
        n: usize,
        sep: Value<'a>,
        sep_len: usize,
        right: bool,
    ) -> Result<Value<'a>, Error> {
        let (a, b) = match at {
            Some(i) => (i, i + sep_len),
            None if right => (0, 0), // ('', '', the whole value)
            None => (n, n),          // (the whole value, '', '')
        };
        let base = self.sp;
        let result = (|| {
            let head = self.byte_slice(v, 0, a)?;
            self.push(head)?;
            let mid = match at {
                // (a bytearray's separator is a new bytearray, as CPython's)
                Some(_) if self.is_bytearray(v) => self.byte_slice(v, a, b)?,
                Some(_) => sep,
                None => self.byte_slice(v, 0, 0)?,
            };
            self.push(mid)?;
            let tail = self.byte_slice(v, b, n)?;
            self.push(tail)?;
            self.build(Kind::Tuple, 3)?;
            Ok(self.stack[self.sp - 1])
        })();
        self.sp = base;
        result
    }

    /// `b.split([sep, [maxsplit]])` (`b` rooted): a list of bytes.
    fn bytes_split(&mut self, v: Value<'a>, args: &[Value<'a>]) -> Result<Value<'a>, Error> {
        let sep = match args.first() {
            None | Some(Value::None) => None,
            Some(&s) if self.bytes_of(s).is_some() => Some(s),
            Some(_) => return Err(Error::TypeError),
        };
        if sep.is_some_and(|s| self.bytes_of(s).is_some_and(<[u8]>::is_empty)) {
            return Err(Error::ValueError); // empty separator
        }
        let maxsplit = match args.get(1) {
            Some(m) => m.as_int().ok_or(Error::TypeError)?,
            None => -1,
        };
        let list = self.new_container(Kind::List, 0)?;
        let base = self.sp;
        self.push(Value::Obj(list))?;
        let result = (|| {
            let (mut pos, mut splits) = (0, 0);
            loop {
                // Positions are read again each time: an allocation may move `v`
                let data = self.bytes_of(v).unwrap_or(b"");
                let len = data.len();
                let last = maxsplit >= 0 && splits == maxsplit;
                let (from, to, next) = match sep {
                    None => {
                        let from = data[pos..]
                            .iter()
                            .position(|&b| !is_space(b))
                            .map_or(len, |k| pos + k);
                        if from == len {
                            break;
                        }
                        let to = if last {
                            len
                        } else {
                            data[from..]
                                .iter()
                                .position(|&b| is_space(b))
                                .map_or(len, |k| from + k)
                        };
                        (from, to, if to == len { usize::MAX } else { to })
                    }
                    Some(sep) => {
                        let sep = self.bytes_of(sep).unwrap_or(b" ");
                        match super::bytes::find_bytes(&data[pos..], sep).filter(|_| !last) {
                            Some(k) => (pos, pos + k, pos + k + sep.len()),
                            None => (pos, len, usize::MAX),
                        }
                    }
                };
                let part = self.byte_slice(v, from, to)?;
                self.list_append(list, part)?;
                if next == usize::MAX {
                    break;
                }
                pos = next;
                splits += 1;
            }
            Ok(Value::Obj(list))
        })();
        self.sp = base;
        result
    }

    /// `sep.join(iterable)` for bytes (`sep` and `iterable` rooted).
    fn bytes_join(&mut self, sep: Value<'a>, it: Value<'a>) -> Result<Value<'a>, Error> {
        let items = match self.obj_kind(it) {
            Some(Kind::List | Kind::Tuple) => it,
            _ => self.collect_list(it, Kind::List)?,
        };
        let Value::Obj(r) = items else {
            return Err(Error::TypeError);
        };
        let base = self.sp;
        let result = (|| {
            self.push(items)?;
            let n = self.count(r);
            let sep_len = self.bytes_of(sep).map_or(0, <[u8]>::len);
            let mut len = sep_len * n.saturating_sub(1);
            for i in 0..n {
                // bytes-like items only (a str: TypeError, as CPython)
                len += self
                    .bytes_of(self.slot(r, i))
                    .ok_or(Error::TypeError)?
                    .len();
            }
            let dst = self.alloc_obj(self.bytes_kind(sep), len)?;
            let mut at = 0;
            for i in 0..n {
                if i > 0 {
                    at += self.copy_into(sep, 0, usize::MAX, dst, at);
                }
                at += self.copy_into(self.slot(r, i), 0, usize::MAX, dst, at);
            }
            Ok(Value::HBytes(dst))
        })();
        self.sp = base;
        result
    }

    /// `b.replace(old, new)` (all rooted): every `old` (not overlapping) as
    /// `new`; an empty `old` puts `new` between the bytes and at both ends.
    fn bytes_replace(
        &mut self,
        v: Value<'a>,
        old: Value<'a>,
        new: Value<'a>,
    ) -> Result<Value<'a>, Error> {
        let data = self.bytes_of(v).ok_or(Error::TypeError)?;
        let old_bytes = self.bytes_of(old).ok_or(Error::TypeError)?;
        let new_len = self.bytes_of(new).ok_or(Error::TypeError)?.len();
        let (n, old_len) = (data.len(), old_bytes.len());
        let hits = if old_len == 0 {
            n + 1
        } else {
            let (mut hits, mut pos) = (0, 0);
            while let Some(k) = super::bytes::find_bytes(&data[pos..], old_bytes) {
                hits += 1;
                pos += k + old_len;
            }
            hits
        };
        let dst = self.alloc_obj(self.bytes_kind(v), n - hits * old_len + hits * new_len)?;
        let (mut pos, mut at) = (0, 0);
        loop {
            // The next match in the (possibly moved) source
            let next = if old_len == 0 {
                (pos <= n).then_some(pos)
            } else {
                let data = self.bytes_of(v).unwrap_or(b"");
                let old_bytes = self.bytes_of(old).unwrap_or(b"");
                super::bytes::find_bytes(&data[pos..], old_bytes).map(|k| pos + k)
            };
            match next {
                Some(i) => {
                    at += self.copy_into(v, pos, i, dst, at);
                    at += self.copy_into(new, 0, usize::MAX, dst, at);
                    if old_len == 0 {
                        // then the byte at `i`
                        at += self.copy_into(v, i, (i + 1).min(n), dst, at);
                        pos = i + 1;
                    } else {
                        pos = i + old_len;
                    }
                }
                None => {
                    if pos < n {
                        self.copy_into(v, pos, usize::MAX, dst, at);
                    }
                    break;
                }
            }
        }
        Ok(Value::HBytes(dst))
    }
}
