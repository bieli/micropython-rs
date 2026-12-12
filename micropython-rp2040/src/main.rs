//! micropython-rs firmware for RP2040 boards: the WIZnet W5500-EVB-Pico
//! (Raspberry Pi RP2040, two Cortex-M0+ at 125 MHz, 2 MB flash, 264 KB RAM,
//! a W5500 Ethernet chip on SPI0). The REPL is `micropython-port`'s; this
//! file gives it the console (`usb`: the chip's own USB), the stack and the
//! memory. One core runs everything.
//!
//! Flashed through the boot ROM's BOOTSEL mode with picotool (`make flash`).
//! No debug probe: a panic or a fault is kept in RAM over the reset and
//! printed at the next boot.
#![no_std]
#![no_main]

mod bench;
mod board;
mod clock;
mod flash;
mod hw;
mod modbus;
mod storage;
mod tls;
mod usb;
mod w5500;

use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m_rt::{exception, ExceptionFrame};
use micropython_port::{BigHeap, BootScript, Memory, Port};
use micropython_rs::heap::HeapEntry;
use micropython_rs::interpreter::FuncDef;
use micropython_rs::{Output, StmtCache};
use rp2040_hal as hal;
use rp2040_hal::clocks::{init_clocks_and_plls, Clock};
use rp2040_hal::pac;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("MPY_GIT_COMMIT");

/// The second-stage bootloader, for the board's W25Q080-compatible flash
/// (memory/memory.x puts it at 0x10000000).
#[link_section = ".boot2"]
#[used]
pub static BOOT2_FIRMWARE: [u8; 256] = rp2040_boot2::BOOT_LOADER_W25Q080;

/// The board's crystal.
const XOSC_HZ: u32 = 12_000_000;
static CPU_HZ: AtomicU32 = AtomicU32::new(0);

/// The system (CPU) clock in Hz.
pub fn cpu_hz() -> u32 {
    CPU_HZ.load(Ordering::Relaxed)
}

// ---- the REPL's memory -----------------------------------------------------
//
// 256 KB of RAM: these statics take about 140 KB, the stack (above them, up
// to the top of RAM) the rest.

/// The text of what a session runs: main.py, REPL lines, raw-REPL programs
/// (kept until a soft reset: values and functions point into it). 32 KB: a
/// 14 KB main.py leaves 18 KB for the REPL after Ctrl-C.
const ARENA_SIZE: usize = 32 * 1024;
/// 35 KB (64 before HTTPS): its 18.6 KB of TLS buffers, the function slots
/// past 128 and the object table came from here, so the arena and the stack
/// stay as they were.
const HEAP_SIZE: usize = 35 * 1024;
/// Strings, lists, dicts, ... alive at once (12 bytes each). The core's own
/// table has 512: the network modules, json and select together keep about
/// 435, so scripts ran out of entries with most of the heap still free.
const HEAP_OBJECTS: usize = 768;
const MODULE_MEMORY_SIZE: usize = 16 * 1024;
const STMT_CACHE_SLOTS: usize = 16;
/// `def` functions and methods alive at once (116 bytes each): machine (60),
/// network, ntptime, socket (31), urequests, ssl, json and select together
/// take about 137
const FUNC_SLOTS: usize = 160;

static mut ARENA: [u8; ARENA_SIZE] = [0; ARENA_SIZE];
static mut HEAP: [u8; HEAP_SIZE] = [0; HEAP_SIZE];
static mut HEAP_TABLE: [HeapEntry; HEAP_OBJECTS] = [HeapEntry::FREE; HEAP_OBJECTS];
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
            heap: &mut [], // `take_heap`'s instead
            modules: &mut *core::ptr::addr_of_mut!(MODULES),
            stmt_cache: &mut *core::ptr::addr_of_mut!(STMT_CACHE),
            func_slots: &mut *core::ptr::addr_of_mut!(FUNCS),
            frozen: board::FROZEN_MODULES,
        }
    }
}

