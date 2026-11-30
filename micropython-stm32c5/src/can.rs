//! CAN and CAN FD on the STM32C5's two FDCAN controllers (Bosch M_CAN, as
//! on the STM32G4 and H5), by register. EXPERIMENTAL: written from ST's
//! stm32c5a3xx.h and HAL (stm32c5xx_hal_fdcan.c, BSD-3-Clause) without a
//! board; checked only in tools/emulate.py's FDCAN model.
//!
//! - Bus 1: FDCAN1 (0x4000A400) on D11 (PB8, RX) and D12 (PB9, TX), AF9,
//!   logic level (an external transceiver). Bus 2: FDCAN2 (0x4000A800) on
//!   PB5 (RX) and PB13 (TX), AF9, through the XIAO's TCAN3403-Q1 to its
//!   CAN_H/CAN_L pads; its standby pin (PB14, D18) is driven low while the
//!   bus runs.
//! - Kernel clock: PCLK1, 48 MHz (CCIPR1.FDCANSEL = 0 after reset; the
//!   FDCAN_CONFIG divider CKDIV left at /1). Bit timing from it: nominal
//!   up to 1 Mbit/s (87.5 % sample point, 80 % at 800 kbit/s and up), data
//!   up to 8 Mbit/s (75 %, with transmitter delay compensation above
//!   1 Mbit/s); a rate that 48 MHz doesn't divide into exactly is refused.
//! - Message RAM (SRAMCAN, 0x4000AC00; FDCAN2's 0x350 bytes after
//!   FDCAN1's): 28 standard and 8 extended filters, Rx FIFO 0 and 1 (3
//!   elements of 72 bytes), the Tx event FIFO (3), the Tx queue (3). No
//!   filters are set: every frame goes to Rx FIFO 0 (RXGFC ANFS/ANFE = 0).
//! - Polled (no interrupt): `recv` waits on Rx FIFO 0's fill level.

use micropython_rs::Error;

use crate::clock;
use crate::gpio;

const SRAMCAN: usize = 0x4000_AC00;
const RAM_SIZE: usize = 0x350;
// Offsets in an instance's message RAM (ST's HAL: FLSSA 0, FLESA, RF0SA, ...)
const RF0SA: usize = 28 * 4 + 8 * 8; // 0x0B0
const RF1SA: usize = RF0SA + 3 * 72; // 0x188
const TEFSA: usize = RF1SA + 3 * 72; // 0x260
const TFQSA: usize = TEFSA + 3 * 8; // 0x278
const ELEMENT: usize = 72;

// Registers (FDCAN_GlobalTypeDef)
const CCCR: usize = 0x018;
const NBTP: usize = 0x01C;
const DBTP: usize = 0x00C;
const TEST: usize = 0x010;
const ECR: usize = 0x040;
const PSR: usize = 0x044;
const TDCR: usize = 0x048;
const IR: usize = 0x050;
const IE: usize = 0x054;
const RXGFC: usize = 0x080;
const RXF0S: usize = 0x090;
const RXF0A: usize = 0x094;
const TXBC: usize = 0x0C0;
const TXFQS: usize = 0x0C4;
const TXBRP: usize = 0x0C8;
const TXBAR: usize = 0x0CC;
const TXBCR: usize = 0x0D0;

const CCCR_INIT: u32 = 1;
const CCCR_CCE: u32 = 1 << 1;
const CCCR_MON: u32 = 1 << 5;
const CCCR_TEST: u32 = 1 << 7;
const CCCR_FDOE: u32 = 1 << 8;
const CCCR_BRSE: u32 = 1 << 9;
const TEST_LBCK: u32 = 1 << 4;
const DBTP_TDC: u32 = 1 << 23;

/// RCC_APB1HENR (RCC 0x44020C00 + 0xA0): FDCANEN, bit 9 (both instances).
const RCC_APB1HENR: *mut u32 = 0x4402_0CA0 as *mut u32;
const KERNEL_HZ: u32 = crate::clock::CPU_HZ;

