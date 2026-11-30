//! EXPERIMENTAL micropython-rs firmware for the Seeed XIAO RP2350 (Raspberry
//! Pi RP2350A: two Arm Cortex-M33 with FPU at 150 MHz, 520 KB SRAM, 2 MB of
//! QSPI flash on the board). Built on rp235x-hal (clocks, USB, the boot ROM's
//! image block and reboot) and rp235x-pac, from micropython-rp2040, WITHOUT
//! A BOARD: it builds and links, and its `uart-console` build runs in an
//! emulator (tools/emulate.py); nothing here has run on a chip yet.
//!
//! The REPL is `micropython-port`'s; this file gives it the console (`usb`:
//! the chip's USB as a CDC-ACM port, or `uart` on D6/D7 with the
//! `uart-console` feature), the stack and the memory. One core runs.
//!
//! A panic or a fault is kept in RAM over the reset (.uninit) and shown at
//! the next boot and in lscpu ("Last crash").
#![no_std]
#![no_main]

mod bench;
mod board;
mod clock;
mod console;
mod gpio;
#[cfg(feature = "uart-console")]
mod uart;
#[cfg(not(feature = "uart-console"))]
mod usb;

use core::mem::MaybeUninit;

use cortex_m_rt::{entry, exception, ExceptionFrame};
use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};
use rp235x_hal as hal;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

/// The boot ROM's IMAGE_DEF: a secure Arm executable (rp235x-hal's block).
#[link_section = ".start_block"]
#[used]
pub static IMAGE_DEF: hal::block::ImageDef = hal::block::ImageDef::secure_exe();

/// The XIAO RP2350's crystal and the system clock rp235x-hal sets from it.
const XOSC_HZ: u32 = 12_000_000;
pub const CPU_HZ: u32 = 150_000_000;

/// Restarts into the boot ROM's BOOTSEL: its USB drive and picotool (as
/// the 1200-baud touch does in usb.rs).
pub fn enter_bootloader() -> ! {
    hal::reboot::reboot(
        hal::reboot::RebootKind::BootSel {
            picoboot_disabled: false,
            msd_disabled: false,
        },
        hal::reboot::RebootArch::Normal,
    )
}

// ---- the REPL's memory -----------------------------------------------------
//
// 512 KB of striped RAM (SRAM0-7; SRAM8/9 unused): these statics take
// about 230 KB, the stack (above them, up to the top of RAM) the rest.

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
    console::write_raw("\r\n*** crash: ");
    // SAFETY: the record was just written
    let c = unsafe { &*(*core::ptr::addr_of!(CRASH)).as_ptr() };
    if let Ok(text) = core::str::from_utf8(&c.text[..c.len as usize]) {
        console::write_raw(text);
    }
    console::write_raw("\r\n");
    console::flush(20);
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

struct Rp2350Port;

impl Port for Rp2350Port {
    const NAME: &'static str = "RP2350 (XIAO RP2350, EXPERIMENTAL)";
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
            "chip=rp2350 level={} features={} float={} mhz={}",
            level,
            if cfg!(feature = "uart-console") {
                "uart-console"
            } else {
                ""
            },
            float,
            CPU_HZ / 1_000_000
        )
    }

    fn read_byte() -> Option<u8> {
        console::read_byte()
    }

    /// Sleeps (WFI) between the console's interrupts.
    fn wait_byte() -> u8 {
        loop {
            if let Some(b) = console::read_byte() {
                return b;
            }
            cortex_m::asm::wfi();
        }
    }

    fn discard_through(byte: u8) {
        console::discard_through(byte)
    }

    fn console_write(s: &str) {
        console::write_raw(s)
    }

    fn stack_floor() -> usize {
        stack_bottom() + STACK_MARGIN
    }
}

struct Console;

impl Output for Console {
    fn write_str(&mut self, s: &str) {
        console::write_crlf(s)
    }
}

static BOOT_SCRIPT: BootScript = BootScript {
    source: include_str!("../scripts/boot.py"),
    name: "scripts/boot.py",
};

#[entry]
fn main() -> ! {
    stack_guard();
    let mut pac = hal::pac::Peripherals::take().unwrap();
    let mut watchdog = hal::Watchdog::new(pac.WATCHDOG);
    let clocks = match hal::clocks::init_clocks_and_plls(
        XOSC_HZ,
        pac.XOSC,
        pac.CLOCKS,
        pac.PLL_SYS,
        pac.PLL_USB,
        &mut pac.RESETS,
        &mut watchdog,
    ) {
        Ok(c) => c,
        Err(_) => crash(format_args!("clocks: the crystal or a PLL didn't start")),
    };
    // IO_BANK0, PADS_BANK0 and TIMER0 out of reset (the pins are ours,
    // through the PAC: gpio.rs)
    pac.RESETS.reset().modify(|_, w| {
        w.io_bank0()
            .clear_bit()
            .pads_bank0()
            .clear_bit()
            .timer0()
            .clear_bit()
    });
    while {
        let d = pac.RESETS.reset_done().read();
        d.io_bank0().bit_is_clear() || d.pads_bank0().bit_is_clear() || d.timer0().bit_is_clear()
    } {}
    board::led(false);
    #[cfg(feature = "uart-console")]
    {
        let _ = (pac.USB, pac.USB_DPRAM, clocks.usb_clock);
        uart::init(&mut pac.RESETS);
    }
    #[cfg(not(feature = "uart-console"))]
    usb::init(pac.USB, pac.USB_DPRAM, clocks.usb_clock, &mut pac.RESETS);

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
    micropython_port::run::<Rp2350Port, _, _, micropython_rs::flatfs::RamFlash<'static>>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        None,
        take_memory(),
        None,
    )
}
