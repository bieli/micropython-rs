//! The console: the RP2040's own USB, as a CDC-ACM serial port
//! (`/dev/ttyACM0` on Linux; the baud rate is ignored).
//!
//! The USB stack (`usb-device`, `usbd-serial`, rp2040-hal's bus) runs only
//! in the USB controller's interrupt: on bus events, after each transfer,
//! and when output is waiting (it's pended: `kick`), so nothing else touches
//! it. Two rings connect it to the REPL, each with one writer and one reader
//! (atomic indices, no critical sections), as on the nRF52840
//! (micropython-nrf52's usb.rs):
//!
//! * received bytes: Ctrl-C sets `micropython_port::ABORT` as it arrives.
//!   When the ring has no room for a packet the stack doesn't read one, so
//!   the PC waits (USB flow control): nothing is lost.
//! * output: sent as fast as the PC reads it, while a terminal has the
//!   port open (DTR set); without one it's dropped, as on MicroPython's
//!   USB ports (a board without a PC never stops, and the PC's tty doesn't
//!   echo old output back as input when it opens). With one open, a
//!   writer waits up to 0.5 s for room.
//!
//! BOOTSEL: `enter_bootloader()` (the `bootloader()` function), or the PC
//! opens the port at 1200 baud and closes it (the "1200-baud touch";
//! `tools/flash.py` does it): the boot ROM's USB drive and picotool
//! interface, with the LED (GP25) showing its activity.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use hal::pac::{self, interrupt};
use rp2040_hal as hal;
use usb_device::bus::UsbBusAllocator;
use usb_device::device::{
    StringDescriptors, UsbDevice, UsbDeviceBuilder, UsbDeviceState, UsbVidPid,
};
use usbd_serial::{SerialPort, USB_CLASS_CDC};

/// Raspberry Pi's VID with the PID of the Pico SDK's USB serial port
/// (stdio_usb), which is what this is too; the product string says whose.
const VID_PID: UsbVidPid = UsbVidPid(0x2E8A, 0x000A);
const CTRL_C: u8 = 0x03;
const TOUCH_BAUD: u32 = 1200;
/// How long a writer waits for the PC to make room.
const WRITE_TIMEOUT_US: u64 = 500_000;
/// The LED, for the boot ROM to show USB activity on in BOOTSEL.
const LED_MASK: u32 = 1 << 25;

/// A ring of bytes with one writer and one reader: `head` is where the next
/// byte goes, `tail` the next one out; empty when equal.
struct Ring<const N: usize> {
    buf: UnsafeCell<[u8; N]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: the writer only writes the free slot at `head` before publishing
// it, the reader only reads slots between `tail` and `head`
unsafe impl<const N: usize> Sync for Ring<N> {}

impl<const N: usize> Ring<N> {
    const fn new() -> Self {
        Self {
            buf: UnsafeCell::new([0; N]),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn len(&self) -> usize {
        (self.head.load(Ordering::Acquire) + N - self.tail.load(Ordering::Acquire)) % N
    }

    fn free(&self) -> usize {
        N - 1 - self.len()
    }

    /// Writer: false if full.
    fn push(&self, byte: u8) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        let next = (head + 1) % N;
        if next == self.tail.load(Ordering::Acquire) {
            return false;
        }
        // SAFETY: the free slot at head belongs to the writer
        unsafe { (*self.buf.get())[head] = byte };
        self.head.store(next, Ordering::Release);
        true
    }

    /// Reader.
    fn pop(&self) -> Option<u8> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: the slot at tail was published by the writer
        let byte = unsafe { (*self.buf.get())[tail] };
        self.tail.store((tail + 1) % N, Ordering::Release);
        Some(byte)
    }

    /// Reader: the waiting bytes up to the end of the buffer (one slice).
    fn readable(&self) -> &[u8] {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        let end = if head >= tail { head } else { N };
        // SAFETY: tail..end were published by the writer and stay until consume
        unsafe { core::slice::from_raw_parts((self.buf.get() as *const u8).add(tail), end - tail) }
    }

