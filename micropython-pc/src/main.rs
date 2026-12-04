//! `mpy-cli`: micropython-rs on a PC (Linux, macOS, Windows).
//!
//! ```text
//! mpy-cli script.py [args...]   run a script (sys.argv = [script.py, args...])
//! mpy-cli                       the REPL (also: mpy-cli --repl)
//! ```
//!
//! Scripts get the boards' interpreter with `time` (the PC's clock),
//! `input()`, `sys.argv`, `sys.platform` and `sys.exit(code)`; Ctrl-C raises
//! `KeyboardInterrupt`. Files live in RAM, as on a board's flat file system,
//! until ROADMAP 8.3.

mod bridge;
mod repl;

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::{env, fs, process};

use bridge::{Input, PcBridge, Stderr, Stdout, ABORT};
use micropython_rs::flatfs::{FlatFs, RamFlash, SLOT_SIZE};
use micropython_rs::{Error, Interpreter, Output};

/// While a script runs, Ctrl-C stops it; at the REPL's prompt the REPL
/// sees it (as a byte in a raw terminal), and in a normal terminal it does
/// what the REPL's Ctrl-C does: nothing more than a new prompt.
pub fn catch_ctrl_c() {
    let _ = ctrlc::set_handler(|| ABORT.store(true, Ordering::Relaxed));
}

fn usage(program: &str) -> ! {
    eprintln!("usage: {program} [script.py [args...]]   (no script, or --repl: the REPL)");
    process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let program = args.first().map_or("mpy-cli", String::as_str);
    match args.get(1).map(String::as_str) {
        None | Some("--repl") => {
            if args.len() > 2 {
                usage(program);
            }
            catch_ctrl_c();
            repl::main();
        }
        Some("-h" | "--help") => usage(program),
        Some(_) => {}
    }
    let path = &args[1];
    let script = match fs::read_to_string(path) {
        // Windows (CRLF) and old Mac (CR) line endings become `\n`, as CPython
        // reads source: in triple-quoted strings too
        Ok(content) => content.replace("\r\n", "\n").replace('\r', "\n"),
        Err(err) => {
            eprintln!("{program}: can't open file '{path}': {err}");
            process::exit(2);
        }
    };
    // sys.argv: the script and its arguments (kept for the whole run)
    let argv: &'static [&'static str] = Box::leak(
        args[1..]
            .iter()
            .map(|a| &*Box::leak(a.clone().into_boxed_str()))
            .collect::<Vec<&'static str>>()
            .into_boxed_slice(),
    );
    catch_ctrl_c();
    process::exit(run_script(&script, path, argv));
}

/// Runs a script; the process's exit status (0, `sys.exit(n)`'s, 1 after an
/// uncaught exception, 130 after Ctrl-C, as CPython).
fn run_script(script: &str, path: &str, argv: &'static [&'static str]) -> i32 {
    let mut out = Stdout;
    let mut hw = PcBridge::new(Input::stdin());
    // Objects created at runtime (strings, lists, ...) live here
    let mut heap = vec![0u8; 1024 * 1024];
    // One object table entry per 32 bytes of heap
    let mut heap_table = vec![micropython_rs::heap::HeapEntry::FREE; 32 * 1024];
    // `open()` and `os` work on a file system in RAM (gone when the script ends),
    // with as many files as the ESP32's flash partition holds
    let mut flash = vec![0u8; 30 * SLOT_SIZE as usize];
    let files = RefCell::new(FlatFs::mount(RamFlash::new(&mut flash)).expect("RAM file system"));
    // The source of imported `.py` modules (from the RAM file system)
    let mut module_memory = vec![0u8; 256 * 1024];
    // Parsed statements kept for loops and functions (see `with_stmt_cache`)
    let mut stmt_cache = vec![micropython_rs::StmtCache::EMPTY; 64];
    // As many functions as a script may have alive at once (the most there can be)
    let mut func_slots = vec![None; 255];
    let mut vm = Interpreter::with_hardware(&mut out, &mut hw)
        .with_heap(&mut heap)
        .with_heap_table(&mut heap_table)
        .with_files(&files)
        .with_module_memory(&mut module_memory)
        .with_stmt_cache(&mut stmt_cache)
        .with_func_slots(&mut func_slots)
        .with_frozen_modules(bridge::FROZEN)
        .with_sys(bridge::platform(), argv);
    vm.set_abort_flag(&ABORT);

    let Err(err) = vm.eval(script) else {
        return 0;
    };
    if let Some(status) = vm.exit_status(err, &mut Stderr) {
        return status;
    }
    // Like Python: the traceback goes to stderr
    vm.write_traceback(err, path, &mut Stderr);
    Stderr.write_str("\n");
    if err == Error::Interrupted {
        130
    } else {
        1
    }
}
