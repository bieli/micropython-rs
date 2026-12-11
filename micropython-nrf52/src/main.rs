//! micropython-rs firmware for nRF52840 boards with the Adafruit UF2
//! bootloader: the nice!nano v2 and its SuperMini clones (Nordic nRF52840,
//! Arm Cortex-M4F at 64 MHz, 1 MB flash, 256 KB RAM). The REPL is
//! `micropython-port`'s; this file gives it the console (`usb`: the chip's
//! own USB), the stack and the memory.
//!
//! Flashed by copying a UF2 file to the bootloader's USB drive (`make
//! flash`); see memory/memory.x for the flash layout. No debug probe: a
//! panic or a fault is kept in RAM over the reset and printed at the next
//! boot.
#![no_std]
#![no_main]

mod bench;
mod ble;
mod board;
mod clock;
mod diag;
mod gpio;
mod storage;
mod uart;
mod usb;

use core::mem::MaybeUninit;

use cortex_m_rt::{entry, exception, ExceptionFrame};
use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};
use nrf52840_pac as pac;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

/// Where this firmware's vector table is (memory/memory.x: FLASH).
const APP_START: u32 = 0x0002_6000;
pub const CPU_HZ: u32 = 64_000_000;

// ---- the REPL's memory -----------------------------------------------------
//
// 256 KB of RAM: these statics take about 140 KB, the stack (above them, up
// to the top of RAM) the rest.

const ARENA_SIZE: usize = 32 * 1024;
const HEAP_SIZE: usize = 64 * 1024;
const MODULE_MEMORY_SIZE: usize = 16 * 1024;
const STMT_CACHE_SLOTS: usize = 16;
const FUNC_SLOTS: usize = 96;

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

/// The lowest stack address: the end of the statics.
fn stack_bottom() -> usize {
    // Only the symbol's address is taken (it's never read)
    core::ptr::addr_of!(__euninit) as usize
}

/// The main stack's size in bytes.
pub fn stack_size() -> usize {
    core::ptr::addr_of!(_stack_start) as usize - stack_bottom()
}

/// Stack kept free below the interpreter's lowest check, for the code it
/// calls (formatting, flash writes) and for interrupts.
const STACK_MARGIN: usize = 8 * 1024;
/// The MPU's no-access guard: 32 bytes this far above the statics. A fault
/// that stacks into it runs without the MPU (HFNMIENA = 0), so its own frame
/// lands in this gap instead of the statics (the crash record among them).
const GUARD_GAP: usize = 128;

/// A stack overflow faults (MemManage, escalated to HardFault) instead of
/// overwriting the statics: the Cortex-M4 has no stack limit register, so
/// region 0 of the MPU makes 32 bytes above them no-access.
fn stack_guard() -> usize {
    let base = (stack_bottom() + GUARD_GAP + 31) & !31;
    // SAFETY: MPU region 0 over 32 bytes no code or data uses; the default
    // memory map stays for everything else (PRIVDEFENA)
    unsafe {
        let mpu = &*cortex_m::peripheral::MPU::PTR;
        mpu.rnr.write(0);
        mpu.rbar.write(base as u32);
        // ENABLE, SIZE = 4 (2^(4+1) = 32 bytes), AP = 0 (no access), XN
        mpu.rasr.write(1 | 4 << 1 | 1 << 28);
        mpu.ctrl.write(1 | 1 << 2);
        core::arch::asm!("dsb", "isb", options(nomem, nostack, preserves_flags));
    }
    base
}

// ---- the crash record ----------------------------------------------------------
//
// The console is USB, which can't be served from a panic or a fault, and
// there's no debug probe: the message goes into RAM the startup code doesn't
// clear (.uninit), and the next boot prints it.

const CRASH_MAGIC: u32 = 0xC0DE_DEAD;

#[repr(C)]
struct Crash {
    magic: u32,
    len: u32,
    text: [u8; 240],
}

#[link_section = ".uninit.CRASH"]
static mut CRASH: MaybeUninit<Crash> = MaybeUninit::uninit();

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

/// Records a crash's message, then resets.
fn crash(args: core::fmt::Arguments<'_>) -> ! {
    cortex_m::interrupt::disable();
    // First a fixed mark: if formatting the message faults too (a lockup,
    // which only the watchdog ends), this one is there
    diag::mark("CRASH (message follows)");
    // SAFETY: the record is plain words and bytes; nothing else runs now
    unsafe {
        let c = (*core::ptr::addr_of_mut!(CRASH)).as_mut_ptr();
        (*c).len = 0;
        (*c).magic = CRASH_MAGIC;
    }
    let _ = core::fmt::Write::write_fmt(&mut CrashWriter, args);
    // ... and in the flight recorder (readable from the bootloader's drive)
    // SAFETY: the record was just written; nothing else runs now
    let c = unsafe { &*(*core::ptr::addr_of!(CRASH)).as_ptr() };
    if let Ok(text) = core::str::from_utf8(&c.text[..c.len as usize]) {
        diag::mark(text);
    }
    cortex_m::peripheral::SCB::sys_reset()
}

/// The last crash's message, once (it's cleared).
fn last_crash() -> Option<&'static str> {
    // SAFETY: read as words and bytes (any value is valid); a garbage record
    // after a power-on fails the magic or the length check
    unsafe {
        let c = &mut *(*core::ptr::addr_of_mut!(CRASH)).as_mut_ptr();
        if core::ptr::read_volatile(&c.magic) != CRASH_MAGIC || c.len as usize > c.text.len() {
            return None;
        }
        c.magic = 0;
        core::str::from_utf8(&c.text[..c.len as usize]).ok()
    }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    crash(format_args!("panic: {}", info))
}