pub const NORMAL: i64 = 0;
/// The frames go out on the bus and come back (TEST.LBCK).
pub const LOOPBACK: i64 = 1;
/// Listen only (CCCR.MON: no ACKs, nothing sent).
pub const SILENT: i64 = 2;
/// Inside the controller only (LBCK + MON): no bus or transceiver needed.
pub const SILENT_LOOPBACK: i64 = 3;

/// Frame flags (`can_send`, `can_recv`).
pub const EXT: i64 = 1;
pub const RTR: i64 = 2;
pub const FDF: i64 = 4;
pub const BRS: i64 = 8;

struct Bus {
    regs: usize,
    ram: usize,
    rx: i64,
    tx: i64,
}

const BUSES: [Bus; 2] = [
    Bus {
        regs: 0x4000_A400,
        ram: SRAMCAN,
        rx: 24, // PB8
        tx: 25, // PB9
    },
    Bus {
        regs: 0x4000_A800,
        ram: SRAMCAN + RAM_SIZE,
        rx: 21, // PB5
        tx: 29, // PB13
    },
];
/// The CAN transceiver's standby (FDCAN2's): PB14, high = standby.
const STB: i64 = 30;

/// The buses started (`init`), and frames lost to a full Rx FIFO 0.
static mut RUNNING: [bool; 2] = [false; 2];
static mut LOST: [u32; 2] = [0; 2];

fn bus(n: i64) -> Result<(usize, &'static Bus), Error> {
    match n {
        1 | 2 => Ok(((n - 1) as usize, &BUSES[(n - 1) as usize])),
        _ => Err(Error::ValueError),
    }
}

fn rd(a: usize) -> u32 {
    // SAFETY: an FDCAN register or a word of its message RAM
    unsafe { (a as *const u32).read_volatile() }
}
fn wr(a: usize, v: u32) {
    // SAFETY: as rd
    unsafe { (a as *mut u32).write_volatile(v) }
}

fn running(i: usize) -> bool {
    // SAFETY: only the interpreter's thread uses the CAN state
    unsafe { (*core::ptr::addr_of!(RUNNING))[i] }
}

/// Waits until `cond` holds, at most `ms`.
fn wait(ms: u64, mut cond: impl FnMut() -> bool) -> bool {
    let until = clock::now_ms() + ms;
    loop {
        if cond() {
            return true;
        }
        if clock::now_ms() >= until {
            return false;
        }
    }
}

/// (prescaler, tseg1, tseg2) for `rate` from the kernel clock: the
/// smallest prescaler whose time quanta per bit, `n`, fit `n_max` and
/// divide exactly; tseg1 places the sample point at `sp_permille`.
pub fn timing(
    rate: u32,
    brp_max: u32,
    n_min: u32,
    n_max: u32,
    tseg1_max: u32,
    tseg2_max: u32,
    sp_permille: u32,
) -> Option<(u32, u32, u32)> {
    if rate == 0 {
        return None;
    }
    for brp in 1..=brp_max {
        let per_bit = brp.checked_mul(rate)?;
        if !KERNEL_HZ.is_multiple_of(per_bit) {
            continue;
        }
        let n = KERNEL_HZ / per_bit;
        if n < n_min || n > n_max {
            continue;
        }
        // n = 1 (sync) + tseg1 + tseg2
        let tseg1 = ((n * sp_permille + 500) / 1000)
            .saturating_sub(1)
            .clamp(1, tseg1_max);
        let tseg2 = n - 1 - tseg1;
        if (1..=tseg2_max).contains(&tseg2) {
            return Some((brp, tseg1, tseg2));
        }
    }
    None
}

