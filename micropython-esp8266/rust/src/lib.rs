//! micropython-rs on the ESP8266 (NodeMCU V3): a Rust library inside an
//! ESP8266_RTOS_SDK app (sdk/), which starts `rust_main` in a FreeRTOS task
//! and gives it the hardware through small C functions (sdk/main/main.c,
//! `sys` here). The REPL is `micropython-port`'s; `machine` and `time` are
//! micropython-esp32's frozen modules over `board`'s functions.
#![no_std]

mod bench;
mod board;
mod console;
mod storage;
pub mod sys;
#[cfg(feature = "wifi")]
mod wifi;

use core::fmt::Write;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

// ---- the REPL's memory -------------------------------------------------------
//
// The ESP8266 has 96 KB of data RAM (DRAM) and the IRAM left over from the
// code, 23 KB that takes only 32-bit accesses. The interpreter (15 KB) lives
// on its task's stack, which takes most of the DRAM: every Python call costs
// 4-6 KB of it. The object heap is in IRAM (sdk/main/main.c), these in DRAM.

/// The interpreter's stack and object heap, in bytes, for the SDK side
/// (sdk/main/main.c creates the task and allocates the heap in IRAM, as
/// much of it as the build leaves, up to this).
#[no_mangle]
pub static MPY_STACK_BYTES: u32 = mem::STACK;
#[no_mangle]
pub static MPY_HEAP_BYTES: u32 = 20 * 1024;

/// The regular build: four nested Python calls, `import machine` and files.
#[cfg(not(feature = "wifi"))]
mod mem {
    pub const STACK: u32 = 52 * 1024;
    /// The source text of the REPL's lines and of pasted or raw-REPL scripts.
    pub const ARENA: usize = 6 * 1024;
    pub const MODULES: usize = 4 * 1024;
    pub const STMT_CACHE_SLOTS: usize = 8;
    /// `def` functions and lambdas alive at once (116 bytes each): `import
    /// machine` and `import time` take 54.
    pub const FUNC_SLOTS: usize = 80;
}

/// The experimental Wi-Fi build: the radio and lwIP take about 31 KB of the
/// 96 KB of DRAM while starting (28 KB connected), so the interpreter gets
/// a 32 KB stack (top-level code; importing `machine` or `network` needs
/// about 33 KB, so they aren't built in) and small tables.
#[cfg(feature = "wifi")]
mod mem {
    pub const STACK: u32 = 32 * 1024;
    pub const ARENA: usize = 2 * 1024;
    pub const MODULES: usize = 1024;
    pub const STMT_CACHE_SLOTS: usize = 2;
    pub const FUNC_SLOTS: usize = 16;
}

const ARENA_SIZE: usize = mem::ARENA;
const MODULE_MEMORY_SIZE: usize = mem::MODULES;
const STMT_CACHE_SLOTS: usize = mem::STMT_CACHE_SLOTS;
const FUNC_SLOTS: usize = mem::FUNC_SLOTS;

