//! micropython-rs firmware for the WeAct Black Pill (STM32F411CEU6: Arm
//! Cortex-M4F at 96 MHz here, 512 KB flash, 128 KB SRAM). On stm32f4xx-hal
//! (clocks, the USB OTG FS device).
//!
//! The REPL is `micropython-port`'s; this file gives it the console (`usb`:
//! the chip's USB as a CDC-ACM port, or `uart` on PA9/PA10 with the
//! `uart-console` feature), the stack and the memory. Flashing: ST's ROM
//! bootloader (DFU, dfu-util), which `bootloader()` and the 1200-baud touch
//! restart into, or BOOT0 held while pressing NRST.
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
use hal::prelude::*;
use micropython_port::{BootScript, Memory, Port};
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};
use stm32f4xx_hal as hal;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

/// The Black Pill's crystal.
const HSE_HZ: u32 = 25_000_000;

// ---- DFU: a mark in RAM over a reset, then ST's ROM bootloader ---------------

const DFU_MAGIC: u32 = 0xDF00_B007;
#[link_section = ".uninit.DFU"]
static mut DFU_MARK: MaybeUninit<u32> = MaybeUninit::uninit();

/// Restarts into ST's ROM bootloader (system memory, 0x1FFF0000: DFU on
/// USB, 0483:df11): marks RAM, resets; the next boot jumps there before it
/// sets anything up (`dfu_if_marked`).
pub fn enter_bootloader() -> ! {
    // SAFETY: a plain word in .uninit, read at the next boot
    unsafe { (*core::ptr::addr_of_mut!(DFU_MARK)).write(DFU_MAGIC) };
    cortex_m::peripheral::SCB::sys_reset()
}

/// At boot, before the clocks: a marked reset goes on into the ROM
/// bootloader (its stack pointer and reset vector from 0x1FFF0000), as
/// from a reset with BOOT0 high.
fn dfu_if_marked() {
    // SAFETY: the mark is read and cleared; then the jump replaces this
    // firmware (nothing of it is set up yet: the reset state)
    unsafe {
        let mark = (*core::ptr::addr_of_mut!(DFU_MARK)).as_mut_ptr();
        if mark.read_volatile() != DFU_MAGIC {
            return;
        }
        mark.write_volatile(0);
        cortex_m::asm::bootload(0x1FFF_0000 as *const u32)
    }
}

// ---- the REPL's memory -----------------------------------------------------
//
// 128 KB of SRAM: these statics take about 60 KB, the stack (above them,
// up to the top of RAM) the rest, as on the CH585.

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
/// The MPU's no-access guard: 32 bytes this far above the statics. A fault
/// that stacks into it runs without the MPU (HFNMIENA = 0), so its own frame
/// lands in this gap instead of the statics (the crash record among them).
const GUARD_GAP: usize = 128;

/// A stack overflow faults (MemManage, escalated to HardFault) instead of
/// overwriting the statics: the Cortex-M4 has no stack limit register, so
/// region 0 of the MPU makes 32 bytes above them no-access (as on the
/// nRF52840).
fn stack_guard() {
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
    let kind = if cfsr & 0xFF != 0 {
        "stack overflow (the MPU guard), or a memory fault"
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

struct BlackPillPort;

impl Port for BlackPillPort {
    const NAME: &'static str = "STM32F411 (Black Pill)";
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
            "chip=stm32f411 level={} features={} float={} mhz={}",
            level,
            if cfg!(feature = "uart-console") {
                "uart-console"
            } else {
                ""
            },
            float,
            clock::CPU_HZ / 1_000_000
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
    dfu_if_marked();
    stack_guard();
    let cp = cortex_m::Peripherals::take().unwrap();
    let dp = hal::pac::Peripherals::take().unwrap();
    // 25 MHz crystal -> PLL: 96 MHz, USB's 48 MHz from the same PLL
    let mut rcc = dp.RCC.freeze(
        hal::rcc::Config::hse(HSE_HZ.Hz())
            .sysclk(clock::CPU_HZ.Hz())
            .require_pll48clk(),
    );
    clock::init(cp.SYST);
    board::led(false);
    #[cfg(feature = "uart-console")]
    {
        let _ = (
            dp.OTG_FS_GLOBAL,
            dp.OTG_FS_DEVICE,
            dp.OTG_FS_PWRCLK,
            &mut rcc,
        );
        uart::init();
    }
    #[cfg(not(feature = "uart-console"))]
    {
        let gpioa = dp.GPIOA.split(&mut rcc);
        usb::init(hal::otg_fs::USB::new(
            (dp.OTG_FS_GLOBAL, dp.OTG_FS_DEVICE, dp.OTG_FS_PWRCLK),
            (gpioa.pa11, gpioa.pa12),
            &rcc.clocks,
        ));
    }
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
    micropython_port::run::<BlackPillPort, _, _, micropython_rs::flatfs::RamFlash<'static>>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        None,
        take_memory(),
        None,
    )
}