/// Starts bus `n` (1 or 2): `bitrate` (nominal), `data_bitrate` (0:
/// classic CAN only; else CAN FD with bit rate switching up to it).
pub fn init(n: i64, mode: i64, bitrate: u32, data_bitrate: u32) -> Result<(), Error> {
    let (i, b) = bus(n)?;
    if !(NORMAL..=SILENT_LOOPBACK).contains(&mode) {
        return Err(Error::ValueError);
    }
    let sp = if bitrate >= 800_000 { 800 } else { 875 };
    // NBTP: NBRP 9 bits, NTSEG1 8, NTSEG2 7 (each stored as the value - 1)
    let (nbrp, ntseg1, ntseg2) =
        timing(bitrate, 512, 8, 1 + 256 + 128, 256, 128, sp).ok_or(Error::ValueError)?;
    let data = if data_bitrate > 0 {
        // DBTP: DBRP 5 bits, DTSEG1 5, DTSEG2 4
        Some(timing(data_bitrate, 32, 4, 1 + 32 + 16, 32, 16, 750).ok_or(Error::ValueError)?)
    } else {
        None
    };
    // SAFETY: RCC_APB1HENR, read-modify-write of FDCANEN, read back
    unsafe {
        RCC_APB1HENR.write_volatile(RCC_APB1HENR.read_volatile() | 1 << 9);
        let _ = RCC_APB1HENR.read_volatile();
    }
    gpio::alternate(b.rx, 9, 1)?;
    gpio::alternate(b.tx, 9, 0)?;
    let r = b.regs;
    // Configuration: INIT, then CCE (the protected registers writable)
    wr(r + CCCR, rd(r + CCCR) | CCCR_INIT);
    if !wait(10, || rd(r + CCCR) & CCCR_INIT != 0) {
        return Err(Error::IoError);
    }
    wr(r + CCCR, CCCR_INIT | CCCR_CCE);
    let mut cccr = CCCR_INIT | CCCR_CCE;
    if data.is_some() {
        cccr |= CCCR_FDOE | CCCR_BRSE;
    }
    if mode == SILENT || mode == SILENT_LOOPBACK {
        cccr |= CCCR_MON;
    }
    if mode == LOOPBACK || mode == SILENT_LOOPBACK {
        cccr |= CCCR_TEST;
    }
    wr(r + CCCR, cccr);
    wr(r + TEST, if cccr & CCCR_TEST != 0 { TEST_LBCK } else { 0 });
    let nsjw = ntseg2.min(128);
    wr(
        r + NBTP,
        (nsjw - 1) << 25 | (nbrp - 1) << 16 | (ntseg1 - 1) << 8 | (ntseg2 - 1),
    );
    if let Some((dbrp, dtseg1, dtseg2)) = data {
        let dsjw = dtseg2.min(16);
        let mut dbtp = (dbrp - 1) << 16 | (dtseg1 - 1) << 8 | (dtseg2 - 1) << 4 | (dsjw - 1);
        if data_bitrate > 1_000_000 {
            // Transmitter delay compensation: the secondary sample point at
            // the data phase's sample point (TDCO, in kernel clocks)
            dbtp |= DBTP_TDC;
            wr(r + TDCR, ((dtseg1 + 1) * dbrp).min(127) << 8);
        }
        wr(r + DBTP, dbtp);
    }
    // The message RAM cleared; no filters, everything to Rx FIFO 0
    for off in (0..RAM_SIZE).step_by(4) {
        wr(b.ram + off, 0);
    }
    wr(r + RXGFC, 0);
    wr(r + TXBC, 0); // Tx FIFO mode
    wr(r + IE, 0);
    wr(r + IR, u32::MAX);
    if n == 2 {
        // The transceiver on (standby low)
        gpio::output(STB, false)?;
    }
    // Running: INIT off (CCE clears with it)
    wr(r + CCCR, cccr & !(CCCR_INIT | CCCR_CCE));
    if !wait(10, || rd(r + CCCR) & CCCR_INIT == 0) {
        return Err(Error::IoError);
    }
    // SAFETY: only the interpreter's thread uses the CAN state
    unsafe {
        (*core::ptr::addr_of_mut!(RUNNING))[i] = true;
        (*core::ptr::addr_of_mut!(LOST))[i] = 0;
    }
    Ok(())
}

