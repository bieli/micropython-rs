//! The board's Ethernet chip, a WIZnet W5500: it does TCP, UDP and ARP
//! itself in 8 hardware sockets (32 KB of buffers), so the RP2040 only
//! talks SPI to it and keeps no IP stack. On SPI0 (the PL022 at its
//! registers): GP16 MISO, GP18 SCK, GP19 MOSI; GP17 chip select, GP20 reset
//! (GP21, its interrupt, isn't used: the sockets are polled).
//!
//! A W5500 SPI frame: a 16-bit address, a control byte (the block: common
//! registers 0, socket n's registers 4n+1, its TX buffer 4n+2, RX buffer
//! 4n+3; write bit 2; variable length) and the data, between CS low and
//! high. On top: DHCP, DNS and NTP clients (UDP), and TCP connections for
//! HTTP (`board.rs`'s lan_* functions, the frozen network/urequests).

use micropython_rs::Error;

use crate::clock;
use crate::hw;

const SPI0: usize = 0x4003_C000;
const IO_BANK0: usize = 0x4001_4000;
const PADS_BANK0: usize = 0x4001_C000;
const RESETS: usize = 0x4000_C000;

const MISO: u32 = 16;
const CS: u32 = 17;
const SCK: u32 = 18;
const MOSI: u32 = 19;
const RST: u32 = 20;

fn read(addr: usize) -> u32 {
    // SAFETY: SPI0's, IO_BANK0's, PADS_BANK0's and RESETS' registers, which
    // only this module touches for these pins
    unsafe { (addr as *const u32).read_volatile() }
}
fn write(addr: usize, v: u32) {
    // SAFETY: as `read`
    unsafe { (addr as *mut u32).write_volatile(v) }
}

// ---- SPI ---------------------------------------------------------------------------

fn spi_init() {
    // SPI0 out of reset (RESETS bit 16)
    write(RESETS + 0x3000, 1 << 16);
    while read(RESETS + 0x08) & 1 << 16 == 0 {}
    // 125 MHz / 8 = 15.6 MHz, mode 0, 8 bits: SSPCPSR = 8, SSPCR0 DSS = 7
    write(SPI0 + 0x04, 0); // CR1: off
    write(SPI0 + 0x10, 8);
    write(SPI0, 7);
    write(SPI0 + 0x04, 1 << 1); // CR1: SSE
    for p in [MISO, SCK, MOSI] {
        // Pads: IE, 8 mA, the input (MISO) with a pull-up; function 1 (SPI)
        write(
            PADS_BANK0 + 4 + 4 * p as usize,
            1 << 6 | 2 << 4 | 1 << 3 | 1 << 1 | 1,
        );
        write(IO_BANK0 + 8 * p as usize + 4, 1);
    }
}

/// One byte out, one in.
fn spi_byte(b: u8) -> u8 {
    // SSPSR: TNF (1), RNE (2)
    while read(SPI0 + 0x0C) & 1 << 1 == 0 {}
    write(SPI0 + 0x08, b as u32);
    while read(SPI0 + 0x0C) & 1 << 2 == 0 {}
    read(SPI0 + 0x08) as u8
}

const COMMON: u8 = 0;

fn sock_reg(n: u8) -> u8 {
    4 * n + 1
}
fn sock_tx(n: u8) -> u8 {
    4 * n + 2
}
fn sock_rx(n: u8) -> u8 {
    4 * n + 3
}

fn frame(addr: u16, block: u8, write_: bool) {
    hw::set(CS, false);
    spi_byte((addr >> 8) as u8);
    spi_byte(addr as u8);
    spi_byte(block << 3 | (write_ as u8) << 2);
}

fn read_buf(addr: u16, block: u8, buf: &mut [u8]) {
    frame(addr, block, false);
    for b in buf.iter_mut() {
        *b = spi_byte(0);
    }
    hw::set(CS, true);
}

fn write_buf(addr: u16, block: u8, data: &[u8]) {
    frame(addr, block, true);
    for &b in data {
        spi_byte(b);
    }
    hw::set(CS, true);
}

