//! `mpy-cli`: micropython-rs on a PC (Linux, macOS, Windows).
//!
//! ```text
//! mpy-cli [options] script.py [args...]   run a script (sys.argv = [script.py, args...])
//! mpy-cli [options]                       the REPL (also: --repl)
//!   --root DIR   the scripts' files are DIR's (default: the current folder)
//!   --ram        ... a board's flat file system in RAM, gone at the end
//! ```
//!
//! Scripts get the boards' interpreter with `time` (the PC's clock),
//! `input()`, `sys.argv`, `sys.platform` and `sys.exit(code)`; Ctrl-C raises
//! `KeyboardInterrupt`. `open()`, `os` and `import` work on a folder's files
//! (`dirfs`), with the boards' names: no subfolders.

mod bridge;
mod dirfs;
mod repl;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::{env, fs, process};

use bridge::{Input, PcBridge, Stderr, Stdout, ABORT};
use micropython_rs::flatfs::{FlatFs, RamFlash, SLOT_SIZE};
use micropython_rs::{Error, FileSystem, Interpreter, Output};

/// While a script runs, Ctrl-C stops it; at the REPL's prompt the REPL
/// sees it (as a byte in a raw terminal), and in a normal terminal it does
/// what the REPL's Ctrl-C does: nothing more than a new prompt.
pub fn catch_ctrl_c() {
    let _ = ctrlc::set_handler(|| ABORT.store(true, Ordering::Relaxed));
}

fn usage(program: &str) -> ! {
    eprintln!(
        "usage: {program} [--root DIR | --ram] [script.py [args...]]\n\
         \x20 no script (or --repl): the REPL\n\
         \x20 --root DIR  the scripts' files: DIR's (default: the current folder)\n\
         \x20 --ram       the scripts' files: in RAM, gone at the end (as a board's)"
    );
    process::exit(2);
}

/// Where `open()`, `os` and `import` find files.
enum Files {
    Folder(PathBuf),
    Ram,
}

/// The file system, for the whole run.
fn mount(files: &Files, program: &str) -> &'static RefCell<dyn FileSystem> {
    match files {
        Files::Folder(root) => match dirfs::DirFs::new(root.clone()) {
            Ok(fs) => Box::leak(Box::new(RefCell::new(fs))),
            Err(err) => {
                eprintln!("{program}: --root {}: {err}", root.display());
                process::exit(2);
            }
        },
        Files::Ram => {
            // As many files as the ESP32's flash partition holds
            let flash = Box::leak(vec![0u8; 30 * SLOT_SIZE as usize].into_boxed_slice());
            let fs = FlatFs::mount(RamFlash::new(flash)).expect("RAM file system");
            Box::leak(Box::new(RefCell::new(fs)))
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let program = args.first().map_or("mpy-cli", String::as_str);
    // Options, then the script and its arguments
    let mut files = Files::Folder(PathBuf::from("."));
    let mut repl = false;
    let mut i = 1;
    while let Some(arg) = args.get(i) {
        match arg.as_str() {
            "--root" => {
                let Some(dir) = args.get(i + 1) else {
                    usage(program);
                };
                files = Files::Folder(PathBuf::from(dir));
                i += 2;
            }
            "--ram" => {
                files = Files::Ram;
                i += 1;
            }
            "--repl" => {
                repl = true;
                i += 1;
            }
            "-h" | "--help" => usage(program),
            _ if arg.starts_with("--") => usage(program),
            _ => break,
        }
    }
    let files = mount(&files, program);
    if i == args.len() {
        catch_ctrl_c();
        repl::main(files);
    }
    if repl {
        usage(program);
    }
    let path = &args[i];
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
        args[i..]
            .iter()
            .map(|a| &*Box::leak(a.clone().into_boxed_str()))
            .collect::<Vec<&'static str>>()
            .into_boxed_slice(),
    );
    catch_ctrl_c();
    process::exit(run_script(&script, path, argv, files));
}

/// Runs a script; the process's exit status (0, `sys.exit(n)`'s, 1 after an
/// uncaught exception, 130 after Ctrl-C, as CPython).
fn run_script(
    script: &str,
    path: &str,
    argv: &'static [&'static str],
    files: &'static RefCell<dyn FileSystem>,
) -> i32 {
    let mut out = Stdout;
    let mut hw = PcBridge::new(Input::stdin());
    // Objects created at runtime (strings, lists, ...) live here
    let mut heap = vec![0u8; 1024 * 1024];
    // One object table entry per 32 bytes of heap
    let mut heap_table = vec![micropython_rs::heap::HeapEntry::FREE; 32 * 1024];
    // The source of imported `.py` modules (from the file system)
    let mut module_memory = vec![0u8; 256 * 1024];
    // Parsed statements kept for loops and functions (see `with_stmt_cache`)
    let mut stmt_cache = vec![micropython_rs::StmtCache::EMPTY; 64];
    // As many functions as a script may have alive at once (the most there can be)
    let mut func_slots = vec![None; 255];
    let mut vm = Interpreter::with_hardware(&mut out, &mut hw)
        .with_heap(&mut heap)
        .with_heap_table(&mut heap_table)
        .with_files(files)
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
