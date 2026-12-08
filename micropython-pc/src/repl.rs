//! `mpy-cli --repl`: a REPL on stdin/stdout that speaks the same protocol as
//! the ESP32 firmware, the friendly REPL (`>>> `) and MicroPython's raw REPL
//! (Ctrl-A ... Ctrl-D), so tools such as Thonny or mpremote can be tested
//! against the interpreter on a PC (connect them through a pseudo-terminal,
//! see `tools/pty_repl.py`).
//!
//! The session keeps its variables between commands, like a board; Ctrl-D in
//! an empty raw REPL (or at `>>> `) is a soft reboot that starts a new
//! interpreter. Files are the folder's (or in RAM with `--ram`). `input()` reads
//! from the same bytes as the REPL.

use crate::bridge::{self, Input, PcBridge, Stdout, ABORT};
use crate::memory::Memory;
use micropython_rs::{Error, FileSystem, Interpreter, Output};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;

const CTRL_A: u8 = 0x01;
const CTRL_B: u8 = 0x02;
const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const CTRL_E: u8 = 0x05;

static RUNNING: AtomicBool = AtomicBool::new(false);

fn write(s: &str) {
    Stdout.write_str(s);
}

/// Bytes from stdin (`bridge::share_console`: the REPL's, `input()`'s and
/// `sys.stdin`'s); Ctrl-C while a program runs sets the abort flag.
fn start_reader() {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut byte = [0u8; 1];
        while stdin.read(&mut byte).is_ok_and(|n| n == 1) {
            if byte[0] == CTRL_C && RUNNING.load(Ordering::Relaxed) {
                ABORT.store(true, Ordering::Relaxed);
                continue;
            }
            if tx.send(byte[0]).is_err() {
                break;
            }
        }
        // stdin closed: the channel closes, and the session ends once
        // everything received so far has run
    });
    bridge::share_console(rx);
}

/// Sources must live as long as the interpreter: a REPL session keeps them.
fn keep(source: Vec<u8>) -> Result<&'static str, Error> {
    let text = String::from_utf8(source).map_err(|_| Error::UnexpectedChar('?'))?;
    Ok(Box::leak(text.into_boxed_str()))
}

type Vm = Interpreter<'static, Stdout, PcBridge>;

/// A new interpreter on `memory`.
///
/// # Safety
///
/// The interpreter that had `memory` before must be gone (dropped).
unsafe fn new_vm(files: &'static RefCell<dyn FileSystem>, memory: &mut Memory) -> Vm {
    let out: &'static mut Stdout = Box::leak(Box::new(Stdout));
    let hw: &'static mut PcBridge = Box::leak(Box::new(PcBridge::new(Input::shared())));
    // SAFETY: the caller's promise
    let parts = unsafe { memory.parts() };
    let mut vm = Interpreter::with_hardware(out, hw)
        .with_heap(parts.heap)
        .with_heap_table(parts.table)
        .with_files(files)
        .with_module_memory(parts.modules)
        .with_stmt_cache(parts.cache)
        .with_func_slots(parts.funcs)
        .with_frozen_modules(bridge::FROZEN)
        // sys.argv: [''] at an interactive prompt, as CPython
        .with_sys(bridge::platform(), &[""]);
    vm.set_abort_flag(&ABORT);
    vm.set_console_input(bridge::console_read);
    vm.set_console_end(bridge::console_ended);
    vm.set_stack_floor(crate::memory::stack_floor());
    vm
}

fn run(vm: &mut Vm, source: &'static str, interactive: bool) -> Result<(), Error> {
    ABORT.store(false, Ordering::Relaxed);
    RUNNING.store(true, Ordering::Relaxed);
    vm.set_interactive(interactive);
    let result = vm.eval(source);
    vm.set_interactive(false);
    RUNNING.store(false, Ordering::Relaxed);
    result
}

/// A Python traceback, like the firmware prints it.
fn report(vm: &mut Vm, result: Result<(), Error>) {
    if let Err(err) = result {
        vm.print_traceback(err, "<stdin>");
        write("\n");
    }
}

fn banner() {
    write(concat!(
        "MicroPython-compatible micropython-rs ",
        env!("CARGO_PKG_VERSION"),
        " on a PC; Type \"help()\" for more information.\r\n"
    ));
}

pub fn main(files: &'static RefCell<dyn FileSystem>, mut memory: Memory) -> ! {
    start_reader();
    // SAFETY: the first interpreter
    let mut vm = unsafe { new_vm(files, &mut memory) };
    let mut raw = false;
    let mut line: Vec<u8> = Vec::new();
    banner();
    write(">>> ");
    loop {
        let Some(byte) = bridge::console_wait() else {
            std::process::exit(0);
        };
        match byte {
            CTRL_A => {
                raw = true;
                line.clear();
                write("raw REPL; CTRL-B to exit\r\n>");
            }
            CTRL_B => {
                raw = false;
                line.clear();
                write("\r\n");
                banner();
                write(">>> ");
            }
            CTRL_C => {
                line.clear();
                if !raw {
                    write("\r\nKeyboardInterrupt\r\n>>> ");
                }
            }
            CTRL_D if line.is_empty() => {
                // Soft reboot: a new interpreter (files stay)
                // SAFETY: the old interpreter (it has no destructor) isn't
                // used again: the new one takes its place and its memory
                vm = unsafe { new_vm(files, &mut memory) };
                if raw {
                    write("OK\r\n"); // like MicroPython: the empty command is acknowledged
                }
                write("MPY: soft reboot\r\n");
                if raw {
                    write("raw REPL; CTRL-B to exit\r\n>");
                } else {
                    banner();
                    write(">>> ");
                }
            }
            CTRL_D if raw => {
                // "OK", the output, \x04, the error text, \x04, ">"
                write("OK");
                let result = match keep(std::mem::take(&mut line)) {
                    Ok(source) => run(&mut vm, source, false),
                    Err(err) => Err(err),
                };
                write("\x04");
                report(&mut vm, result);
                write("\x04>");
            }
            CTRL_E if raw && line.is_empty() => {
                // Raw-paste mode: "understood, but not supported"
                let (a, b) = (bridge::console_wait(), bridge::console_wait());
                if a == Some(b'A') && b == Some(CTRL_A) {
                    write("R\x00");
                }
            }
            b'\r' | b'\n' if !raw => {
                write("\r\n");
                if !line.is_empty() {
                    if let Ok(source) = keep(std::mem::take(&mut line)) {
                        let result = run(&mut vm, source, true);
                        report(&mut vm, result);
                    }
                }
                write(">>> ");
            }
            byte => {
                line.push(byte);
                if !raw {
                    let _ = std::io::stdout().lock().write_all(&[byte]);
                    let _ = std::io::stdout().flush();
                }
            }
        }
    }
}
