//! The console: the nRF52840's own USB, as a CDC-ACM serial port
//! (`/dev/ttyACM0` on Linux; the baud rate is ignored).
//!
//! The USB stack (`usb-device`, `usbd-serial`, `nrf-usbd`) runs only in
//! TIMER1's interrupt, every millisecond and whenever output is waiting (it's
//! pended: `kick`), so nothing else touches it. Not SysTick: on the nRF52
//! it's clocked by the CPU clock, which stops while the CPU sleeps (WFI), so
//! a REPL waiting for input stopped the USB stack (found by sampling the PC
//! from a higher-priority timer: thread mode, in `wait_byte`'s WFI). TIMER1
//! runs on HFCLK, which runs in sleep. nrf-usbd leaves data events set
//! until their data is read, so the USBD interrupt itself stays off: with a
//! full receive ring it would fire forever. Two rings connect the stack to
//! the REPL, each with one writer and one reader (atomic indices, no
//! critical sections):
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
//! The bootloader: `enter_bootloader()` (the `bootloader()` function), or
//! the PC opens the port at 1200 baud and closes it (the "1200-baud touch"
//! of Arduino boards; `tools/flash.py` does it). The Adafruit bootloader
//! then starts as a USB drive (GPREGRET = 0x57).

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use nrf52840_pac as pac;
use nrf_usbd::{UsbPeripheral, Usbd};
use pac::interrupt;
use usb_device::bus::{PollResult, UsbBus, UsbBusAllocator};
use usb_device::device::{
    StringDescriptors, UsbDevice, UsbDeviceBuilder, UsbDeviceState, UsbVidPid,
};
use usb_device::endpoint::{EndpointAddress, EndpointType};
use usb_device::UsbDirection;
use usbd_serial::{SerialPort, USB_CLASS_CDC};

/// pid.codes' test VID/PID (for development and private use; a product
/// would get its own PID).
const VID_PID: UsbVidPid = UsbVidPid(0x1209, 0x0001);
const CTRL_C: u8 = 0x03;
/// GPREGRET: the Adafruit bootloader's "stay in UF2 mode" request.
const DFU_MAGIC_UF2_RESET: u32 = 0x57;
const TOUCH_BAUD: u32 = 1200;
/// How long a writer waits for the PC to make room, in CPU cycles (64 MHz).
const WRITE_TIMEOUT_CYCLES: u32 = 32_000_000;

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
/// A PC has reset the bus (it's enumerating the device).
static RESET_SEEN: AtomicBool = AtomicBool::new(false);

struct UsbdRegs;

// SAFETY: the USBD's register block; only this module's stack uses it
unsafe impl UsbPeripheral for UsbdRegs {
    const REGISTERS: *const () = pac::USBD::PTR as *const ();
}

/// nrf-usbd's bus, with a cleaner bus reset (see `reset`).
struct Bus(Usbd<UsbdRegs>);