fn read8(addr: u16, block: u8) -> u8 {
    let mut b = [0u8];
    read_buf(addr, block, &mut b);
    b[0]
}
fn write8(addr: u16, block: u8, v: u8) {
    write_buf(addr, block, &[v]);
}
/// A 16-bit register the chip updates by itself: read until two reads
/// agree (the datasheet's advice for TX_FSR and RX_RSR).
fn read16(addr: u16, block: u8) -> u16 {
    loop {
        let mut a = [0u8; 2];
        let mut b = [0u8; 2];
        read_buf(addr, block, &mut a);
        read_buf(addr, block, &mut b);
        if a == b {
            return u16::from_be_bytes(a);
        }
    }
}
fn write16(addr: u16, block: u8, v: u16) {
    write_buf(addr, block, &v.to_be_bytes());
}

// ---- the chip --------------------------------------------------------------------

// Common registers
const GAR: u16 = 0x0001;
const SUBR: u16 = 0x0005;
const SHAR: u16 = 0x0009;
const SIPR: u16 = 0x000F;
const PHYCFGR: u16 = 0x002E;
const VERSIONR: u16 = 0x0039;
// Socket registers
const SN_MR: u16 = 0x0000;
const SN_CR: u16 = 0x0001;
const SN_IR: u16 = 0x0002;
const SN_SR: u16 = 0x0003;
const SN_PORT: u16 = 0x0004;
const SN_DIPR: u16 = 0x000C;
const SN_DPORT: u16 = 0x0010;
const SN_TX_FSR: u16 = 0x0020;
const SN_TX_WR: u16 = 0x0024;
const SN_RX_RSR: u16 = 0x0026;
const SN_RX_RD: u16 = 0x0028;
const SN_KPALVTR: u16 = 0x002F;
/// The first socket for scripts: 0-2 are DHCP's, DNS's and NTP's.
pub const FIRST_USER: u8 = 3;

// Socket commands, states
const CR_OPEN: u8 = 0x01;
const CR_LISTEN: u8 = 0x02;
const CR_CONNECT: u8 = 0x04;
const CR_DISCON: u8 = 0x08;
const CR_CLOSE: u8 = 0x10;
const CR_SEND: u8 = 0x20;
const CR_RECV: u8 = 0x40;
const SR_CLOSED: u8 = 0x00;
const SR_UDP: u8 = 0x22;
const SR_INIT: u8 = 0x13;
const SR_LISTEN: u8 = 0x14;
const SR_ESTABLISHED: u8 = 0x17;
const SR_CLOSE_WAIT: u8 = 0x1C;
const IR_SEND_OK: u8 = 0x10;
const IR_TIMEOUT: u8 = 0x08;

/// A server socket's connection (`W5500::connection`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// Closed: it has to listen again.
    None,
    Listening,
    /// On the way up or down.
    Changing,
    Open,
    /// The peer has closed its side (its last bytes may still wait).
    PeerClosed,
}

/// The W5500's state: whether it answered, our addresses.
pub struct W5500 {
    pub mac: [u8; 6],
    /// IP, netmask, gateway, DNS
    pub addr: [[u8; 4]; 4],
    pub active: bool,
    next_port: u16,
}

impl W5500 {
    pub const fn new() -> Self {
        Self {
            mac: [0; 6],
            addr: [[0; 4]; 4],
            active: false,
            next_port: 49152,
        }
    }

    /// Resets and sets up the chip; `IoError` if it doesn't answer.
    pub fn start(&mut self) -> Result<(), Error> {
        spi_init();
        for p in [CS, RST] {
            let _ = hw::pin_mode(p, hw::OUT);
        }
        hw::set(CS, true);
        hw::set(RST, false);
        clock::delay_us(1000);
        hw::set(RST, true);
        clock::delay_us(60_000);
        if read8(VERSIONR, COMMON) != 0x04 {
            return Err(Error::IoError);
        }
        // A locally administered MAC from the flash's unique ID
        let id = hw::flash_unique_id();
        self.mac = [0x02, id[3], id[4], id[5], id[6], id[7]];
        write_buf(SHAR, COMMON, &self.mac);
        self.apply_addresses();
        self.active = true;
        Ok(())
    }

