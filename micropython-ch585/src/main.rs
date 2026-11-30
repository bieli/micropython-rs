//! EXPERIMENTAL micropython-rs firmware for the WCH CH585 (QingKe V3C
//! RISC-V, RV32IMBC, up to 78 MHz; 448 KB CodeFlash, 128 KB SRAM; BLE 5.4,
//! USB full and high speed, NFC). Written from the datasheet (CH585DS1 V1.6)
//! and WCH's EVT SDK (github.com/openwch/ch585, Apache-2.0) WITHOUT A
//! BOARD: it builds and links; nothing here has run on a chip yet.
//!
//! The REPL is `micropython-port`'s; this file gives it the console
//! (`uart`: UART1, PA9 TX / PA8 RX, 115200, through a USB-serial adapter),
//! the stack and the memory. `startup.rs` is the reset code and the vector
//! table, `clock.rs` the 62.4 MHz clock's time base (SysTick).
//!
//! A panic or a fault (an exception: mcause, mepc, mtval) is kept in RAM
//! over a software reset and shown at the next boot and in lscpu.
#![no_std]
#![no_main]

mod bench;
mod board;
mod clock;
mod gpio;
mod startup;
mod uart;

use core::mem::MaybeUninit;

use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

// ---- the REPL's memory -----------------------------------------------------
//
// 128 KB of SRAM: these statics take about 60 KB, the stack (above them, up
// to the top of RAM) the rest. A RISC-V build of the interpreter needs
// about 43 KB of stack for a top-level statement and 6-7 KB per call (the
// ESP32-C3's figures): `memory/link.x` refuses to link with less than 32 KB.

const ARENA_SIZE: usize = 16 * 1024;
const HEAP_SIZE: usize = 24 * 1024;
const MODULE_MEMORY_SIZE: usize = 8 * 1024;
const STMT_CACHE_SLOTS: usize = 8;
const FUNC_SLOTS: usize = 64;

static mut ARENA: [u8; ARENA_SIZE] = [0; ARENA_SIZE];
static mut HEAP: [u8; HEAP_SIZE] = [0; HEAP_SIZE];
static mut MODULES: [u8; MODULE_MEMORY_SIZE] = [0; MODULE_MEMORY_SIZE];
static mut STMT_CACHE: [MaybeUninit<StmtCache<'static>>; STMT_CACHE_SLOTS] =
    [const { MaybeUninit::uninit() }; STMT_CACHE_SLOTS];
static mut FUNCS: [MaybeUninit<Option<FuncDef<'static>>>; FUNC_SLOTS] =
    [const { MaybeUninit::uninit() }; FUNC_SLOTS];

/// The memory for the REPL's sessions (called once, from `main`).
fn take_memory() -> Memory {
    // SAFETY: `main` calls this once, so these are the only references to
    // the statics
    unsafe {
        Memory {
            arena: &mut *core::ptr::addr_of_mut!(ARENA),
            heap: &mut *core::ptr::addr_of_mut!(HEAP),
            modules: &mut *core::ptr::addr_of_mut!(MODULES),
            stmt_cache: &mut *core::ptr::addr_of_mut!(STMT_CACHE),
            func_slots: &mut *core::ptr::addr_of_mut!(FUNCS),
            frozen: board::FROZEN_MODULES,
        }
    }
}

// ---- the stack ---------------------------------------------------------------

extern "C" {
    // From memory/link.x: the statics end at `__euninit`, the stack grows
    // down from `_stack_top` (the top of RAM) towards them
    static __euninit: u8;
    static _stack_top: u8;
}

/// The lowest stack address: the end of the statics.
fn stack_bottom() -> usize {
    // Only the symbol's address is taken (it's never read)
    core::ptr::addr_of!(__euninit) as usize
}

/// The main stack's size in bytes.
pub fn stack_size() -> usize {
    core::ptr::addr_of!(_stack_top) as usize - stack_bottom()
}

/// Stack kept free below the interpreter's lowest check, for the code it
/// calls (formatting) and for the interrupts. The core has no stack limit
/// and this port no PMP guard: this margin is all there is.
const STACK_MARGIN: usize = 8 * 1024;

// ---- the crash record ----------------------------------------------------------

const CRASH_MAGIC: u32 = 0xC0DE_DEAD;

#[repr(C)]
struct Crash {
    magic: u32,
    len: u32,
    text: [u8; 240],
}

/// In RAM the startup code doesn't clear. (Whether the chip's BootLoader,
/// which runs at every reset, leaves it alone is unknown: a record it
/// overwrites fails the magic check.)
#[link_section = ".uninit.CRASH"]
static mut CRASH: MaybeUninit<Crash> = MaybeUninit::uninit();

/// The last crash's message, copied out of the record at boot.
static mut LAST_CRASH: ([u8; 240], usize) = ([0; 240], 0);

struct CrashWriter;

impl core::fmt::Write for CrashWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // SAFETY: only the panic and fault handlers write the record, then reset
        let c = unsafe { &mut *(*core::ptr::addr_of_mut!(CRASH)).as_mut_ptr() };
        for &b in s.as_bytes() {
            if (c.len as usize) < c.text.len() {
                c.text[c.len as usize] = b;
                c.len += 1;
            }
        }
        Ok(())
    }
}