    /// Reader: drops `n` bytes from `readable`.
    fn consume(&self, n: usize) {
        let tail = self.tail.load(Ordering::Relaxed);
        self.tail.store((tail + n) % N, Ordering::Release);
    }
}

static RX: Ring<2048> = Ring::new();
static TX: Ring<4096> = Ring::new();
/// A terminal has the port open (configured, DTR set).
static OPEN: AtomicBool = AtomicBool::new(false);
static DROPPED: AtomicUsize = AtomicUsize::new(0);

type Bus = hal::usb::UsbBus;

struct Usb {
    dev: UsbDevice<'static, Bus>,
    serial: SerialPort<'static, Bus>,
    /// DTR at the last poll (the 1200-baud touch is its fall)
    dtr: bool,
}

static mut BUS: MaybeUninit<UsbBusAllocator<Bus>> = MaybeUninit::uninit();
static mut USB: Option<Usb> = None;

/// Starts the USB device and its interrupt.
pub fn init(
    regs: pac::USBCTRL_REGS,
    dpram: pac::USBCTRL_DPRAM,
    clock: hal::clocks::UsbClock,
    resets: &mut pac::RESETS,
) {
    // SAFETY: the statics, before the USB interrupt (their only other user)
    // is enabled
    unsafe {
        let bus = (*core::ptr::addr_of_mut!(BUS)).write(UsbBusAllocator::new(Bus::new(
            regs, dpram, clock, true, resets,
        )));
        let serial = SerialPort::new(bus);
        let dev = UsbDeviceBuilder::new(bus, VID_PID)
            .strings(&[StringDescriptors::default()
                .manufacturer("micropython-rs")
                .product("micropython-rs RP2040")
                .serial_number(if cfg!(feature = "board-zero") {
                    "RP2040-Zero"
                } else {
                    "W5500-EVB-Pico"
                })])
            .unwrap()
            .device_class(USB_CLASS_CDC)
            .max_packet_size_0(64)
            .unwrap()
            .build();
        *core::ptr::addr_of_mut!(USB) = Some(Usb {
            dev,
            serial,
            dtr: false,
        });
        pac::NVIC::unmask(pac::Interrupt::USBCTRL_IRQ);
    }
}

/// The USB stack's turn: from the USB interrupt only.
fn poll() {
    // SAFETY: only the USB interrupt runs this, and it doesn't nest
    let Some(usb) = (unsafe { (*core::ptr::addr_of_mut!(USB)).as_mut() }) else {
        return;
    };
    usb.dev.poll(&mut [&mut usb.serial]);
    let configured = usb.dev.state() == UsbDeviceState::Configured;
    let dtr = configured && usb.serial.dtr();
    if usb.dtr && !dtr && usb.serial.line_coding().data_rate() == TOUCH_BAUD {
        enter_bootloader();
    }
    if dtr && !usb.dtr {
        // A terminal opened the port: output from before isn't sent (the
        // PC's tty echoes what arrives until the terminal turns that off,
        // and the REPL would read its own banner back as input)
        while !TX.readable().is_empty() {
            TX.consume(TX.readable().len());
        }
    }
    usb.dtr = dtr;
    OPEN.store(dtr, Ordering::Relaxed);
    // Received bytes, a packet at a time while the ring has room for one
    while RX.free() >= 64 {
        let mut packet = [0u8; 64];
        match usb.serial.read(&mut packet) {
            Ok(n) if n > 0 => {
                for &byte in &packet[..n] {
                    if byte == CTRL_C {
                        micropython_port::ABORT.store(true, Ordering::Relaxed);
                    }
                    RX.push(byte);
                }
            }
            _ => break,
        }
    }
    // Output, while the stack takes it
    if configured {
        loop {
            let chunk = TX.readable();
            if chunk.is_empty() {
                break;
            }
            match usb.serial.write(chunk) {
                Ok(n) if n > 0 => TX.consume(n),
                _ => break,
            }
        }
        let _ = usb.serial.flush();
    }
}

/// Runs the USB poll now (output is waiting): pends the USB interrupt.
pub fn kick() {
    pac::NVIC::pend(pac::Interrupt::USBCTRL_IRQ);
}

#[interrupt]
fn USBCTRL_IRQ() {
    poll();
}

/// Restarts into the boot ROM's BOOTSEL mode (its USB drive and picotool).
pub fn enter_bootloader() -> ! {
    hal::rom_data::reset_to_usb_boot(LED_MASK, 0)
}

/// The next received byte, if any.
pub fn read_byte() -> Option<u8> {
    RX.pop()
}

/// Drops received bytes up to and including `byte`.
pub fn discard_through(byte: u8) {
    while let Some(b) = RX.pop() {
        if b == byte {
            break;
        }
    }
}

/// One more output byte dropped. (The Cortex-M0+ has no atomic
/// read-modify-write; only the REPL's code writes the count: a load and a
/// store.)
fn count_dropped() {
    DROPPED.store(DROPPED.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
}

/// Output bytes dropped (no terminal open, or one that stopped reading).
pub fn dropped() -> usize {
    DROPPED.load(Ordering::Relaxed)
}

fn put(byte: u8) {
    // No terminal: dropped, as on MicroPython's USB ports (see `poll`)
    if !OPEN.load(Ordering::Relaxed) {
        count_dropped();
        return;
    }
    if TX.push(byte) {
        return;
    }
    // Full: wait for the PC while a terminal has the port open
    kick();
    let start = crate::clock::now_us();
    while OPEN.load(Ordering::Relaxed) && crate::clock::now_us() - start < WRITE_TIMEOUT_US {
        if TX.push(byte) {
            return;
        }
    }
    count_dropped();
}

/// Writes `s` as it is (the raw REPL's framing).
pub fn write_raw(s: &str) {
    for &b in s.as_bytes() {
        put(b);
    }
    kick();
}

/// Writes `s` with each `\n` as `\r\n` (terminals expect both).
pub fn write_crlf(s: &str) {
    for &b in s.as_bytes() {
        if b == b'\n' {
            put(b'\r');
        }
        put(b);
    }
    kick();
}

/// Waits until the output has gone to the PC, at most `ms` (before a reset).
pub fn flush(ms: u32) {
    let start = crate::clock::now_us();
    while TX.len() > 0
        && OPEN.load(Ordering::Relaxed)
        && crate::clock::now_us() - start < ms as u64 * 1000
    {
        kick();
    }
}