static mut ARENA: [u8; ARENA_SIZE] = [0; ARENA_SIZE];
static mut MODULES: [u8; MODULE_MEMORY_SIZE] = [0; MODULE_MEMORY_SIZE];
static mut STMT_CACHE: [MaybeUninit<StmtCache<'static>>; STMT_CACHE_SLOTS] =
    [const { MaybeUninit::uninit() }; STMT_CACHE_SLOTS];
static mut FUNCS: [MaybeUninit<Option<FuncDef<'static>>>; FUNC_SLOTS] =
    [const { MaybeUninit::uninit() }; FUNC_SLOTS];

/// `heap`: the object heap (none: scripts get MemoryError for objects).
fn take_memory(heap: &'static mut [u8]) -> Memory {
    // SAFETY: rust_main calls this once, so these are the only references
    unsafe {
        Memory {
            arena: &mut *core::ptr::addr_of_mut!(ARENA),
            heap,
            modules: &mut *core::ptr::addr_of_mut!(MODULES),
            stmt_cache: &mut *core::ptr::addr_of_mut!(STMT_CACHE),
            func_slots: &mut *core::ptr::addr_of_mut!(FUNCS),
            frozen: board::FROZEN_MODULES,
        }
    }
}

/// The lowest stack address scripts may use (set by rust_main).
static STACK_FLOOR: AtomicUsize = AtomicUsize::new(0);
/// The interpreter's stack in bytes (set by rust_main; `lscpu()`).
static STACK_SIZE: AtomicUsize = AtomicUsize::new(0);

pub fn stack_size() -> usize {
    STACK_SIZE.load(Ordering::Relaxed)
}
/// Stack kept free below the floor: the interpreter checks the stack when
/// a call starts, and a call path to the next check takes up to 9 KB (4 KB
/// was measured not to be enough: 228 bytes were left). Interrupts have a
/// stack of their own.
const STACK_MARGIN: usize = 8 * 1024;

struct Esp8266Port;

impl Port for Esp8266Port {
    const NAME: &'static str = "ESP8266 (NodeMCU)";
    const VERSION: &'static str = VERSION;
    const COMMIT: &'static str = COMMIT;

    fn build_options(out: &mut dyn core::fmt::Write) -> core::fmt::Result {
        let level = if cfg!(feature = "minimal") {
            "minimal"
        } else if cfg!(feature = "medium") {
            "medium"
        } else {
            "full"
        };
        let float = if cfg!(feature = "float32") { 32 } else { 64 };
        let features = if cfg!(feature = "wifi") { "wifi" } else { "" };
        write!(
            out,
            "chip=esp8266 level={} features={} float={} mhz={}",
            level,
            features,
            float,
            sys::cpu_mhz()
        )
    }

    fn read_byte() -> Option<u8> {
        console::read_byte()
    }

    /// Waits a tick at a time (the CPU goes to the other tasks meanwhile).
    fn wait_byte() -> u8 {
        loop {
            if let Some(b) = console::read_byte() {
                return b;
            }
            sys::delay_ms(10);
        }
    }

    fn discard_through(byte: u8) {
        console::discard_through(byte)
    }

    fn console_write(s: &str) {
        sys::write(s.as_bytes())
    }

    fn stack_floor() -> usize {
        STACK_FLOOR.load(Ordering::Relaxed)
    }
}

/// Script output and the REPL's prompts, with `\r\n` line ends.
struct Console;

impl Output for Console {
    fn write_str(&mut self, s: &str) {
        let mut rest = s.as_bytes();
        while let Some(i) = rest.iter().position(|&b| b == b'\n') {
            sys::write(&rest[..i]);
            sys::write(b"\r\n");
            rest = &rest[i + 1..];
        }
        sys::write(rest);
    }
}

static BOOT_SCRIPT: BootScript = BootScript {
    source: include_str!("../../scripts/boot.py"),
    name: "scripts/boot.py",
};

/// The interpreter's task (sdk/main/main.c): `stack_bytes` is its stack,
/// `heap` the object heap's `heap_bytes` (null: none).
#[no_mangle]
pub extern "C" fn rust_main(stack_bytes: u32, heap: *mut u8, heap_bytes: u32) -> ! {
    // The stack's top is about here; the interpreter may go down to its
    // bottom less the margin
    let here = 0u32;
    let top = core::ptr::addr_of!(here) as usize;
    STACK_FLOOR.store(top - stack_bytes as usize + STACK_MARGIN, Ordering::Relaxed);
    STACK_SIZE.store(stack_bytes as usize, Ordering::Relaxed);
    let heap: &'static mut [u8] = if heap.is_null() {
        &mut []
    } else {
        // SAFETY: the SDK side allocated it for the interpreter alone, for good
        unsafe { core::slice::from_raw_parts_mut(heap, heap_bytes as usize) }
    };
    let mut out = Console;
    let mut hw = board::Board::new();
    // main.py and other files, in the flash's `vfs` partition
    let files = storage::mount().map(core::cell::RefCell::new);
    micropython_port::run::<Esp8266Port, _, _, _>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        files.as_ref(),
        take_memory(heap),
        None,
    )
}

struct Raw;

impl Write for Raw {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        sys::write(s.as_bytes());
        Ok(())
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = write!(Raw, "\r\n*** panic: {}\r\n*** restarting\r\n", info);
    sys::delay_ms(100);
    sys::restart()
}