    pub fn stop(&mut self) {
        if self.active {
            hw::set(RST, false);
        }
        self.active = false;
    }

    /// PHYCFGR: LNK (0) up, SPD (1) 100 Mb/s, DPX (2) full duplex.
    pub fn link(&self) -> (bool, u32, bool) {
        let p = read8(PHYCFGR, COMMON);
        (p & 1 != 0, if p & 2 != 0 { 100 } else { 10 }, p & 4 != 0)
    }

    pub fn apply_addresses(&self) {
        write_buf(SIPR, COMMON, &self.addr[0]);
        write_buf(SUBR, COMMON, &self.addr[1]);
        write_buf(GAR, COMMON, &self.addr[2]);
    }

    fn port(&mut self) -> u16 {
        self.next_port = if self.next_port >= 65000 {
            49152
        } else {
            self.next_port + 1
        };
        self.next_port
    }

    // ---- sockets ---------------------------------------------------------------

    fn command(&self, n: u8, cmd: u8) {
        write8(SN_CR, sock_reg(n), cmd);
        // The chip clears Sn_CR once it took the command
        while read8(SN_CR, sock_reg(n)) != 0 {}
    }

    pub fn close(&self, n: u8) {
        self.command(n, CR_CLOSE);
        write8(SN_IR, sock_reg(n), 0xFF);
    }

    /// Opens socket `n` as UDP (mode 2) or TCP (1) on a local port.
    fn open(&mut self, n: u8, mode: u8, local_port: u16) -> Result<(), Error> {
        self.close(n);
        write8(SN_MR, sock_reg(n), mode);
        write16(SN_PORT, sock_reg(n), local_port);
        self.command(n, CR_OPEN);
        let want = if mode == 2 { SR_UDP } else { SR_INIT };
        if read8(SN_SR, sock_reg(n)) != want {
            self.close(n);
            return Err(Error::IoError);
        }
        Ok(())
    }

    /// Queues `data` in the socket's TX buffer and sends it.
    fn send(&self, n: u8, data: &[u8]) -> Result<(), Error> {
        let start = clock::now_us();
        while (read16(SN_TX_FSR, sock_reg(n)) as usize) < data.len() {
            if clock::now_us() - start > 2_000_000 {
                return Err(Error::IoError);
            }
        }
        let wr = read16(SN_TX_WR, sock_reg(n));
        write_buf(wr, sock_tx(n), data);
        write16(SN_TX_WR, sock_reg(n), wr.wrapping_add(data.len() as u16));
        write8(SN_IR, sock_reg(n), IR_SEND_OK | IR_TIMEOUT);
        self.command(n, CR_SEND);
        loop {
            let ir = read8(SN_IR, sock_reg(n));
            if ir & IR_SEND_OK != 0 {
                write8(SN_IR, sock_reg(n), IR_SEND_OK);
                return Ok(());
            }
            if ir & IR_TIMEOUT != 0 {
                write8(SN_IR, sock_reg(n), IR_TIMEOUT);
                return Err(Error::IoError); // no ARP reply, or the peer went away
            }
            if read8(SN_SR, sock_reg(n)) == SR_CLOSED {
                return Err(Error::IoError);
            }
        }
    }

    /// Bytes waiting in the socket's RX buffer (a UDP datagram's 8-byte
    /// header too).
    pub fn available(&self, n: u8) -> usize {
        // A 16-bit register the chip may change between its two bytes: read
        // until two reads agree (as the datasheet says)
        let mut last = read16(SN_RX_RSR, sock_reg(n));
        loop {
            let now = read16(SN_RX_RSR, sock_reg(n));
            if now == last {
                return now as usize;
            }
            last = now;
        }
    }

    /// Takes `buf.len()` bytes from the RX buffer (there must be that many).
    pub fn take(&self, n: u8, buf: &mut [u8]) {
        let rd = read16(SN_RX_RD, sock_reg(n));
        read_buf(rd, sock_rx(n), buf);
        write16(SN_RX_RD, sock_reg(n), rd.wrapping_add(buf.len() as u16));
        self.command(n, CR_RECV);
    }

