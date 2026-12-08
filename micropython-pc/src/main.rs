//! `mpy-cli`: micropython-rs on a PC (Linux, macOS, Windows).
//!
//! ```text
//! mpy-cli [options] script.py [args...]   run a script (sys.argv = [script.py, args...])
//! mpy-cli [options]                       the REPL (also: --repl)
//!   --root DIR   the scripts' files are DIR's (default: the current folder)
//!   --ram        ... a board's flat file system in RAM, gone at the end
//!   --heap MB    the heap for objects (default 64)
//!   --no-window  no window for the TTGO's screen and inputs: a script ends
//!                when it ends (in a pipe, in tests)
//! ```
//!
//! Scripts get the boards' interpreter with `time` (the PC's clock),
//! `input()`, `sys.argv`, `sys.platform` and `sys.exit(code)`; Ctrl-C raises
//! `KeyboardInterrupt`. `open()`, `os` and `import` work on a folder's files
//! (`dirfs`), with the boards' names: no subfolders. A PC's limits (the
//! `host` level: 1000 nested calls; `memory`). The TTGO T-Display's
//! `display` and `buttons` show in a window (`ttgo`, `window`), with
//! controls for its simulated analog inputs (`analog`), and
//! `network`'s scan uses the PC's Wi-Fi card (`wifi`), so the board's apps
//! run unchanged; `machine`'s `Pin`, `I2C`, `SPI` and `UART` drive the PC's
//! own GPIO lines, buses and serial ports (`devices`: a Raspberry Pi's
//! header).

mod analog;
mod bridge;
mod devices;
mod dirfs;
mod memory;
mod net;
mod repl;
mod tls;
mod ttgo;
mod wifi;
#[cfg(feature = "gui")]
mod window;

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
        "usage: {program} [--root DIR | --ram] [--heap MB] [--no-window] [script.py [args...]]\n\
         \x20 no script (or --repl): the REPL\n\
         \x20 --root DIR  the scripts' files: DIR's (default: the current folder)\n\
         \x20 --ram       the scripts' files: in RAM, gone at the end (as a board's)\n\
         \x20 --heap MB   memory for objects (default {})\n\
         \x20 --no-window no window for the TTGO's screen and inputs: a script\n\
         \x20             ends when it ends, its picture unseen",
        memory::DEFAULT_HEAP_MB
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
    // Deep recursion needs a deep native stack (see `memory`), and the
    // window the program's first thread
    #[cfg(feature = "gui")]
    window::install();
    let python = memory::on_big_stack(run);
    #[cfg(feature = "gui")]
    window::serve(&python);
    if python.join().is_err() {
        process::exit(101);
    }
}

fn run() {
    let args: Vec<String> = env::args().collect();
    let program = args.first().map_or("mpy-cli", String::as_str);
    // Options, then the script and its arguments
    let mut files = Files::Folder(PathBuf::from("."));
    let mut repl = false;
    let mut heap_mb = memory::DEFAULT_HEAP_MB;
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
            "--heap" => {
                match args.get(i + 1).and_then(|mb| mb.parse().ok()) {
                    Some(mb @ 1..=65536) => heap_mb = mb,
                    _ => usage(program),
                }
                i += 2;
            }
            "--no-window" => {
                // Before the script runs, so before it can ask for the window
                #[cfg(feature = "gui")]
                window::turn_off();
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
    let memory = memory::Memory::new(heap_mb);
    if i == args.len() {
        catch_ctrl_c();
        repl::main(files, memory);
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
    // The interpreter keeps the script's text (it lives as long as the program)
    let script: &'static str = Box::leak(script.into_boxed_str());
    #[cfg(feature = "gui")]
    window::set_title(format!("mpy-cli: {path}"));
    let status = run_script(script, path, argv, files, memory);
    // The screen's last picture stays up until its window is closed
    #[cfg(feature = "gui")]
    window::finished(status);
    process::exit(status);
}

/// Runs a script; the process's exit status (0, `sys.exit(n)`'s, 1 after an
/// uncaught exception, 130 after Ctrl-C, as CPython).
fn run_script(
    script: &'static str,
    path: &str,
    argv: &'static [&'static str],
    files: &'static RefCell<dyn FileSystem>,
    mut memory: memory::Memory,
) -> i32 {
    let out: &'static mut Stdout = Box::leak(Box::new(Stdout));
    let hw: &'static mut PcBridge = Box::leak(Box::new(PcBridge::new(Input::stdin())));
    // SAFETY: the only interpreter they're lent to
    let parts = unsafe { memory.parts() };
    let mut vm = Interpreter::with_hardware(out, hw)
        .with_heap(parts.heap)
        .with_heap_table(parts.table)
        .with_files(files)
        .with_module_memory(parts.modules)
        .with_stmt_cache(parts.cache)
        .with_func_slots(parts.funcs)
        .with_frozen_modules(bridge::FROZEN)
        .with_sys(bridge::platform(), argv);
    vm.set_abort_flag(&ABORT);
    // sys.stdin: the same bytes as input()
    vm.set_console_input(bridge::console_read);
    vm.set_console_end(bridge::console_ended);
    vm.set_stack_floor(memory::stack_floor());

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
