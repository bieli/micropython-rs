//! A Modbus TCP server's protocol: one request frame in, one answer out, on
//! tables the board gives. No sockets here (those are the board's), so it
//! is tested on a PC.
//!
//! After the MODBUS Application Protocol Specification V1.1b3 and the
//! MODBUS Messaging on TCP/IP Implementation Guide V1.0b. Functions: 1, 2, 3,
//! 4 (read coils, discrete inputs, holding and input registers), 5, 6, 15,
//! 16 (write one, several), 22 (mask write), 23 (write and read), 43/14
//! (device identification: the three basic objects).

/// The longest frame: a 7-byte header and a PDU of 253.
pub const MAX_FRAME: usize = 260;

/// Exception codes.
const ILLEGAL_FUNCTION: u8 = 1;
const ILLEGAL_ADDRESS: u8 = 2;
const ILLEGAL_VALUE: u8 = 3;

/// The whole frame's length from its first 6 bytes; `None` if they can't
/// start one (another protocol, or a length no request has): the connection
/// is to be closed, since there is no telling where the next frame starts.
pub fn frame_len(head: &[u8; 6]) -> Option<usize> {
    let len = u16::from_be_bytes([head[4], head[5]]) as usize;
    // The unit and at least a function; at most a PDU of 253
    (head[2] == 0 && head[3] == 0 && (2..=MAX_FRAME - 6).contains(&len)).then_some(6 + len)
}

/// The four tables, as their bytes go over the wire: registers big-endian,
/// bits from each byte's lowest.
pub struct Tables<'a> {
    pub coils: &'a mut [u8],
    pub discrete: &'a mut [u8],
    pub holding: &'a mut [u8],
    pub input: &'a mut [u8],
    /// Every write gets exception 1.
    pub read_only: bool,
    /// Vendor, product, version (ASCII, up to 60 characters each).
    pub ident: [&'a str; 3],
}

fn be16(b: &[u8], at: usize) -> usize {
    u16::from_be_bytes([b[at], b[at + 1]]) as usize
}

/// `out[..]` = the bits of `mem` from `first` on, `n` of them; the last
/// byte's other bits are 0.
fn copy_bits(mem: &[u8], first: usize, n: usize, out: &mut [u8]) {
    let (at, shift) = (first / 8, first % 8);
    for (i, b) in out[..n.div_ceil(8)].iter_mut().enumerate() {
        let next = mem.get(at + i + 1).copied().unwrap_or(0);
        *b = (u16::from_le_bytes([mem[at + i], next]) >> shift) as u8;
    }
    if !n.is_multiple_of(8) {
        out[n / 8] &= (1 << (n % 8)) - 1;
    }
}

/// The `n` bits of `data` into `mem` from `first` on; the bits around them
/// stay.
fn set_bits(mem: &mut [u8], first: usize, n: usize, data: &[u8]) {
    let mut i = 0;
    while i < n {
        let at = first + i;
        if at.is_multiple_of(8) && i.is_multiple_of(8) && n - i >= 8 {
            mem[at / 8] = data[i / 8];
            i += 8;
        } else {
            let mask = 1 << (at % 8);
            if data[i / 8] >> (i % 8) & 1 != 0 {
                mem[at / 8] |= mask;
            } else {
                mem[at / 8] &= !mask;
            }
            i += 1;
        }
    }
}

