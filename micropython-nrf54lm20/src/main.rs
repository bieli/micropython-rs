//! EXPERIMENTAL micropython-rs firmware for the Seeed XIAO nRF54LM20A
//! (Nordic nRF54LM20A: Arm Cortex-M33 with FPU up to 128 MHz, 2036 KB RRAM,
//! 511 KB SRAM, BLE 6, USB HS, NFC). On Embassy's nrf-pac (from Nordic's
//! SVD) and Zephyr's xiao_nrf54lm20a board files, WITHOUT A BOARD: it builds,
//! links and runs in an emulator (tools/emulate.py); nothing here has run on
//! a chip yet.
//!
//! The REPL is `micropython-port`'s; this file gives it the console
//! (`uart`: UARTE20, which the board's SAMD11 bridges to USB), the stack
//! and the memory. The image starts at 0 in the secure state (no TF-M).
//!
//! A panic or a fault is kept in RAM over the reset (.uninit) and shown at
//! the next boot and in lscpu ("Last crash").
#![no_std]
#![no_main]

mod bench;
mod board;
mod clock;
mod gpio;
mod uart;

use core::mem::MaybeUninit;

use cortex_m_rt::{entry, exception, ExceptionFrame};
use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

/// The CPU clock: OSCILLATORS.PLL.CURRENTFREQ (128 or 64 MHz).
pub fn cpu_hz() -> u32 {
    match nrf_pac::OSCILLATORS_S
        .pll()
        .currentfreq()
        .read()
        .currentfreq()
    {
        nrf_pac::oscillators::vals::Currentfreq::Ck64m => 64_000_000,
        _ => 128_000_000,
    }
}

// ---- the REPL's memory -----------------------------------------------------
//
// 511 KB of SRAM: these statics take about 230 KB, the stack (above them,
// up to the top of RAM) the rest.

const ARENA_SIZE: usize = 32 * 1024;
const HEAP_SIZE: usize = 128 * 1024;
const MODULE_MEMORY_SIZE: usize = 32 * 1024;
const STMT_CACHE_SLOTS: usize = 16;
const FUNC_SLOTS: usize = 128;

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
    // From cortex-m-rt's link.x: the statics end at `__euninit`, the stack
    // grows down from `_stack_start` (the top of RAM) towards them
    static __euninit: u8;
    static _stack_start: u8;
}

fn stack_bottom() -> usize {
    // Only the symbol's address is taken (it's never read)
    core::ptr::addr_of!(__euninit) as usize
}

pub fn stack_size() -> usize {
    core::ptr::addr_of!(_stack_start) as usize - stack_bottom()
}

/// Stack kept free below the interpreter's lowest check, for the code it
/// calls and for interrupts.
const STACK_MARGIN: usize = 8 * 1024;
/// The fault handler's room below MSPLIM's limit (it runs on the same
/// stack).
const GUARD_GAP: usize = 512;

/// A stack overflow faults instead of overwriting the statics: the
/// Cortex-M33's stack limit register (MSPLIM) a little above them; a push
/// below it is a UsageFault (STKOF), escalated to HardFault.
fn stack_guard() {
    let limit = (stack_bottom() + GUARD_GAP + 7) & !7;
    // SAFETY: MSPLIM below the current stack pointer (the stack is far from
    // full at boot)
    unsafe { core::arch::asm!("msr MSPLIM, {}", in(reg) limit) };
}

// ---- the crash record ----------------------------------------------------------

const CRASH_MAGIC: u32 = 0xC0DE_DEAD;

#[repr(C)]
struct Crash {
    magic: u32,
    len: u32,
    text: [u8; 240],
}

#[link_section = ".uninit.CRASH"]
static mut CRASH: MaybeUninit<Crash> = MaybeUninit::uninit();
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

/// Records a crash's message, prints it (a plain UART can), then resets.
fn crash(args: core::fmt::Arguments<'_>) -> ! {
    cortex_m::interrupt::disable();
    // SAFETY: the record is plain words and bytes; nothing else runs now
    unsafe {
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
    cortex_m::peripheral::SCB::sys_reset()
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

#[exception]
unsafe fn HardFault(frame: &ExceptionFrame) -> ! {
    // SCB.CFSR (UFSR bit 20: STKOF, the stack limit), HFSR, BFAR
    let (cfsr, hfsr, bfar) = (
        core::ptr::read_volatile(0xE000_ED28 as *const u32),
        core::ptr::read_volatile(0xE000_ED2C as *const u32),
        core::ptr::read_volatile(0xE000_ED38 as *const u32),
    );
    let kind = if cfsr & 1 << 20 != 0 {
        "stack overflow (MSPLIM)"
    } else if cfsr & 0xFF != 0 {
        "memory fault"
    } else if cfsr & 0xFF00 != 0 {
        "bus fault"
    } else if cfsr & 0xFFFF_0000 != 0 {
        "usage fault"
    } else {
        "fault"
    };
    crash(format_args!(
        "{} at pc {:#010x} (CFSR {:#010x}, HFSR {:#010x}, BFAR {:#010x})",
        kind,
        frame.pc(),
        cfsr,
        hfsr,
        bfar
    ))
}

// ---- the board's side of the REPL -------------------------------------------

struct Nrf54Port;

impl Port for Nrf54Port {
    const NAME: &'static str = "nRF54LM20A (XIAO nRF54LM20A, EXPERIMENTAL)";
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
            "chip=nrf54lm20a level={} features= float={} mhz={}",
            level,
            float,
            cpu_hz() / 1_000_000
        )
    }

    fn read_byte() -> Option<u8> {
        uart::read_byte()
    }

    /// Sleeps (WFI) between the console's and the timer's interrupts.
    fn wait_byte() -> u8 {
        loop {
            if let Some(b) = uart::read_byte() {
                return b;
            }
            cortex_m::asm::wfi();
        }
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

#[entry]
fn main() -> ! {
    stack_guard();
    clock::init();
    uart::init();
    board::led(false);
    // SAFETY: the handlers and their data are ready
    unsafe { cortex_m::interrupt::enable() };

    let mut out = Console;
    let crashed = match take_crash() {
        Some(msg) => {
            out.write_str("\n*** the last reset was a crash: ");
            out.write_str(msg);
            out.write_str("\n");
            true
        }
        None => false,
    };
    let mut hw = board::Board::new(crashed);
    micropython_port::run::<Nrf54Port, _, _, micropython_rs::flatfs::RamFlash<'static>>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        None,
        take_memory(),
        None,
    )
}