/// Stops bus `n`: INIT (off the bus), pending frames cancelled, the
/// transceiver to standby.
pub fn deinit(n: i64) -> Result<(), Error> {
    let (i, b) = bus(n)?;
    if running(i) {
        wr(b.regs + TXBCR, 0x7);
        wr(b.regs + CCCR, rd(b.regs + CCCR) | CCCR_INIT);
        if n == 2 {
            gpio::output(STB, true)?;
        }
    }
    // SAFETY: only the interpreter's thread uses the CAN state
    unsafe { (*core::ptr::addr_of_mut!(RUNNING))[i] = false };
    Ok(())
}

/// CAN FD's data lengths for DLC 9-15.
const FD_LEN: [usize; 7] = [12, 16, 20, 24, 32, 48, 64];

fn dlc_for(len: usize, fd: bool) -> Option<u32> {
    match len {
        0..=8 => Some(len as u32),
        _ if !fd => None,
        _ => FD_LEN.iter().position(|&l| l >= len).map(|p| 9 + p as u32),
    }
}

fn len_of(dlc: u32, fd: bool) -> usize {
    match dlc {
        0..=8 => dlc as usize,
        _ if !fd => 8,
        _ => FD_LEN[(dlc - 9) as usize],
    }
}

/// Queues a frame on bus `n`; waits up to `timeout_ms` for room in the Tx
/// queue (3 frames), then for the frame to be sent if `timeout_ms` > 0.
pub fn send(n: i64, id: u32, data: &[u8], flags: i64, timeout_ms: u64) -> Result<(), Error> {
    let (i, b) = bus(n)?;
    if !running(i) {
        return Err(Error::IoError);
    }
    let (ext, rtr, fd, brs) = (
        flags & EXT != 0,
        flags & RTR != 0,
        flags & FDF != 0,
        flags & BRS != 0,
    );
    if id > if ext { 0x1FFF_FFFF } else { 0x7FF } || (rtr && fd) || (brs && !fd) {
        return Err(Error::ValueError);
    }
    if fd && rd(b.regs + CCCR) & CCCR_FDOE == 0 {
        return Err(Error::ValueError); // CAN FD frames need data_baudrate
    }
    let dlc = dlc_for(data.len(), fd).ok_or(Error::ValueError)?;
    let r = b.regs;
    // TXFQS.TFQF (bit 21): the queue is full
    if !wait(timeout_ms.max(1), || rd(r + TXFQS) & 1 << 21 == 0) {
        return Err(Error::IoError);
    }
    let idx = (rd(r + TXFQS) >> 16) & 0x3;
    let e = b.ram + TFQSA + idx as usize * ELEMENT;
    let t0 = if ext { id | 1 << 30 } else { id << 18 } | (rtr as u32) << 29;
    let t1 = dlc << 16 | (brs as u32) << 20 | (fd as u32) << 21;
    wr(e, t0);
    wr(e + 4, t1);
    // The payload, padded with 0 to the DLC's length
    let len = len_of(dlc, fd);
    for w in 0..len.div_ceil(4) {
        let mut word = [0u8; 4];
        for (k, byte) in word.iter_mut().enumerate() {
            *byte = data.get(4 * w + k).copied().unwrap_or(0);
        }
        wr(e + 8 + 4 * w, u32::from_le_bytes(word));
    }
    wr(r + TXBAR, 1 << idx);
    if timeout_ms > 0 && !wait(timeout_ms, || rd(r + TXBRP) & 1 << idx == 0) {
        // Not sent (no ACK: no other node, or no transceiver): cancelled
        wr(r + TXBCR, 1 << idx);
        return Err(Error::IoError);
    }
    Ok(())
}