    // ---- UDP -----------------------------------------------------------------------

    fn udp_send(&self, n: u8, ip: [u8; 4], port: u16, data: &[u8]) -> Result<(), Error> {
        write_buf(SN_DIPR, sock_reg(n), &ip);
        write16(SN_DPORT, sock_reg(n), port);
        self.send(n, data)
    }

    /// A datagram into `buf` (cut to its size), waiting `timeout_us`:
    /// (its length, the sender's address and port).
    fn udp_recv(&self, n: u8, buf: &mut [u8], timeout_us: u64) -> Option<(usize, [u8; 4], u16)> {
        let start = clock::now_us();
        while self.available(n) < 8 {
            if clock::now_us() - start > timeout_us {
                return None;
            }
            if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                return None;
            }
        }
        // Each datagram: the sender's IP (4), port (2), the data's length (2)
        let mut head = [0u8; 8];
        self.take(n, &mut head);
        let ip = [head[0], head[1], head[2], head[3]];
        let port = u16::from_be_bytes([head[4], head[5]]);
        let len = u16::from_be_bytes([head[6], head[7]]) as usize;
        let keep = len.min(buf.len());
        self.take(n, &mut buf[..keep]);
        let mut rest = len - keep;
        let mut skip = [0u8; 64];
        while rest > 0 {
            let k = rest.min(skip.len());
            self.take(n, &mut skip[..k]);
            rest -= k;
        }
        Some((keep, ip, port))
    }

    // ---- DHCP ----------------------------------------------------------------------

    /// Gets an address from a DHCP server: DISCOVER, OFFER, REQUEST, ACK
    /// (socket 0, 4 tries of 2 s). The lease isn't renewed (a script that
    /// runs for days asks again).
    pub fn dhcp(&mut self) -> Result<(), Error> {
        if !self.active {
            return Err(Error::IoError);
        }
        // After a reset the PHY negotiates with the other end first (about
        // 2 s): wait up to 5 s for the link
        let start = clock::now_us();
        while !self.link().0 {
            if clock::now_us() - start > 5_000_000 {
                return Err(Error::IoError); // no cable, or the other end is off
            }
            if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
        }
        self.addr = [[0; 4]; 4];
        self.apply_addresses();
        let xid = u32::from_be_bytes([self.mac[2], self.mac[3], self.mac[4], self.mac[5]])
            ^ clock::now_us() as u32;
        self.open(0, 2, 68)?;
        let result = (|| {
            for _ in 0..4 {
                let Some(offer) = self.dhcp_exchange(xid, 1, None)? else {
                    continue;
                };
                if let Some(ack) = self.dhcp_exchange(xid, 3, Some(offer))? {
                    return Ok(ack);
                }
            }
            Err(Error::IoError)
        })();
        self.close(0);
        let lease = result?;
        self.addr = lease;
        self.apply_addresses();
        Ok(())
    }

    /// Sends a DISCOVER (1) or a REQUEST (3, for `offer`) and waits for its
    /// answer, an OFFER (2) or an ACK (5): the addresses it gives (IP,
    /// netmask, router, DNS), and the server's ID in slot 3 until the ACK.
    fn dhcp_exchange(
        &mut self,
        xid: u32,
        kind: u8,
        offer: Option<[[u8; 4]; 4]>,
    ) -> Result<Option<[[u8; 4]; 4]>, Error> {
        let mut p = [0u8; 300];
        p[0] = 1; // BOOTREQUEST
        p[1] = 1; // Ethernet
        p[2] = 6;
        p[4..8].copy_from_slice(&xid.to_be_bytes());
        p[10] = 0x80; // broadcast reply (we have no address yet)
        p[28..34].copy_from_slice(&self.mac);
        p[236..240].copy_from_slice(&[99, 130, 83, 99]); // the magic cookie
        let mut i = 240;
        let mut opt = |p: &mut [u8; 300], code: u8, data: &[u8]| {
            p[i] = code;
            p[i + 1] = data.len() as u8;
            p[i + 2..i + 2 + data.len()].copy_from_slice(data);
            i += 2 + data.len();
        };
        opt(&mut p, 53, &[kind]);
        let mut client_id = [1u8; 7];
        client_id[1..].copy_from_slice(&self.mac);
        opt(&mut p, 61, &client_id);
        opt(&mut p, 12, b"micropython-rs");
        if let Some(o) = offer {
            opt(&mut p, 50, &o[0]); // the address offered
            opt(&mut p, 54, &o[3]); // the server's ID (kept in slot 3)
        }
        opt(&mut p, 55, &[1, 3, 6, 51]); // subnet, router, DNS, lease
        p[i] = 255;
        self.udp_send(0, [255; 4], 67, &p[..i + 1])?;
        let want = if kind == 1 { 2 } else { 5 };
        let deadline = clock::now_us() + 2_000_000;
        let mut reply = [0u8; 576];
        while clock::now_us() < deadline {
            let Some((len, _, _)) =
                self.udp_recv(0, &mut reply, deadline.saturating_sub(clock::now_us()))
            else {
                break;
            };
            let r = &reply[..len];
            if len < 240
                || r[0] != 2
                || r[4..8] != xid.to_be_bytes()
                || r[236..240] != [99, 130, 83, 99]
            {
                continue;
            }
            let mut out = [[0u8; 4]; 4];
            out[0].copy_from_slice(&r[16..20]); // yiaddr
            let (mut msg, mut dns, mut server) = (0, None, None);
            let mut j = 240;
            while j + 1 < len && r[j] != 255 {
                if r[j] == 0 {
                    j += 1;
                    continue;
                }
                let (code, n) = (r[j], r[j + 1] as usize);
                let v = &r[(j + 2).min(len)..(j + 2 + n).min(len)];
                match (code, v.len()) {
                    (53, 1) => msg = v[0],
                    (1, 4) => out[1].copy_from_slice(v),
                    (3, l) if l >= 4 => out[2].copy_from_slice(&v[..4]),
                    (6, l) if l >= 4 => dns = Some([v[0], v[1], v[2], v[3]]),
                    (54, 4) => server = Some([v[0], v[1], v[2], v[3]]),
                    _ => {}
                }
                j += 2 + n;
            }
            if msg == 6 {
                return Ok(None); // NAK: start over
            }
            if msg != want {
                continue;
            }
            out[3] = if want == 2 {
                server.unwrap_or(out[2])
            } else {
                dns.unwrap_or(out[2])
            };
            return Ok(Some(out));
        }
        Ok(None)
    }

    // ---- DNS -----------------------------------------------------------------------

    /// The IPv4 address of `host` (a name, or "a.b.c.d" as it is), from the
    /// DNS server DHCP gave (socket 1).
    pub fn resolve(&mut self, host: &str) -> Result<[u8; 4], Error> {
        if let Some(ip) = parse_ip(host) {
            return Ok(ip);
        }
        if !self.active || self.addr[0] == [0; 4] || host.is_empty() || host.len() > 200 {
            return Err(Error::IoError);
        }
        let port = self.port();
        self.open(1, 2, port)?;
        let result = (|| {
            let mut q = [0u8; 256];
            let id = clock::now_us() as u16;
            q[0..2].copy_from_slice(&id.to_be_bytes());
            q[2] = 1; // recursion desired
            q[5] = 1; // one question
            let mut i = 12;
            for label in host.split('.') {
                if label.is_empty() || label.len() > 63 {
                    return Err(Error::ValueError);
                }
                q[i] = label.len() as u8;
                q[i + 1..i + 1 + label.len()].copy_from_slice(label.as_bytes());
                i += 1 + label.len();
            }
            q[i] = 0;
            q[i + 1..i + 5].copy_from_slice(&[0, 1, 0, 1]); // A, IN
            let qlen = i + 5;
            for _ in 0..3 {
                self.udp_send(1, self.addr[3], 53, &q[..qlen])?;
                let mut r = [0u8; 512];
                let deadline = clock::now_us() + 1_500_000;
                while let Some((len, _, _)) =
                    self.udp_recv(1, &mut r, deadline.saturating_sub(clock::now_us()))
                {
                    if len < 12 || r[0..2] != id.to_be_bytes() {
                        continue;
                    }
                    if let Some(ip) = dns_answer(&r[..len], qlen) {
                        return Ok(ip);
                    }
                    return Err(Error::IoError); // no such name
                }
            }
            Err(Error::IoError)
        })();
        self.close(1);
        result
    }

    // ---- NTP -----------------------------------------------------------------------

    /// Microseconds since 2000-01-01 (UTC) from an NTP server: 3 tries of
    /// `timeout_ms`, since UDP loses packets and some of the pool's servers
    /// answer only part of the queries. Each try looks `host` up again: a
    /// pool's name gives other servers.
    pub fn ntp(&mut self, host: &str, timeout_ms: u32) -> Result<i64, Error> {
        let mut result = Err(Error::IoError);
        for _ in 0..3 {
            let ip = self.resolve(host)?;
            result = self.ntp_query(ip, timeout_ms);
            if result.is_ok() {
                break;
            }
            if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
        }
        result
    }

    /// One query (socket 2, from a port of its own: a late answer to the
    /// try before isn't taken for this one's), half the round trip added.
    fn ntp_query(&mut self, ip: [u8; 4], timeout_ms: u32) -> Result<i64, Error> {
        let port = self.port();
        self.open(2, 2, port)?;
        let result = (|| {
            let mut pkt = [0u8; 48];
            pkt[0] = 0x1B; // version 3, client
            let sent = clock::now_us();
            self.udp_send(2, ip, 123, &pkt)?;
            let mut r = [0u8; 48];
            let (len, _, _) = self
                .udp_recv(2, &mut r, timeout_ms as u64 * 1000)
                .ok_or(Error::IoError)?;
            if len < 48 {
                return Err(Error::IoError);
            }
            let round_trip = (clock::now_us() - sent) as i64;
            let secs = u32::from_be_bytes([r[40], r[41], r[42], r[43]]) as i64;
            let frac = u32::from_be_bytes([r[44], r[45], r[46], r[47]]) as i64;
            // Seconds from 1900 (NTP's epoch) to 2000-01-01; the era wraps in 2036
            const NTP_TO_2000: i64 = 3_155_673_600;
            let secs = if secs >= NTP_TO_2000 {
                secs - NTP_TO_2000
            } else {
                secs + (1 << 32) - NTP_TO_2000
            };
            Ok(secs * 1_000_000 + ((frac * 1_000_000) >> 32) + round_trip / 2)
        })();
        self.close(2);
        result
    }

    // ---- TCP -----------------------------------------------------------------------

    /// Connects socket `n` (3-7: the scripts' sockets) to `ip`:`port`.
    pub fn tcp_connect(
        &mut self,
        n: u8,
        ip: [u8; 4],
        port: u16,
        timeout_ms: u32,
    ) -> Result<(), Error> {
        if !self.active || !(FIRST_USER..8).contains(&n) {
            return Err(Error::ValueError);
        }
        let local = self.port();
        self.open(n, 1, local)?;
        write_buf(SN_DIPR, sock_reg(n), &ip);
        write16(SN_DPORT, sock_reg(n), port);
        write8(SN_IR, sock_reg(n), 0xFF);
        self.command(n, CR_CONNECT);
        let start = clock::now_us();
        loop {
            match read8(SN_SR, sock_reg(n)) {
                SR_ESTABLISHED => return Ok(()),
                SR_CLOSED => break,
                _ => {}
            }
            if read8(SN_IR, sock_reg(n)) & IR_TIMEOUT != 0
                || clock::now_us() - start > timeout_ms as u64 * 1000
            {
                break;
            }
        }
        self.close(n);
        Err(Error::IoError) // refused, or no answer
    }

    /// Socket `n` waits for a connection on `port` (a TCP server).
    pub fn tcp_listen(&mut self, n: u8, port: u16) -> Result<(), Error> {
        if !self.active || !(FIRST_USER..8).contains(&n) {
            return Err(Error::ValueError);
        }
        self.open(n, 1, port)?;
        self.command(n, CR_LISTEN);
        if read8(SN_SR, sock_reg(n)) != SR_LISTEN {
            self.close(n);
            return Err(Error::IoError);
        }
        Ok(())
    }

    /// Waits up to `timeout_us` for a listening socket to take a connection:
    /// the peer's address and port. (The socket itself is the connection
    /// then; the caller listens on another one for the next.)
    pub fn tcp_accept(&self, n: u8, timeout_us: u64) -> Result<([u8; 4], u16), Error> {
        let start = clock::now_us();
        loop {
            match read8(SN_SR, sock_reg(n)) {
                SR_ESTABLISHED | SR_CLOSE_WAIT => {
                    let mut ip = [0u8; 4];
                    read_buf(SN_DIPR, sock_reg(n), &mut ip);
                    return Ok((ip, read16(SN_DPORT, sock_reg(n))));
                }
                SR_CLOSED => return Err(Error::IoError),
                // Listening, or on the way: SYNRECV (0x16), and 0x11 (seen
                // here, not in the datasheet: the W5100's SOCK_ARP, the
                // chip finding the peer's MAC before it answers)
                _ => {}
            }
            if clock::now_us() - start > timeout_us {
                return Err(Error::IoError); // no connection within the timeout
            }
            if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
        }
    }

    // For a server that looks at its sockets in turn and waits for none

    pub fn connection(&self, n: u8) -> Connection {
        match read8(SN_SR, sock_reg(n)) {
            SR_CLOSED | SR_INIT => Connection::None,
            SR_LISTEN => Connection::Listening,
            SR_ESTABLISHED => Connection::Open,
            SR_CLOSE_WAIT => Connection::PeerClosed,
            _ => Connection::Changing,
        }
    }

    /// The connected peer's address.
    pub fn peer(&self, n: u8) -> [u8; 4] {
        let mut ip = [0u8; 4];
        read_buf(SN_DIPR, sock_reg(n), &mut ip);
        ip
    }

    /// The chip asks a silent peer every `units` x 5 s whether it's there,
    /// and closes the socket when it isn't (once something was sent).
    pub fn keep_alive(&self, n: u8, units: u8) {
        write8(SN_KPALVTR, sock_reg(n), units);
    }

    /// The first received bytes, which stay (there must be `buf.len()`).
    pub fn peek(&self, n: u8, buf: &mut [u8]) {
        read_buf(read16(SN_RX_RD, sock_reg(n)), sock_rx(n), buf);
    }

    /// Free bytes in the socket's TX buffer.
    pub fn send_room(&self, n: u8) -> usize {
        read16(SN_TX_FSR, sock_reg(n)) as usize
    }

    /// Starts sending `data` (at most `send_room`); the next only once
    /// `send_done` says so.
    pub fn send_start(&self, n: u8, data: &[u8]) {
        let wr = read16(SN_TX_WR, sock_reg(n));
        write_buf(wr, sock_tx(n), data);
        write16(SN_TX_WR, sock_reg(n), wr.wrapping_add(data.len() as u16));
        write8(SN_IR, sock_reg(n), IR_SEND_OK | IR_TIMEOUT);
        self.command(n, CR_SEND);
    }

    /// Whether `send_start`'s data is out; `IoError` if the peer is gone.
    pub fn send_done(&self, n: u8) -> Result<bool, Error> {
        let ir = read8(SN_IR, sock_reg(n));
        if ir & IR_TIMEOUT != 0 {
            return Err(Error::IoError);
        }
        Ok(ir & IR_SEND_OK != 0)
    }

    /// Starts closing a connection (`connection` tells when it's closed).
    pub fn disconnect(&self, n: u8) {
        self.command(n, CR_DISCON);
    }

    /// Opens socket `n` for UDP on `port` (0: one of ours).
    pub fn udp_bind(&mut self, n: u8, port: u16) -> Result<u16, Error> {
        if !self.active || !(FIRST_USER..8).contains(&n) {
            return Err(Error::ValueError);
        }
        let port = if port == 0 { self.port() } else { port };
        self.open(n, 2, port)?;
        Ok(port)
    }

    pub fn udp_sendto(&self, n: u8, ip: [u8; 4], port: u16, data: &[u8]) -> Result<(), Error> {
        if data.len() > 1472 {
            return Err(Error::ValueError); // one Ethernet frame (the chip doesn't fragment)
        }
        self.udp_send(n, ip, port, data)
    }

    pub fn udp_recvfrom(
        &self,
        n: u8,
        buf: &mut [u8],
        timeout_us: u64,
    ) -> Result<(usize, [u8; 4], u16), Error> {
        self.udp_recv(n, buf, timeout_us).ok_or(Error::IoError)
    }

    pub fn tcp_send(&self, n: u8, data: &[u8]) -> Result<(), Error> {
        // At most 2 KB a time (the socket's TX buffer)
        for chunk in data.chunks(2048) {
            self.send(n, chunk)?;
        }
        Ok(())
    }

    /// Up to `buf.len()` received bytes, waiting up to `timeout_us` for the
    /// first; 0 when the peer has closed and everything is read.
    pub fn tcp_recv(&self, n: u8, buf: &mut [u8], timeout_us: u64) -> Result<usize, Error> {
        let start = clock::now_us();
        loop {
            let avail = self.available(n);
            if avail > 0 {
                let k = avail.min(buf.len());
                self.take(n, &mut buf[..k]);
                return Ok(k);
            }
            if read8(SN_SR, sock_reg(n)) != SR_ESTABLISHED {
                // Closed by the peer (CLOSE_WAIT): its last data and its FIN
                // can arrive between the two reads above, so the buffer is
                // looked at once more before this is the end
                let avail = self.available(n);
                if avail > 0 {
                    let k = avail.min(buf.len());
                    self.take(n, &mut buf[..k]);
                    return Ok(k);
                }
                return Ok(0);
            }
            if clock::now_us() - start > timeout_us {
                return Err(Error::IoError); // nothing within the timeout
            }
            if micropython_port::ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
        }
    }

    /// Socket `n`'s Sn_SR (0x00 closed, 0x13 init, 0x14 listen, 0x17
    /// established, 0x1C close-wait, 0x22 UDP, ...).
    pub fn state(&self, n: u8) -> u8 {
        read8(SN_SR, sock_reg(n))
    }

    /// Closes a script's socket, TCP (politely) or UDP.
    pub fn sock_close(&self, n: u8) {
        if read8(SN_MR, sock_reg(n)) & 0x0F == 1 {
            self.tcp_close(n);
        } else {
            self.close(n);
        }
    }

    pub fn tcp_close(&self, n: u8) {
        if read8(SN_SR, sock_reg(n)) == SR_ESTABLISHED || read8(SN_SR, sock_reg(n)) == SR_CLOSE_WAIT
        {
            self.command(n, CR_DISCON);
            let start = clock::now_us();
            while read8(SN_SR, sock_reg(n)) != SR_CLOSED && clock::now_us() - start < 200_000 {}
        }
        self.close(n);
    }
}

/// "a.b.c.d" as 4 bytes.
pub fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = s.split('.');
    for b in out.iter_mut() {
        *b = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// The first A record of a DNS reply (its question `qlen` bytes long).
fn dns_answer(r: &[u8], qlen: usize) -> Option<[u8; 4]> {
    let answers = u16::from_be_bytes([r[6], r[7]]);
    let mut i = qlen;
    for _ in 0..answers {
        // The name: a pointer (2 bytes) or labels
        while i < r.len() {
            if r[i] & 0xC0 == 0xC0 {
                i += 2;
                break;
            }
            if r[i] == 0 {
                i += 1;
                break;
            }
            i += 1 + r[i] as usize;
        }
        if i + 10 > r.len() {
            return None;
        }
        let (kind, len) = (
            u16::from_be_bytes([r[i], r[i + 1]]),
            u16::from_be_bytes([r[i + 8], r[i + 9]]) as usize,
        );
        i += 10;
        if kind == 1 && len == 4 && i + 4 <= r.len() {
            return Some([r[i], r[i + 1], r[i + 2], r[i + 3]]);
        }
        i += len;
    }
    None
}