#[exception]
unsafe fn HardFault(frame: &ExceptionFrame) -> ! {
    // SCB.CFSR, HFSR, MMFAR (the address of a MemManage fault)
    let (cfsr, hfsr, mmfar) = (
        core::ptr::read_volatile(0xE000_ED28 as *const u32),
        core::ptr::read_volatile(0xE000_ED2C as *const u32),
        core::ptr::read_volatile(0xE000_ED34 as *const u32),
    );
    let kind = if cfsr & 0xFF != 0 {
        "stack overflow (the MPU guard)"
    } else if cfsr & 0xFF00 != 0 {
        "bus fault"
    } else if cfsr & 0xFFFF_0000 != 0 {
        "usage fault"
    } else {
        "fault"
    };
    crash(format_args!(
        "{} at pc {:#010x} (CFSR {:#010x}, HFSR {:#010x}, MMFAR {:#010x})",
        kind,
        frame.pc(),
        cfsr,
        hfsr,
        mmfar
    ))
}

// ---- the board's side of the REPL -------------------------------------------

struct Nrf52Port;

impl Port for Nrf52Port {
    const NAME: &'static str = "nRF52840 (nice!nano)";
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
            "chip=nrf52840 level={} features= float={} mhz={}",
            level,
            float,
            CPU_HZ / 1_000_000
        )
    }

    fn read_byte() -> Option<u8> {
        usb::read_byte()
    }

    /// Sleeps between the USB polls (TIMER1) instead of spinning.
    fn wait_byte() -> u8 {
        loop {
            if let Some(b) = usb::read_byte() {
                return b;
            }
            cortex_m::asm::wfi();
        }
    }

    fn discard_through(byte: u8) {
        usb::discard_through(byte)
    }

    fn console_write(s: &str) {
        usb::write_raw(s)
    }

    fn stack_floor() -> usize {
        stack_bottom() + STACK_MARGIN
    }
}

/// Script output and the REPL's prompts: on the console, with `\r\n`.
struct Console;

impl Output for Console {
    fn write_str(&mut self, s: &str) {
        usb::write_crlf(s)
    }
}

static BOOT_SCRIPT: BootScript = BootScript {
    source: include_str!("../scripts/boot.py"),
    name: "scripts/boot.py",
};

#[entry]
fn main() -> ! {
    // SAFETY: our vector table, before any interrupt is enabled: the MBR and
    // the SoftDevice would forward them here anyway, this skips the detour
    unsafe { (*cortex_m::peripheral::SCB::PTR).vtor.write(APP_START) };
    diag::mark("boot");
    stack_guard();
    let mut cp = cortex_m::Peripherals::take().unwrap();
    // The cycle counter: timeouts (64 MHz)
    cp.DCB.enable_trace();
    cp.DWT.enable_cycle_counter();
    // SAFETY: CLOCK's HFXO start task and its event, at boot
    unsafe {
        let clock = &*pac::CLOCK::ptr();
        clock.events_hfclkstarted.write(|w| w.bits(0));
        clock.tasks_hfclkstart.write(|w| w.bits(1));
        // The 32 MHz crystal (USB needs it): about 0.4 ms; HFCLKSTAT shows
        // it running (STATE, bit 16) from the crystal (SRC, bit 0). The
        // CPU runs from HFINT meanwhile; this many passes is over 100 ms
        for _ in 0..2_000_000 {
            if clock.hfclkstat.read().bits() & 0x1_0001 == 0x1_0001 {
                break;
            }
        }
        // The instruction cache (off after reset): flash runs with wait
        // states at 64 MHz
        (*pac::NVMC::ptr()).icachecnf.write(|w| w.bits(1));
    }
    // SAFETY: a read of CLOCK.HFCLKSTAT: SRC (bit 0, 1 = the crystal), STATE (bit 16, running)
    let hfclkstat = unsafe { (*pac::CLOCK::ptr()).hfclkstat.read().bits() };
    diag::mark_fmt(format_args!("hfxo: HFCLKSTAT {:#x}; icache on", hfclkstat));
    clock::init();
    // The LED: an output, off
    let _ = gpio::pin_mode(board::LED_PIN, gpio::OUT);
    board::led(false);
    let usb_ok = usb::init();
    diag::mark(if usb_ok {
        "usb: device built"
    } else {
        "usb: no VBUS"
    });
    // TIMER1 (the USB poll) lowest, TIMER0 (the microsecond counter's
    // wraps) highest
    // SAFETY: priorities set before either interrupt is enabled
    unsafe {
        cp.NVIC.set_priority(pac::Interrupt::TIMER1, 0xE0);
        cp.NVIC.set_priority(pac::Interrupt::TIMER0, 0x00);
    }
    usb::start_tick();
    diag::mark("usb tick on, REPL");

    let mut out = Console;
    if let Some(msg) = last_crash() {
        // The console drops output until a terminal opens: the flight
        // recorder keeps it (diag.py)
        diag::mark_fmt(format_args!("last reset: crash: {}", msg));
        out.write_str("\n*** the last reset was a crash: ");
        out.write_str(msg);
        out.write_str("\n");
    }
    let mut hw = board::Board::new();
    // main.py and other files, between the firmware and the bootloader
    let files = storage::mount().map(core::cell::RefCell::new);
    diag::mark("files mounted");
    micropython_port::run::<Nrf52Port, _, _, _>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        files.as_ref(),
        take_memory(),
        None,
    )
}