/// Records a crash's message, prints it (the console is a plain UART, so
/// it can), then resets.
fn crash(args: core::fmt::Arguments<'_>) -> ! {
    // SAFETY: interrupts off; the record is plain words and bytes
    unsafe {
        core::arch::asm!("csrci mstatus, 8");
        let c = (*core::ptr::addr_of_mut!(CRASH)).as_mut_ptr();
        (*c).len = 0;
        (*c).magic = CRASH_MAGIC;
    }
    let _ = core::fmt::Write::write_fmt(&mut CrashWriter, args);
    uart::write_raw("\r\n*** crash: ");
    // SAFETY: the record was just written
    let c = unsafe { &*(*core::ptr::addr_of!(CRASH)).as_ptr() };
    if let Ok(text) = core::str::from_utf8(&c.text[..c.len as usize]) {
        uart::write_raw(text);
    }
    uart::write_raw("\r\n");
    uart::flush(20);
    board::software_reset(board::KEEP_CRASH)
}

/// The last crash's message, once (the record is cleared).
fn take_crash() -> Option<&'static str> {
    // SAFETY: read as words and bytes (any value is valid); a garbage record
    // after a power-on fails the magic or the length check. LAST_CRASH is
    // written here once, at boot, before anything reads it
    unsafe {
        let c = &mut *(*core::ptr::addr_of_mut!(CRASH)).as_mut_ptr();
        if core::ptr::read_volatile(&c.magic) != CRASH_MAGIC || c.len as usize > c.text.len() {
            return None;
        }
        c.magic = 0;
        let (buf, len) = &mut *core::ptr::addr_of_mut!(LAST_CRASH);
        let n = c.len as usize;
        buf[..n].copy_from_slice(&c.text[..n]);
        *len = n;
        core::str::from_utf8(&buf[..n]).ok()
    }
}

/// The last crash's message (lscpu "Last crash").
pub fn last_crash_text() -> Option<&'static str> {
    // SAFETY: written once at boot, before anything reads it
    let (buf, len) = unsafe { &*core::ptr::addr_of!(LAST_CRASH) };
    if *len == 0 {
        None
    } else {
        core::str::from_utf8(&buf[..*len]).ok()
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    crash(format_args!("panic: {}", info))
}

/// Exceptions and NMI (startup.rs `ch585_trap_fault`, on a fresh stack).
#[no_mangle]
extern "C" fn ch585_fault(mcause: u32, mepc: u32, mtval: u32, sp: u32) -> ! {
    let kind = match mcause & 0x7FFF_FFFF {
        _ if mcause & 0x8000_0000 != 0 => "NMI or unexpected interrupt",
        0 => "instruction address misaligned",
        1 => "instruction access fault",
        2 => "illegal instruction",
        3 => "breakpoint",
        4 => "load address misaligned",
        5 => "load access fault",
        6 => "store address misaligned",
        7 => "store access fault",
        8 | 11 => "ecall",
        _ => "exception",
    };
    let overflow = (sp as usize) < stack_bottom();
    crash(format_args!(
        "{} at pc {:#010x} (mcause {:#x}, mtval {:#010x}, sp {:#010x}{})",
        kind,
        mepc,
        mcause,
        mtval,
        sp,
        if overflow { ": stack overflow" } else { "" }
    ))
}

// ---- the board's side of the REPL -------------------------------------------

struct Ch585Port;

impl Port for Ch585Port {
    const NAME: &'static str = "CH585 (EXPERIMENTAL)";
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
            "chip=ch585 level={} features= float={} mhz={}",
            level,
            float,
            clock::CPU_HZ / 1_000_000
        )
    }

    fn read_byte() -> Option<u8> {
        uart::read_byte()
    }

    fn discard_through(byte: u8) {
        uart::discard_through(byte)
    }

    fn console_write(s: &str) {
        uart::write_raw(s)
    }

    fn stack_floor() -> usize {
        stack_bottom() + STACK_MARGIN
    }
}

/// Script output and the REPL's prompts: on the console, with `\r\n`.
struct Console;

impl Output for Console {
    fn write_str(&mut self, s: &str) {
        uart::write_crlf(s)
    }
}

static BOOT_SCRIPT: BootScript = BootScript {
    source: include_str!("../scripts/boot.py"),
    name: "scripts/boot.py",
};

/// From startup.rs `_reset`: the clock at 62.4 MHz, `.data` and `.bss`
/// ready, interrupts off.
#[no_mangle]
extern "C" fn main() -> ! {
    clock::init();
    uart::init();
    // SAFETY: the two interrupts' handlers and data are ready: on
    unsafe { core::arch::asm!("csrsi mstatus, 8") };

    let mut out = Console;
    if let Some(msg) = take_crash() {
        out.write_str("\n*** the last reset was a crash: ");
        out.write_str(msg);
        out.write_str("\n");
    }
    let mut hw = board::Board::new();
    micropython_port::run::<Ch585Port, _, _, micropython_rs::flatfs::RamFlash<'static>>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        None,
        take_memory(),
        None,
    )
}