impl Tables<'_> {
    /// The table a read function (1-4) reads, and whether it holds bits.
    fn table(&mut self, function: u8) -> Option<(&mut [u8], bool)> {
        match function {
            1 => Some((self.coils, true)),
            2 => Some((self.discrete, true)),
            3 => Some((self.holding, false)),
            4 => Some((self.input, false)),
            _ => None,
        }
    }

    /// The device's own access to its tables, named by the function that
    /// reads them (1-4): `out.len()` bytes from `address` on (registers: 2
    /// bytes each; bits: 8 in a byte). `None`: no such table or address.
    pub fn get(&mut self, table: u8, address: usize, out: &mut [u8]) -> Option<()> {
        let (mem, bits) = self.table(table)?;
        if bits {
            (address + 8 * out.len() <= 8 * mem.len())
                .then(|| copy_bits(mem, address, 8 * out.len(), out))
        } else {
            out.copy_from_slice(mem.get(2 * address..2 * address + out.len())?);
            Some(())
        }
    }

    /// As `get`, the other way: the inputs too, which clients only read.
    pub fn set(&mut self, table: u8, address: usize, data: &[u8]) -> Option<()> {
        let (mem, bits) = self.table(table)?;
        if bits {
            (address + 8 * data.len() <= 8 * mem.len())
                .then(|| set_bits(mem, address, 8 * data.len(), data))
        } else {
            mem.get_mut(2 * address..2 * address + data.len())?
                .copy_from_slice(data);
            Some(())
        }
    }

    /// One bit (tables 1, 2) or register (3, 4).
    pub fn get_one(&mut self, table: u8, address: usize) -> Option<u16> {
        let (mem, bits) = self.table(table)?;
        if bits {
            mem.get(address / 8)
                .map(|b| (b >> (address % 8) & 1) as u16)
        } else {
            let b = mem.get(2 * address..2 * address + 2)?;
            Some(u16::from_be_bytes([b[0], b[1]]))
        }
    }

    pub fn set_one(&mut self, table: u8, address: usize, value: u16) -> Option<()> {
        let (mem, bits) = self.table(table)?;
        if bits {
            (address < 8 * mem.len()).then(|| set_bits(mem, address, 1, &[(value != 0) as u8]))
        } else {
            mem.get_mut(2 * address..2 * address + 2)?
                .copy_from_slice(&value.to_be_bytes());
            Some(())
        }
    }

    /// Answers one whole request frame (`frame_len` bytes): the answer's
    /// length, and whether it is an exception. The unit number isn't looked
    /// at, only sent back (a device with its own IP address; a gateway would).
    pub fn answer(&mut self, request: &[u8], out: &mut [u8; MAX_FRAME]) -> (usize, bool) {
        let pdu = &request[7..];
        out[..4].copy_from_slice(&request[..4]); // transaction and protocol
        out[6] = request[6]; // unit
        let (len, exception) = match self.pdu(pdu, &mut out[7..]) {
            Ok(n) => (n, false),
            Err(code) => {
                out[7] = pdu[0] | 0x80;
                out[8] = code;
                (2, true)
            }
        };
        out[4..6].copy_from_slice(&(len as u16 + 1).to_be_bytes());
        (7 + len, exception)
    }

    /// The answer's function and data, or an exception's code. As in the
    /// specification's diagrams: the function first, then the counts and
    /// values (3), then the addresses (2).
    fn pdu(&mut self, p: &[u8], out: &mut [u8]) -> Result<usize, u8> {
        let function = p[0];
        match function {
            5 | 6 | 15 | 16 | 22 | 23 if self.read_only => return Err(ILLEGAL_FUNCTION),
            1..=6 | 15 | 16 | 22 | 23 => {}
            43 => return self.identification(p, out),
            _ => return Err(ILLEGAL_FUNCTION),
        }
        if p.len() < 5 {
            return Err(ILLEGAL_VALUE);
        }
        let value = |ok: bool| if ok { Ok(()) } else { Err(ILLEGAL_VALUE) };
        let address = |ok: bool| if ok { Ok(()) } else { Err(ILLEGAL_ADDRESS) };
        let (first, n) = (be16(p, 1), be16(p, 3));
        out[0] = function;
        match function {
            1..=4 => {
                let (mem, bits) = self.table(function).ok_or(ILLEGAL_FUNCTION)?;
                let (most, size) = if bits {
                    (2000, 8 * mem.len())
                } else {
                    (125, mem.len() / 2)
                };
                value(p.len() == 5 && (1..=most).contains(&n))?;
                address(first + n <= size)?;
                let bytes = if bits { n.div_ceil(8) } else { 2 * n };
                out[1] = bytes as u8;
                if bits {
                    copy_bits(mem, first, n, &mut out[2..2 + bytes]);
                } else {
                    out[2..2 + bytes].copy_from_slice(&mem[2 * first..2 * first + bytes]);
                }
                return Ok(2 + bytes);
            }
            5 => {
                value(p.len() == 5 && (n == 0 || n == 0xFF00))?;
                address(first < 8 * self.coils.len())?;
                set_bits(self.coils, first, 1, &[(n != 0) as u8]);
            }
            6 => {
                value(p.len() == 5)?;
                address(2 * first < self.holding.len())?;
                self.holding[2 * first..2 * first + 2].copy_from_slice(&p[3..5]);
            }
            15 => {
                let bytes = n.div_ceil(8);
                value((1..=1968).contains(&n) && p.len() == 6 + bytes && p[5] as usize == bytes)?;
                address(first + n <= 8 * self.coils.len())?;
                set_bits(self.coils, first, n, &p[6..]);
            }
            16 => {
                value((1..=123).contains(&n) && p.len() == 6 + 2 * n && p[5] as usize == 2 * n)?;
                address(2 * (first + n) <= self.holding.len())?;
                self.holding[2 * first..2 * (first + n)].copy_from_slice(&p[6..]);
            }
            22 => {
                value(p.len() == 7)?;
                address(2 * first < self.holding.len())?;
                let (and, or) = (n as u16, be16(p, 5) as u16);
                let at = &mut self.holding[2 * first..2 * first + 2];
                let v = u16::from_be_bytes([at[0], at[1]]) & and | or & !and;
                at.copy_from_slice(&v.to_be_bytes());
                out[1..7].copy_from_slice(&p[1..7]);
                return Ok(7);
            }
            _ => {
                // 23: the write comes first, then the read
                value(p.len() >= 10)?;
                let (to, count) = (be16(p, 5), be16(p, 7));
                value(
                    (1..=125).contains(&n)
                        && (1..=121).contains(&count)
                        && p[9] as usize == 2 * count
                        && p.len() == 10 + 2 * count,
                )?;
                let size = self.holding.len() / 2;
                address(first + n <= size && to + count <= size)?;
                self.holding[2 * to..2 * (to + count)].copy_from_slice(&p[10..]);
                out[1] = 2 * n as u8;
                out[2..2 + 2 * n].copy_from_slice(&self.holding[2 * first..2 * (first + n)]);
                return Ok(2 + 2 * n);
            }
        }
        // 5, 6, 15, 16: the address and the value or count, sent back
        out[1..5].copy_from_slice(&p[1..5]);
        Ok(5)
    }

    /// 43/14, Read Device Identification: the basic objects (0-2) all in one
    /// answer (codes 1-3), or one of them (4).
    fn identification(&self, p: &[u8], out: &mut [u8]) -> Result<usize, u8> {
        if p.len() < 2 || p[1] != 14 {
            return Err(ILLEGAL_FUNCTION); // another MEI type
        }
        if p.len() != 4 || !(1..=4).contains(&p[2]) {
            return Err(ILLEGAL_VALUE);
        }
        let (code, object) = (p[2], p[3] as usize);
        let objects = match (code, object) {
            (4, 0..=2) => object..object + 1,
            (4, _) => return Err(ILLEGAL_ADDRESS),
            (_, 0..=2) => object..3,
            _ => 0..3, // an unknown one: from the start
        };
        // 0x81: the basic objects, as a stream and one by one; nothing follows
        out[..7].copy_from_slice(&[43, 14, code, 0x81, 0, 0, objects.len() as u8]);
        let mut at = 7;
        for i in objects {
            let text = self.ident[i].as_bytes();
            let text = &text[..text.len().min(60)];
            out[at] = i as u8;
            out[at + 1] = text.len() as u8;
            out[at + 2..at + 2 + text.len()].copy_from_slice(text);
            at += 2 + text.len();
        }
        Ok(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGS: usize = 300;
    const BITS: usize = 2000;

    /// Fresh tables: registers hold their address (inputs: + 1000), coils a
    /// pattern.
    fn with<R>(f: impl FnOnce(&mut Tables) -> R) -> R {
        let (mut coils, mut discrete) = ([0u8; BITS / 8], [0xA5u8; BITS / 8]);
        let (mut holding, mut input) = ([0u8; 2 * REGS], [0u8; 2 * REGS]);
        for i in 0..REGS {
            holding[2 * i..2 * i + 2].copy_from_slice(&(i as u16).to_be_bytes());
            input[2 * i..2 * i + 2].copy_from_slice(&(i as u16 + 1000).to_be_bytes());
        }
        for (i, b) in coils.iter_mut().enumerate() {
            *b = (i * 37 + 11) as u8;
        }
        f(&mut Tables {
            coils: &mut coils,
            discrete: &mut discrete,
            holding: &mut holding,
            input: &mut input,
            read_only: false,
            ident: ["vendor", "product", "1.0"],
        })
    }

    /// The answer's PDU for a request's.
    fn ask<'o>(t: &mut Tables, pdu: &[u8], out: &'o mut [u8; MAX_FRAME]) -> &'o [u8] {
        let mut frame = [0u8; MAX_FRAME + 20];
        frame[..7].copy_from_slice(&[0x12, 0x34, 0, 0, 0, pdu.len() as u8 + 1, 0x11]);
        frame[7..7 + pdu.len()].copy_from_slice(pdu);
        let (n, exception) = t.answer(&frame[..7 + pdu.len()], out);
        assert_eq!(out[..4], [0x12, 0x34, 0, 0]);
        assert_eq!(be16(&out[..], 4), n - 6);
        assert_eq!(out[6], 0x11);
        assert_eq!(exception, out[7] & 0x80 != 0);
        &out[7..n]
    }

    fn check(t: &mut Tables, pdu: &[u8], want: &[u8]) {
        let mut out = [0u8; MAX_FRAME];
        assert_eq!(ask(t, pdu, &mut out), want, "request {pdu:02x?}");
    }

    #[test]
    fn frames() {
        assert_eq!(frame_len(&[0, 1, 0, 0, 0, 6]), Some(12));
        assert_eq!(frame_len(&[0, 1, 0, 0, 0, 2]), Some(8));
        assert_eq!(frame_len(&[0, 1, 0, 0, 0, 254]), Some(260));
        assert_eq!(frame_len(&[0, 1, 0, 0, 0, 1]), None);
        assert_eq!(frame_len(&[0, 1, 0, 0, 0, 255]), None);
        assert_eq!(frame_len(&[0, 1, 0, 1, 0, 6]), None); // another protocol
        assert_eq!(frame_len(b"GET / "), None);
    }

    #[test]
    fn registers() {
        with(|t| {
            check(t, &[3, 0, 7, 0, 2], &[3, 4, 0, 7, 0, 8]);
            check(t, &[4, 1, 0, 0, 1], &[4, 2, 0x04, 0xE8]);
            check(t, &[6, 0, 7, 0xBE, 0xEF], &[6, 0, 7, 0xBE, 0xEF]);
            check(t, &[16, 0, 8, 0, 2, 4, 1, 2, 3, 4], &[16, 0, 8, 0, 2]);
            check(
                t,
                &[3, 0, 6, 0, 5],
                &[3, 10, 0, 6, 0xBE, 0xEF, 1, 2, 3, 4, 0, 10],
            );
            // The specification's example: 0x12 AND 0xF2, OR 0x25 gives 0x17
            check(t, &[6, 0, 4, 0, 0x12], &[6, 0, 4, 0, 0x12]);
            check(
                t,
                &[22, 0, 4, 0, 0xF2, 0, 0x25],
                &[22, 0, 4, 0, 0xF2, 0, 0x25],
            );
            check(t, &[3, 0, 4, 0, 1], &[3, 2, 0, 0x17]);
            // 23 reads what it just wrote
            check(
                t,
                &[23, 0, 20, 0, 3, 0, 21, 0, 1, 2, 0xAB, 0xCD],
                &[23, 6, 0, 20, 0xAB, 0xCD, 0, 22],
            );
            // The most at once, up to the table's end
            let mut out = [0u8; MAX_FRAME];
            let r = ask(t, &[3, 0, 175, 0, 125], &mut out);
            assert_eq!((r.len(), r[1], be16(r, 250)), (252, 250, 299));
        })
    }

    #[test]
    fn bits() {
        with(|t| {
            check(t, &[2, 0, 0, 0, 12], &[2, 2, 0xA5, 0x05]);
            check(t, &[2, 0, 1, 0, 8], &[2, 1, 0xD2]);
            check(t, &[5, 0, 9, 0xFF, 0], &[5, 0, 9, 0xFF, 0]);
            check(t, &[1, 0, 9, 0, 1], &[1, 1, 1]);
            check(t, &[5, 0, 9, 0, 0], &[5, 0, 9, 0, 0]);
            check(t, &[1, 0, 9, 0, 1], &[1, 1, 0]);
            // The specification's example: 10 coils from 19 on, CD 01
            check(t, &[15, 0, 19, 0, 10, 2, 0xCD, 1], &[15, 0, 19, 0, 10]);
            check(t, &[1, 0, 19, 0, 10], &[1, 2, 0xCD, 1]);
        })
    }

    #[test]
    fn bit_ranges_leave_their_neighbours() {
        // Every offset and length against a plain list of bits
        for first in 0..17 {
            for n in 1..40 {
                let mut mem = [0u8; 12];
                let mut model = [false; 96];
                for (i, m) in model.iter_mut().enumerate() {
                    *m = (i * i + i / 3) % 3 == 0;
                    mem[i / 8] |= (*m as u8) << (i % 8);
                }
                let data = [0x5Au8, 0xC3, 0x99, 0x0F, 0xE1];
                set_bits(&mut mem, first, n, &data);
                for i in 0..n {
                    model[first + i] = data[i / 8] >> (i % 8) & 1 != 0;
                }
                for (i, m) in model.iter().enumerate() {
                    assert_eq!(mem[i / 8] >> (i % 8) & 1 != 0, *m, "{first} {n} bit {i}");
                }
                let mut out = [0xFFu8; 5];
                copy_bits(&mem, first, n, &mut out);
                for i in 0..8 * n.div_ceil(8) {
                    let want = i < n && model[first + i];
                    assert_eq!(out[i / 8] >> (i % 8) & 1 != 0, want, "{first} {n} read {i}");
                }
            }
        }
    }

    #[test]
    fn exceptions() {
        with(|t| {
            for f in [0, 7, 8, 11, 17, 20, 21, 24, 100, 127] {
                check(t, &[f, 0, 0, 0, 1], &[f | 0x80, 1]);
            }
            // Addresses: just past the end, and no wrap at 65536
            check(t, &[3, 0x01, 0x2B, 0, 2], &[0x83, 2]);
            check(t, &[4, 0xFF, 0xFF, 0, 1], &[0x84, 2]);
            check(t, &[1, 0x07, 0xCF, 0, 2], &[0x81, 2]);
            check(t, &[5, 0x07, 0xD0, 0, 0], &[0x85, 2]);
            check(t, &[6, 0x01, 0x2C, 0, 0], &[0x86, 2]);
            check(t, &[16, 0x01, 0x2B, 0, 2, 4, 0, 0, 0, 0], &[0x90, 2]);
            check(t, &[22, 0x01, 0x2C, 0, 0, 0, 0], &[0x96, 2]);
            check(t, &[23, 0, 0, 0, 1, 0x01, 0x2C, 0, 1, 2, 0, 0], &[0x97, 2]);
            // Counts and values
            check(t, &[3, 0, 0, 0, 0], &[0x83, 3]);
            check(t, &[3, 0, 0, 0, 126], &[0x83, 3]);
            check(t, &[1, 0, 0, 0x07, 0xD1], &[0x81, 3]);
            check(t, &[5, 0, 0, 0, 1], &[0x85, 3]);
            check(t, &[15, 0, 0, 0, 9, 1, 0xFF], &[0x8F, 3]);
            check(t, &[16, 0, 0, 0, 2, 3, 0, 0, 0, 0], &[0x90, 3]);
            check(t, &[16, 0, 0, 0, 2, 4, 0, 0, 0], &[0x90, 3]);
            // A wrong count comes before a wrong address
            check(t, &[3, 0xFF, 0xFF, 0, 0], &[0x83, 3]);
            // Every length of every function: an answer, never a panic
            let bytes = [0u8; 253];
            let mut out = [0u8; MAX_FRAME];
            for f in 0..=255u8 {
                for n in 1..=253 {
                    let mut p = bytes;
                    p[0] = f;
                    assert!(ask(t, &p[..n], &mut out).len() >= 2);
                }
            }
        })
    }

    #[test]
    fn read_only_refuses_writes() {
        with(|t| {
            t.read_only = true;
            check(t, &[6, 0, 7, 1, 1], &[0x86, 1]);
            check(t, &[23, 0, 0, 0, 1, 0, 0, 0, 1, 2, 0, 0], &[0x97, 1]);
            check(t, &[3, 0, 7, 0, 1], &[3, 2, 0, 7]);
        })
    }

    #[test]
    fn identification() {
        with(|t| {
            check(
                t,
                &[43, 14, 1, 0],
                b"\x2b\x0e\x01\x81\x00\x00\x03\x00\x06vendor\x01\x07product\x02\x031.0",
            );
            check(
                t,
                &[43, 14, 4, 2],
                b"\x2b\x0e\x04\x81\x00\x00\x01\x02\x031.0",
            );
            check(t, &[43, 14, 4, 3], &[0xAB, 2]);
            check(t, &[43, 14, 5, 0], &[0xAB, 3]);
            check(t, &[43, 13, 1, 0], &[0xAB, 1]);
        })
    }

    #[test]
    fn the_devices_own_access() {
        with(|t| {
            assert_eq!(t.set_one(4, 299, 7), Some(()));
            assert_eq!(t.get_one(4, 299), Some(7));
            assert_eq!(t.get_one(4, 300), None);
            assert_eq!(t.set_one(2, 1999, 0), Some(()));
            assert_eq!(t.get_one(2, 1999), Some(0));
            assert_eq!(t.set_one(2, 2000, 0), None);
            assert_eq!(t.get_one(5, 0), None);
            assert_eq!(t.set(2, 16, &[0x0F, 0xF0]), Some(()));
            let mut two = [0u8; 2];
            assert_eq!(t.get(2, 20, &mut two), Some(()));
            assert_eq!(two, [0x00, 0x5F]);
            assert_eq!(t.set(3, 299, &[1, 2, 3, 4]), None);
        })
    }
}