impl UsbBus for Bus {
    fn alloc_ep(
        &mut self,
        ep_dir: UsbDirection,
        ep_addr: Option<EndpointAddress>,
        ep_type: EndpointType,
        max_packet_size: u16,
        interval: u8,
    ) -> usb_device::Result<EndpointAddress> {
        self.0
            .alloc_ep(ep_dir, ep_addr, ep_type, max_packet_size, interval)
    }
    fn enable(&mut self) {
        self.0.enable()
    }
    /// nrf-usbd's reset, then the endpoints' EasyDMA and data status
    /// cleared (write 1 to clear). The bootloader's USB session leaves
    /// EPSTATUS bits set (0x90009 at the first bus reset after it, seen in
    /// the flight recorder): with EPIN0's set, every write to endpoint 0 was
    /// `WouldBlock`, across bus resets, so the PC's first request (the device
    /// descriptor) was never answered and the port never appeared.
    fn reset(&self) {
        self.0.reset();
        // SAFETY: USBD's EPSTATUS (0x468) and EPDATASTATUS (0x46C), W1C
        unsafe {
            let r = &*pac::USBD::ptr();
            let (st, data) = (r.epstatus.read().bits(), r.epdatastatus.read().bits());
            RESET_SEEN.store(true, Ordering::Relaxed);
            r.epstatus.write(|w| w.bits(st));
            r.epdatastatus.write(|w| w.bits(data));
        }
    }
    fn set_device_address(&self, addr: u8) {
        self.0.set_device_address(addr)
    }
    fn write(&self, ep_addr: EndpointAddress, buf: &[u8]) -> usb_device::Result<usize> {
        self.0.write(ep_addr, buf)
    }
    fn read(&self, ep_addr: EndpointAddress, buf: &mut [u8]) -> usb_device::Result<usize> {
        self.0.read(ep_addr, buf)
    }
    fn set_stalled(&self, ep_addr: EndpointAddress, stalled: bool) {
        self.0.set_stalled(ep_addr, stalled)
    }
    fn is_stalled(&self, ep_addr: EndpointAddress) -> bool {
        self.0.is_stalled(ep_addr)
    }
    fn suspend(&self) {
        self.0.suspend()
    }
    fn resume(&self) {
        self.0.resume()
    }
    fn poll(&self) -> PollResult {
        self.0.poll()
    }
    fn force_reset(&self) -> usb_device::Result<()> {
        self.0.force_reset()
    }
}

struct Usb {
    dev: UsbDevice<'static, Bus>,
    serial: SerialPort<'static, Bus>,
    /// DTR at the last poll (the 1200-baud touch is its fall)
    dtr: bool,
}

static mut BUS: MaybeUninit<UsbBusAllocator<Bus>> = MaybeUninit::uninit();
static mut USB: Option<Usb> = None;
/// The serial number string: the chip's FICR.DEVICEID in hex.
static mut SERIAL_NUMBER: [u8; 16] = [b'0'; 16];

/// Starts the USB device (the 32 MHz crystal must run). `false` if there's no
/// USB power (VBUS), e.g. on a battery: no console then.
pub fn init() -> bool {
    // SAFETY: POWER's status, FICR's ID; then the statics, before TIMER1
    // (the only other user) is started
    unsafe {
        let power = &*pac::POWER::ptr();
        // USBREGSTATUS: VBUS detected (bit 0). Its bit 1 (the USB
        // regulator ready) only comes once the USBD is enabled: the
        // regulator starts with it (measured: 0x1 for a second before)
        let start = crate::clock::now_us();
        while power.usbregstatus.read().bits() & 1 == 0 {
            if crate::clock::now_us() - start > 100_000 {
                crate::diag::mark("usb: no VBUS");
                return false;
            }
        }
        let ficr = &*pac::FICR::ptr();
        let id =
            (ficr.deviceid[1].read().bits() as u64) << 32 | ficr.deviceid[0].read().bits() as u64;
        let sn = &mut *core::ptr::addr_of_mut!(SERIAL_NUMBER);
        for (i, c) in sn.iter_mut().enumerate() {
            *c = b"0123456789ABCDEF"[(id >> (60 - 4 * i)) as usize & 0xF];
        }
        let serial_number = core::str::from_utf8_unchecked(sn);
        let bus =
            (*core::ptr::addr_of_mut!(BUS)).write(UsbBusAllocator::new(Bus(Usbd::new(UsbdRegs))));
        let serial = SerialPort::new(bus);
        let dev = UsbDeviceBuilder::new(bus, VID_PID)
            .strings(&[StringDescriptors::default()
                .manufacturer("micropython-rs")
                .product("micropython-rs nRF52840")
                .serial_number(serial_number)])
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
    }
    true
}