pub struct Frame {
    pub id: u32,
    pub flags: i64,
    /// The filter that matched (`fmi`): none are set, so always 0
    pub filter: u32,
    pub len: usize,
}

/// The next frame from bus `n`'s Rx FIFO 0 (its data into `buf`, 64
/// bytes), waiting up to `timeout_ms` (Ctrl-C stops it).
pub fn recv(n: i64, buf: &mut [u8; 64], timeout_ms: u64) -> Result<Frame, Error> {
    let (i, b) = bus(n)?;
    if !running(i) {
        return Err(Error::IoError);
    }
    let r = b.regs;
    let until = clock::now_ms() + timeout_ms;
    loop {
        let s = rd(r + RXF0S);
        if s & 1 << 25 != 0 {
            // RF0L: a frame was lost (the FIFO was full); IR.RF0L cleared
            // SAFETY: only the interpreter's thread uses the CAN state
            unsafe { (*core::ptr::addr_of_mut!(LOST))[i] += 1 };
            wr(r + IR, 1 << 2);
        }
        if s & 0xF != 0 {
            let gi = (s >> 8) & 0x3;
            let e = b.ram + RF0SA + gi as usize * ELEMENT;
            let (r0, r1) = (rd(e), rd(e + 4));
            let ext = r0 & 1 << 30 != 0;
            let fd = r1 & 1 << 21 != 0;
            let id = if ext {
                r0 & 0x1FFF_FFFF
            } else {
                (r0 >> 18) & 0x7FF
            };
            let mut flags = 0;
            if ext {
                flags |= EXT;
            }
            if r0 & 1 << 29 != 0 && !fd {
                flags |= RTR;
            }
            if fd {
                flags |= FDF;
            }
            if r1 & 1 << 20 != 0 {
                flags |= BRS;
            }
            let len = if flags & RTR != 0 {
                0
            } else {
                len_of((r1 >> 16) & 0xF, fd)
            };
            for w in 0..len.div_ceil(4) {
                let word = rd(e + 8 + 4 * w).to_le_bytes();
                for k in 0..4 {
                    if 4 * w + k < len {
                        buf[4 * w + k] = word[k];
                    }
                }
            }
            wr(r + RXF0A, gi);
            return Ok(Frame {
                id,
                flags,
                filter: (r1 >> 24) & 0x7F,
                len,
            });
        }
        if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
            return Err(Error::Interrupted);
        }
        if clock::now_ms() >= until {
            return Err(Error::IoError);
        }
    }
}

/// Frames waiting in bus `n`'s Rx FIFO 0.
pub fn any(n: i64) -> Result<u32, Error> {
    let (i, b) = bus(n)?;
    Ok(if running(i) {
        rd(b.regs + RXF0S) & 0xF
    } else {
        0
    })
}

/// (state, TEC, REC, last error code, frames pending in the Tx queue,
/// frames lost): state 0 stopped, 1 error active, 2 warning, 3 passive,
/// 4 bus off (MicroPython's CAN.STOPPED ... CAN.BUS_OFF).
pub fn state(n: i64) -> Result<[i64; 6], Error> {
    let (i, b) = bus(n)?;
    if !running(i) {
        return Ok([0, 0, 0, 0, 0, 0]);
    }
    let (psr, ecr, pending) = (rd(b.regs + PSR), rd(b.regs + ECR), rd(b.regs + TXBRP) & 0x7);
    let st = if psr & 1 << 7 != 0 {
        4
    } else if psr & 1 << 5 != 0 {
        3
    } else if psr & 1 << 6 != 0 {
        2
    } else {
        1
    };
    // SAFETY: only the interpreter's thread uses the CAN state
    let lost = unsafe { (*core::ptr::addr_of!(LOST))[i] };
    Ok([
        st,
        (ecr & 0xFF) as i64,
        ((ecr >> 8) & 0x7F) as i64,
        (psr & 0x7) as i64,
        pending.count_ones() as i64,
        lost as i64,
    ])
}
