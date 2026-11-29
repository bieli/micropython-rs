//! micropython-rs on the ESP8266 (NodeMCU V3): a Rust library inside an
//! ESP8266_RTOS_SDK app (sdk/), which starts `rust_main` in a FreeRTOS task
//! and gives it the hardware through small C functions (sdk/main/main.c,
//! `sys` here). The REPL is `micropython-port`'s.
#![no_std]

mod board;
mod console;

use core::fmt::Write;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

/// The SDK side's functions (sdk/main/main.c).
pub mod sys {
    extern "C" {
        fn mp_write(data: *const u8, len: usize);
        fn mp_delay_ms(ms: u32);
        fn mp_ticks_us() -> i64;
        fn mp_restart() -> !;
        fn mp_free_heap() -> u32;
        fn mp_stack_low_water() -> u32;
        fn mp_cpu_mhz() -> u32;
        fn mp_led(on: i32);
    }

    pub fn write(data: &[u8]) {
        // SAFETY: the C side writes `len` bytes from `data` to UART0
        unsafe { mp_write(data.as_ptr(), data.len()) }
    }
    pub fn delay_ms(ms: u32) {
        // SAFETY: a FreeRTOS delay of the calling task
        unsafe { mp_delay_ms(ms) }
    }
    pub fn ticks_us() -> u64 {
        // SAFETY: reads the SDK's microsecond timer
        unsafe { mp_ticks_us() as u64 }
    }
    pub fn restart() -> ! {
        // SAFETY: esp_restart
        unsafe { mp_restart() }
    }
    pub fn free_heap() -> u32 {
        // SAFETY: a read of the SDK's heap statistics
        unsafe { mp_free_heap() }
    }
    pub fn stack_low_water() -> u32 {
        // SAFETY: FreeRTOS's high-water mark of the calling task
        unsafe { mp_stack_low_water() }
    }
    pub fn cpu_mhz() -> u32 {
        // SAFETY: a ROM function
        unsafe { mp_cpu_mhz() }
    }
    pub fn led(on: bool) {
        // SAFETY: GPIO2's level
        unsafe { mp_led(on as i32) }
    }
}

// ---- the REPL's memory -------------------------------------------------------
//
// The ESP8266 has 96 KB of data RAM (DRAM) and the IRAM left over from the
// code, 23 KB that takes only 32-bit accesses. The interpreter (15 KB) lives
// on its task's stack, which takes most of the DRAM: every Python call costs
// 4-6 KB of it. The object heap is in IRAM (sdk/main/main.c), these in DRAM.

/// The source text of the REPL's lines and of pasted or raw-REPL scripts.
const ARENA_SIZE: usize = 6 * 1024;
const MODULE_MEMORY_SIZE: usize = 4 * 1024;
const STMT_CACHE_SLOTS: usize = 8;
/// `def` functions and lambdas alive at once (200 bytes each).
const FUNC_SLOTS: usize = 32;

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
            frozen: &[],
        }
    }
}

/// The lowest stack address scripts may use (set by rust_main).
static STACK_FLOOR: AtomicUsize = AtomicUsize::new(0);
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
        write!(
            out,
            "chip=esp8266 level={} features= float={} mhz={}",
            level,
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
    let heap: &'static mut [u8] = if heap.is_null() {
        &mut []
    } else {
        // SAFETY: the SDK side allocated it for the interpreter alone, for good
        unsafe { core::slice::from_raw_parts_mut(heap, heap_bytes as usize) }
    };
    let mut out = Console;
    let mut hw = board::Board;
    micropython_port::run::<Esp8266Port, _, _, micropython_rs::flatfs::RamFlash<'static>>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        None,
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