/// The USB stack's turn: from TIMER1's interrupt only.
pub fn poll() {
    // SAFETY: only TIMER1's interrupt runs this, and it doesn't nest
    let Some(usb) = (unsafe { (*core::ptr::addr_of_mut!(USB)).as_mut() }) else {
        return;
    };
    usb.dev.poll(&mut [&mut usb.serial]);
    let state = usb.dev.state();
    // The flight recorder: each new device state, once per boot
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    let bit = 1 << state as usize;
    if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        crate::diag::mark_fmt(format_args!(
            "usb {} ms: {}",
            crate::clock::now_ms(),
            match state {
                UsbDeviceState::Default => "default (reset by the PC)",
                UsbDeviceState::Addressed => "addressed",
                UsbDeviceState::Configured => "configured",
                UsbDeviceState::Suspend => "suspended",
            }
        ));
    }
    let configured = state == UsbDeviceState::Configured;
    // The safety net: a PC started enumerating (it reset the bus) but the
    // device wasn't configured within 20 s of boot: back to the UF2
    // bootloader, so new firmware can be flashed without shorting RST. A
    // USB charger never resets the bus, so a board on one keeps running.
    static EVER_CONFIGURED: AtomicBool = AtomicBool::new(false);
    if configured {
        EVER_CONFIGURED.store(true, Ordering::Relaxed);
    } else if RESET_SEEN.load(Ordering::Relaxed)
        && !EVER_CONFIGURED.load(Ordering::Relaxed)
        && crate::clock::now_ms() > 20_000
    {
        crate::diag::mark("usb: not configured 20 s after boot: to the bootloader");
        enter_bootloader();
    }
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

/// Runs the USB poll now (output is waiting): pends TIMER1's interrupt.
pub fn kick() {
    cortex_m::peripheral::NVIC::pend(pac::Interrupt::TIMER1);
}

/// TIMER1: the USB poll's 1 ms tick (16 MHz / 16, CC[0] = 1000, cleared by
/// the COMPARE0_CLEAR short), at the lowest priority.
pub fn start_tick() {
    // SAFETY: TIMER1's configuration while stopped, at boot; then its
    // interrupt (`TIMER1` below runs the poll)
    unsafe {
        let t = &*pac::TIMER1::ptr();
        t.tasks_stop.write(|w| w.bits(1));
        t.mode.write(|w| w.bits(0));
        t.bitmode.write(|w| w.bits(3));
        t.prescaler.write(|w| w.bits(4));
        t.cc[0].write(|w| w.bits(1000));
        t.shorts.write(|w| w.bits(1)); // COMPARE0_CLEAR
        t.events_compare[0].write(|w| w.bits(0));
        t.intenset.write(|w| w.bits(1 << 16));
        t.tasks_clear.write(|w| w.bits(1));
        t.tasks_start.write(|w| w.bits(1));
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::TIMER1);
    }
}

#[interrupt]
fn TIMER1() {
    // SAFETY: clears the tick's event (read back, so the clear has reached
    // the peripheral before the handler returns: no second entry)
    unsafe {
        let t = &*pac::TIMER1::ptr();
        t.events_compare[0].write(|w| w.bits(0));
        let _ = t.events_compare[0].read().bits();
    }
    poll();
}

/// Resets into the UF2 bootloader (its USB drive).
pub fn enter_bootloader() -> ! {
    // SAFETY: GPREGRET is a retained register the bootloader reads at reset
    unsafe {
        (*pac::POWER::ptr())
            .gpregret
            .write(|w| w.bits(DFU_MAGIC_UF2_RESET))
    };
    cortex_m::peripheral::SCB::sys_reset()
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

/// Output bytes dropped (no terminal open, or one that stopped reading).
pub fn dropped() -> usize {
    DROPPED.load(Ordering::Relaxed)
}

fn put(byte: u8) {
    // No terminal: dropped, as on MicroPython's USB ports (see `poll`)
    if !OPEN.load(Ordering::Relaxed) {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if TX.push(byte) {
        return;
    }
    // Full: wait for the PC while a terminal has the port open
    kick();
    let start = cortex_m::peripheral::DWT::cycle_count();
    while OPEN.load(Ordering::Relaxed)
        && cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start) < WRITE_TIMEOUT_CYCLES
    {
        if TX.push(byte) {
            return;
        }
    }
    DROPPED.fetch_add(1, Ordering::Relaxed);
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
    let start = cortex_m::peripheral::DWT::cycle_count();
    while TX.len() > 0
        && OPEN.load(Ordering::Relaxed)
        && cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start) < ms * 64_000
    {
        kick();
    }
}
