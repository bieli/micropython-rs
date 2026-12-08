// ============================================================================
// SYS.STDIN: what is typed on the console while a script runs
// ============================================================================
//
// `sys.stdin` is this core module (`_stdin`), so it is one object (`is`
// holds) and needs no heap. The application gives the interpreter a source
// of typed bytes (`Interpreter::set_console_input`: a board's REPL passes its
// console's receive buffer); without one, stdin is at its end ('').
//
//   sys.stdin.read(1)       one character, waiting for it
//   sys.stdin.readline()    a line: Enter ('\r' or '\n') ends it, as '\n'
//   sys.stdin.read()        everything until Ctrl-D
//
// A console that ends (a PC's stdin from a pipe, `set_console_end`): the
// reads stop there, with what came ('' at the end), as CPython's do.
//
// Up to 256 bytes a call. Not echoed (MicroPython's stdin isn't either).
// Ctrl-C still stops the script (KeyboardInterrupt). `select.poll()` asks
// `_ready()`: a character waiting (it's kept for the next read).

use super::{Interpreter, Value};
use crate::heap::Kind;
use crate::{Error, HardwareBridge, HwFn, Module, Output};
use core::sync::atomic::Ordering;

/// `sys.stdin`.
pub(crate) const STDIN: Module = Module {
    name: "_stdin",
    doc: "sys.stdin: what is typed on the console",
    functions: &[
        HwFn::with_args(
            "read",
            0,
            1,
            "[n]",
            "n characters, waiting for them (all until Ctrl-D without n)",
        ),
        HwFn::new("readline", "", "a line (Enter ends it), with '\\n'"),
        HwFn::new("_ready", "", "for select: 1 when a character is waiting"),
    ],
    constants: &[],
};

/// The most bytes one call gives.
const MAX_READ: usize = 256;
const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;

impl<'a, O: Output, H: HardwareBridge> Interpreter<'a, O, H> {
    /// The next typed byte; with `wait`, waits for it (Ctrl-C stops the
    /// wait). `None`: nothing yet, no console, or the console's end.
    fn console_byte(&mut self, wait: bool) -> Result<Option<u8>, Error> {
        if let Some(b) = self.console_peek.take() {
            return Ok(Some(b));
        }
        let Some(read) = self.console_in else {
            return Ok(None);
        };
        loop {
            let aborted = self.abort.is_some_and(|f| f.load(Ordering::Relaxed));
            match read() {
                Some(CTRL_C) if aborted => return Err(Error::Interrupted),
                Some(b) => return Ok(Some(b)),
                None if aborted => return Err(Error::Interrupted),
                None if !wait || self.console_ended() => return Ok(None),
                None => {}
            }
        }
    }

    /// Nothing more will come (`set_console_end`).
    fn console_ended(&self) -> bool {
        self.console_end.is_some_and(|ended| ended())
    }

    /// The functions of `sys.stdin`.
    pub(super) fn stdin_call(
        &mut self,
        name: &str,
        args: &[Value<'a>],
    ) -> Result<Value<'a>, Error> {
        let mut buf = [0u8; MAX_READ];
        let mut len = 0;
        match name {
            "_ready" => {
                let b = self.console_byte(false)?;
                self.console_peek = b;
                // (at the end, a read gives '' at once: readable)
                return Ok(Value::Int((b.is_some() || self.console_ended()) as i64));
            }
            "readline" => {
                while len < MAX_READ {
                    let Some(b) = self.console_byte(true)? else {
                        break;
                    };
                    if b == b'\r' || b == b'\n' {
                        buf[len] = b'\n';
                        len += 1;
                        // ("\r\n": one Enter)
                        if b == b'\r' {
                            match self.console_byte(false)? {
                                Some(b'\n') | None => {}
                                other => self.console_peek = other,
                            }
                        }
                        break;
                    }
                    buf[len] = b;
                    len += 1;
                }
            }
            _ => {
                // read(n): n characters (a character is 1-4 bytes of UTF-8);
                // read(): until Ctrl-D
                let n = match args.first() {
                    Some(v) => v.as_int().ok_or(Error::TypeError)?,
                    None => -1,
                };
                let mut chars = 0;
                while n < 0 || chars < n {
                    let Some(lead) = self.console_byte(true)? else {
                        break;
                    };
                    if n < 0 && lead == CTRL_D {
                        break;
                    }
                    let size = match lead {
                        0xF0.. => 4,
                        0xE0.. => 3,
                        0xC0.. => 2,
                        _ => 1,
                    };
                    if len + size > MAX_READ {
                        self.console_peek = Some(lead);
                        break;
                    }
                    buf[len] = lead;
                    for k in 1..size {
                        buf[len + k] = self.console_byte(true)?.unwrap_or(0);
                    }
                    len += size;
                    chars += 1;
                }
            }
        }
        let text = core::str::from_utf8(&buf[..len]).map_err(|_| Error::ValueError)?;
        let r = self.alloc_obj(Kind::Str, text.len())?;
        self.heap.bytes_mut(r).copy_from_slice(text.as_bytes());
        Ok(Value::HStr(r))
    }
}