/// The scripts' heap, with an object table larger than the core's own
/// (called once, from `main`).
fn take_heap() -> BigHeap {
    // SAFETY: `main` calls this once, so these are the only references to
    // the statics
    unsafe {
        BigHeap {
            heap: &mut *core::ptr::addr_of_mut!(HEAP),
            table: &mut *core::ptr::addr_of_mut!(HEAP_TABLE),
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
pub fn stack_bottom() -> usize {
    // Only the symbol's address is taken (it's never read)
    core::ptr::addr_of!(__euninit) as usize
}

/// The main stack's size in bytes.
pub fn stack_size() -> usize {
    core::ptr::addr_of!(_stack_start) as usize - stack_bottom()
}

/// Stack kept free below the interpreter's lowest check, for the code it
/// calls (formatting, flash writes) and for interrupts (8 KB, as on the
/// MG24 and the nRF52840).
const STACK_MARGIN: usize = 8 * 1024;

/// A stack overflow faults (HardFault) instead of overwriting the statics:
/// the Cortex-M0+ has no stack limit register, so region 0 of the MPU makes
/// the 256 bytes above them (the ARMv6-M MPU's smallest region) no-access.
fn stack_guard() {
    let base = (stack_bottom() + 255) & !255;
    // SAFETY: MPU region 0 over 256 bytes the stack only reaches when it
    // overflows; the default memory map stays for the rest (PRIVDEFENA)
    unsafe {
        let mpu = &*cortex_m::peripheral::MPU::PTR;
        mpu.rnr.write(0);
        mpu.rbar.write(base as u32);
        // ENABLE, SIZE = 7 (2^(7+1) = 256 bytes), AP = 0 (no access), XN
        mpu.rasr.write(1 | 7 << 1 | 1 << 28);
        mpu.ctrl.write(1 | 1 << 2);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
    }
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
    // SAFETY: the record is plain words and bytes; nothing else runs now
    unsafe {
        let c = (*core::ptr::addr_of_mut!(CRASH)).as_mut_ptr();
        (*c).len = 0;
        (*c).magic = CRASH_MAGIC;
    }
    let _ = core::fmt::Write::write_fmt(&mut CrashWriter, args);
    hw::crash_mark();
    cortex_m::peripheral::SCB::sys_reset()
}

/// The last crash's message, kept in normal RAM after boot: at boot no
/// terminal has the USB port open (the message printed then is dropped),
/// so lscpu() shows it too ("Last crash").
static mut LAST_CRASH: ([u8; 240], usize) = ([0; 240], 0);

pub fn last_crash_text() -> Option<&'static str> {
    // SAFETY: written once at boot, before anything reads it
    let (buf, len) = unsafe { &*core::ptr::addr_of!(LAST_CRASH) };
    if *len == 0 {
        None
    } else {
        core::str::from_utf8(&buf[..*len]).ok()
    }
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
    // The Cortex-M0+ has no fault status registers: the stack guard (a stack
    // overflow), a bad address or an invalid instruction all end here
    crash(format_args!(
        "hard fault at pc {:#010x} (lr {:#010x}, sp near {:#010x}; the stack guard is at {:#010x})",
        frame.pc(),
        frame.lr(),
        frame as *const _ as usize,
        (stack_bottom() + 255) & !255
    ))
}

// ---- the board's side of the REPL -------------------------------------------

struct Rp2040Port;

impl Port for Rp2040Port {
    const NAME: &'static str = if cfg!(feature = "board-zero") {
        "RP2040 (RP2040-Zero)"
    } else {
        "RP2040 (W5500-EVB-Pico)"
    };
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
            "chip=rp2040 level={} features={} float={} mhz={}",
            level,
            if cfg!(feature = "board-zero") {
                "board-zero"
            } else {
                ""
            },
            float,
            cpu_hz() / 1_000_000
        )
    }

    fn read_byte() -> Option<u8> {
        usb::read_byte()
    }

    /// Sleeps between interrupts (USB's wake it) instead of spinning.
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

extern "C" {
    // memory/memory.x: the hot loop's place in RAM and its copy in flash
    static mut __sram_text: u32;
    static __eram_text: u32;
    static __siram_text: u32;
}

/// Copies the interpreter's hot loop (.ram_text) from flash to RAM: first
/// thing at boot, before any of it runs.
fn load_ram_text() {
    // SAFETY: the linker's symbols bound the section and its load image; the
    // words are copied before the code in them is used
    unsafe {
        let dst = core::ptr::addr_of_mut!(__sram_text);
        let end = core::ptr::addr_of!(__eram_text);
        let src = core::ptr::addr_of!(__siram_text);
        let words = (end as usize - dst as usize) / 4;
        for i in 0..words {
            dst.add(i).write_volatile(src.add(i).read_volatile());
        }
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

/// The hot loop's size in RAM, bytes (lscpu).
pub fn ram_text_size() -> usize {
    core::ptr::addr_of!(__eram_text) as usize - core::ptr::addr_of!(__sram_text) as usize
}

#[hal::entry]
fn main() -> ! {
    load_ram_text();
    stack_guard();
    let mut dp = pac::Peripherals::take().unwrap();
    let mut watchdog = hal::Watchdog::new(dp.WATCHDOG);
    // 125 MHz system clock and 48 MHz USB clock from the crystal's PLLs
    let clocks = init_clocks_and_plls(
        XOSC_HZ,
        dp.XOSC,
        dp.CLOCKS,
        dp.PLL_SYS,
        dp.PLL_USB,
        &mut dp.RESETS,
        &mut watchdog,
    )
    .ok()
    .unwrap();
    CPU_HZ.store(clocks.system_clock.freq().to_Hz(), Ordering::Relaxed);
    // The microsecond counter (`clock` reads its registers); kept for good
    let _timer = hal::Timer::new(dp.TIMER, &mut dp.RESETS, &clocks);
    let sio = hal::Sio::new(dp.SIO);
    // IO_BANK0 and PADS_BANK0 out of reset (`hw` drives the pins by their
    // registers from here on); the LED an output, off
    let _pins = hal::gpio::Pins::new(dp.IO_BANK0, dp.PADS_BANK0, sio.gpio_bank0, &mut dp.RESETS);
    if cfg!(feature = "board-zero") {
        // The RGB LED off (a WS2812 keeps its last colour over a reset)
        let _ = hw::ws2812_write(hw::RGB_LED as i64, &[0; 3], cpu_hz());
    } else {
        let _ = hw::pin_mode(hw::LED, hw::OUT);
    }
    usb::init(
        dp.USBCTRL_REGS,
        dp.USBCTRL_DPRAM,
        clocks.usb_clock,
        &mut dp.RESETS,
    );

    let mut out = Console;
    if let Some(msg) = last_crash() {
        // SAFETY: once, here, before anything reads it
        unsafe {
            let (buf, len) = &mut *core::ptr::addr_of_mut!(LAST_CRASH);
            let n = msg.len().min(buf.len());
            buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
            *len = n;
        }
        // Dropped unless a terminal is open already (lscpu() keeps it)
        out.write_str("\n*** the last reset was a crash: ");
        out.write_str(msg);
        out.write_str("\n");
    }
    let mut hw = board::Board::new(watchdog);
    // main.py and other files, in the flash's second MB
    let files = storage::mount().map(core::cell::RefCell::new);
    micropython_port::run::<Rp2040Port, _, _, _>(
        &mut out,
        &mut hw,
        &BOOT_SCRIPT,
        files.as_ref(),
        take_memory(),
        Some(take_heap()),
    )
}
