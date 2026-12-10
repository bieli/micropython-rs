//! Connections and a GATT client for `bluetooth.BLE` (the `ble` feature), as
//! MicroPython's central API: `gap_connect`, `gap_disconnect`,
//! `gattc_discover_services`, `gattc_discover_characteristics`,
//! `gattc_read`, `gattc_write`, and their events (`_IRQ_PERIPHERAL_CONNECT`
//! 7 ... `_IRQ_GATTC_INDICATE` 19).
//!
//! Over the controller's HCI, as the scan: LE Create Connection (and its
//! cancel when `gap_connect`'s time is up: then `_IRQ_PERIPHERAL_DISCONNECT`
//! with handle 65535, as MicroPython), Disconnect, and ACL data: L2CAP's
//! ATT channel for GATT (ATT's default MTU, 23 bytes: values up to 22 bytes
//! in one read; no Exchange MTU), its signalling channel (a connection
//! parameter update request is refused, other requests rejected) and SMP
//! (pairing isn't supported: refused, as an encryption request is). One
//! connection at a time, one GATT operation at a time on it (MicroPython
//! queues them in NimBLE; here a second one is EBUSY: wait for the first's
//! `_DONE` event). The peer's own ATT requests (we have no GATT server) get
//! "request not supported", its MTU exchange our 23.
//!
//! Discovery walks the attribute ranges with Read By Group Type (services,
//! UUID 0x2800) and Read By Type (characteristics, 0x2803); a UUID given to
//! `gattc_discover_*` filters what is reported. A characteristic's end
//! handle is the next one's declaration minus one (the range's end for the
//! last), so each is reported once the next has come.
//!
//! Outgoing ACL data follows the controller's flow control: it has a few
//! buffers (LE Read Buffer Size, read at the start), each packet takes one
//! until a Number Of Completed Packets event gives it back. Packets beyond
//! them wait here (up to `ACL_QUEUE`; a GATT call finding the queue full
//! waits for room, 1 s at most, then is EIO): sent straight on, a burst of
//! write commands lost all but the first few (the controller drops what it
//! has no buffer for).

use super::{now_us, Ble, Error, VecDeque, HCI_COMMAND, HCI_EVENT, EVT_LE_META, OP_LE_SET_SCAN_ENABLE};
use micropython_rs::Returns;

pub const IRQ_PERIPHERAL_CONNECT: i64 = 7;
pub const IRQ_PERIPHERAL_DISCONNECT: i64 = 8;
pub const IRQ_GATTC_SERVICE_RESULT: i64 = 9;
pub const IRQ_GATTC_SERVICE_DONE: i64 = 10;
pub const IRQ_GATTC_CHARACTERISTIC_RESULT: i64 = 11;
pub const IRQ_GATTC_CHARACTERISTIC_DONE: i64 = 12;
pub const IRQ_GATTC_READ_RESULT: i64 = 15;
pub const IRQ_GATTC_READ_DONE: i64 = 16;
pub const IRQ_GATTC_WRITE_DONE: i64 = 17;
pub const IRQ_GATTC_NOTIFY: i64 = 18;
pub const IRQ_GATTC_INDICATE: i64 = 19;

const HCI_ACL: u8 = 0x02;
const EVT_DISCONNECTION_COMPLETE: u8 = 0x05;
const EVT_NUM_COMPLETED_PACKETS: u8 = 0x13;
const OP_READ_BUFFER_SIZE: u16 = 0x1005;
const OP_LE_READ_BUFFER_SIZE: u16 = 0x2002;
const LE_CONNECTION_COMPLETE: u8 = 0x01;
const LE_LTK_REQUEST: u8 = 0x05;
const OP_DISCONNECT: u16 = 0x0406;
const OP_LE_CREATE_CONNECTION: u16 = 0x200D;
const OP_LE_CREATE_CONNECTION_CANCEL: u16 = 0x200E;
const OP_LE_LTK_NEGATIVE_REPLY: u16 = 0x201B;
const CID_ATT: u16 = 0x0004;
const CID_SIGNALING: u16 = 0x0005;
const CID_SMP: u16 = 0x0006;
/// ATT's default MTU: a PDU of 23 bytes, values up to 22 (20 written).
const ATT_MTU: usize = 23;
/// GATT and connection events kept for the script.
const EVENTS: usize = 32;
/// Outgoing ACL packets waiting for a controller buffer (32 bytes each).
const ACL_QUEUE: usize = 8;
/// The handle MicroPython reports for a connection that didn't happen.
const NO_HANDLE: i32 = 0xFFFF;
/// ATT's "Attribute Not Found": the end of a discovery.
const ATT_NOT_FOUND: u8 = 0x0A;

/// The controller's ACL buffers: how many, how many free, and the packets
/// waiting for one.
pub(super) struct AclFlow {
    slots: u8,
    free: u8,
    queue: VecDeque<([u8; 9 + ATT_MTU], u8)>,
}

impl AclFlow {
    /// One buffer until the controller tells (the safe guess).
    pub(super) fn new() -> Self {
        AclFlow { slots: 1, free: 1, queue: VecDeque::new() }
    }

    /// No connection: every buffer free again (the controller flushes a
    /// closed link's packets), nothing waiting.
    fn reset(&mut self) {
        self.free = self.slots;
        self.queue.clear();
    }
}

/// A `gap_connect` waiting for its connection.
pub(super) struct Connecting {
    deadline: u64,
    addr_type: u8,
    addr: [u8; 6],
}

/// A UUID as GATT sends it (little-endian): 2 or 16 bytes; 0 for none.
#[derive(Clone, Copy)]
struct Uuid {
    b: [u8; 16],
    len: u8,
}

impl Uuid {
    const NONE: Uuid = Uuid { b: [0; 16], len: 0 };

    fn new(bytes: &[u8]) -> Option<Uuid> {
        if !matches!(bytes.len(), 0 | 2 | 4 | 16) {
            return None;
        }
        let mut u = Uuid::NONE;
        u.b[..bytes.len()].copy_from_slice(bytes);
        u.len = bytes.len() as u8;
        Some(u)
    }

    fn bytes(&self) -> &[u8] {
        &self.b[..self.len as usize]
    }

    /// Whether a found UUID passes this filter (none: everything does).
    fn passes(&self, found: &Uuid) -> bool {
        self.len == 0 || self.bytes() == found.bytes()
    }
}

/// A characteristic found, reported once its end is known.
#[derive(Clone, Copy)]
struct Char {
    def: u16,
    value: u16,
    props: u8,
    uuid: Uuid,
}

/// The GATT operation under way on a connection.
#[derive(Clone, Copy)]
enum Op {
    Idle,
    Services { next: u16 },
    Chars { next: u16, end: u16, pending: Option<Char> },
    Read(u16),
    Write(u16),
}

/// The connection.
pub(super) struct Conn {
    handle: u16,
    addr_type: u8,
    addr: [u8; 6],
    op: Op,
    filter: Uuid,
}

/// An event for the script: its IRQ number, integers, then bytes (an
/// address, a UUID or a value) if any.
pub(super) struct Event {
    code: u8,
    ints: [i32; 4],
    n: u8,
    data: [u8; 31],
    len: u8,
    has_data: bool,
}

impl Event {
    fn new(code: i64, ints: &[i32]) -> Self {
        let mut e = Event {
            code: code as u8,
            ints: [0; 4],
            n: ints.len().min(4) as u8,
            data: [0; 31],
            len: 0,
            has_data: false,
        };
        e.ints[..e.n as usize].copy_from_slice(&ints[..e.n as usize]);
        e
    }

    fn data(mut self, d: &[u8]) -> Self {
        let n = d.len().min(self.data.len());
        self.data[..n].copy_from_slice(&d[..n]);
        self.len = n as u8;
        self.has_data = true;
        self
    }

    /// `(code, ints..., bytes)` for the script.
    pub(super) fn write(&self, out: &mut Returns<'_>) -> Result<(), Error> {
        out.begin_tuple()?;
        out.int(self.code as i64)?;
        for &v in &self.ints[..self.n as usize] {
            out.int(v as i64)?;
        }
        if self.has_data {
            out.bytes(&self.data[..self.len as usize])?;
        }
        out.end()
    }
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}

impl Ble {
    /// `gap_connect(addr_type, addr, timeout_ms)`: a scan under way stops
    /// (and reports its end); `_IRQ_PERIPHERAL_CONNECT` comes when
    /// connected, `_IRQ_PERIPHERAL_DISCONNECT` (handle 65535) if not within
    /// the time.
    pub fn connect(&mut self, addr_type: i64, addr: &[u8], timeout_ms: i64) -> Result<(), Error> {
        self.require_active()?;
        if self.link.is_some() || self.connecting.is_some() {
            return Err(Error::IoError); // one connection at a time
        }
        let addr: [u8; 6] = addr.try_into().map_err(|_| Error::ValueError)?;
        if !(0..=1).contains(&addr_type) {
            return Err(Error::ValueError);
        }
        if self.scan_until.is_some() {
            self.command(OP_LE_SET_SCAN_ENABLE, &[0, 1])?;
            self.scan_until = None;
            self.done = true;
        }
        let mut p = [0u8; 25];
        // Scanning for it all the time (60 ms interval and window), then
        // a 30-50 ms connection interval, no latency, 5 s supervision
        p[0..2].copy_from_slice(&0x0060u16.to_le_bytes());
        p[2..4].copy_from_slice(&0x0060u16.to_le_bytes());
        p[5] = addr_type as u8;
        for (i, b) in addr.iter().rev().enumerate() {
            p[6 + i] = *b;
        }
        p[13..15].copy_from_slice(&0x0018u16.to_le_bytes());
        p[15..17].copy_from_slice(&0x0028u16.to_le_bytes());
        p[19..21].copy_from_slice(&0x01F4u16.to_le_bytes());
        self.command(OP_LE_CREATE_CONNECTION, &p)?;
        let ms = if timeout_ms > 0 { timeout_ms as u64 } else { 2000 };
        self.connecting = Some(Connecting {
            deadline: now_us().saturating_add(ms * 1000),
            addr_type: addr_type as u8,
            addr,
        });
        Ok(())
    }

    /// `gap_disconnect(conn)`: whether it was connected (the event follows).
    pub fn disconnect(&mut self, handle: i64) -> Result<bool, Error> {
        self.require_active()?;
        match self.link.as_ref() {
            Some(link) if link.handle as i64 == handle => {
                let h = link.handle.to_le_bytes();
                // (0x13: "remote user terminated connection")
                self.command(OP_DISCONNECT, &[h[0], h[1], 0x13])?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The GATT client's operations on connection `handle`: 0 discover
    /// services, 1 characteristics in `a..=b`, 2 read `a`, 3 write `a`
    /// without a response, 4 with one; `data`: the UUID filter (0, 1) or
    /// the value (3, 4).
    pub fn gattc(&mut self, op: i64, handle: i64, a: i64, b: i64, data: &[u8]) -> Result<(), Error> {
        self.require_active()?;
        // The queue full: wait for the controller to send some (a
        // connection interval or two), 1 s at most
        let deadline = now_us() + 1_000_000;
        let mut buf = [0u8; 260];
        while self.acl.queue.len() >= ACL_QUEUE && self.link.is_some() && now_us() < deadline {
            let n = self.conn.next(&mut buf).unwrap_or(0);
            if n > 0 {
                self.packet(&buf[..n]);
            }
        }
        let link = self.link.as_ref().filter(|l| l.handle as i64 == handle);
        let Some(link) = link else {
            return Err(Error::IoError); // not connected
        };
        if !matches!(link.op, Op::Idle) {
            return Err(Error::IoError); // busy: one operation at a time
        }
        if self.acl.queue.len() >= ACL_QUEUE {
            return Err(Error::IoError); // the controller's buffers stayed full
        }
        let attr = |v: i64| u16::try_from(v).ok().filter(|&h| h > 0).ok_or(Error::ValueError);
        let (new_op, filter) = match op {
            0 => (Op::Services { next: 1 }, Uuid::new(data).ok_or(Error::ValueError)?),
            1 => {
                let (start, end) = (attr(a)?, attr(b)?);
                if start > end {
                    return Err(Error::ValueError);
                }
                let filter = Uuid::new(data).ok_or(Error::ValueError)?;
                (Op::Chars { next: start, end, pending: None }, filter)
            }
            2 => (Op::Read(attr(a)?), Uuid::NONE),
            3 | 4 => {
                if data.len() > ATT_MTU - 3 {
                    return Err(Error::ValueError); // (no long writes)
                }
                let h = attr(a)?.to_le_bytes();
                let mut pdu = [0u8; ATT_MTU];
                pdu[0] = if op == 3 { 0x52 } else { 0x12 }; // Write Command / Request
                pdu[1..3].copy_from_slice(&h);
                pdu[3..3 + data.len()].copy_from_slice(data);
                self.send_att(&pdu[..3 + data.len()]);
                if op == 3 {
                    return Ok(());
                }
                (Op::Write(attr(a)?), Uuid::NONE)
            }
            _ => return Err(Error::ValueError),
        };
        if let Some(link) = self.link.as_mut() {
            link.op = new_op;
            link.filter = filter;
        }
        match new_op {
            Op::Services { next } => self.request_services(next),
            Op::Chars { next, end, .. } => self.request_chars(next, end),
            Op::Read(h) => {
                let h = h.to_le_bytes();
                self.send_att(&[0x0A, h[0], h[1]]);
            }
            _ => {}
        }
        Ok(())
    }

    /// `active(False)`: no connection attempt, no connection.
    pub(super) fn end_links(&mut self) {
        if self.connecting.take().is_some() {
            let _ = self.command(OP_LE_CREATE_CONNECTION_CANCEL, &[]);
        }
        if let Some(h) = self.link.as_ref().map(|l| l.handle.to_le_bytes()) {
            // Until the controller says it's gone (a new connection to the
            // same device would be refused while it isn't), 1.5 s at most
            if self.command(OP_DISCONNECT, &[h[0], h[1], 0x13]).is_ok() {
                let deadline = now_us() + 1_500_000;
                let mut buf = [0u8; 260];
                while self.link.is_some() && now_us() < deadline {
                    let n = self.conn.next(&mut buf).unwrap_or(0);
                    if n > 0 {
                        self.packet(&buf[..n]);
                    }
                }
            }
            self.link = None;
            self.acl.reset();
        }
    }

    /// `gap_connect`'s time is up: the attempt is cancelled (the controller
    /// then reports it failed, which `link_packet` turns into the event).
    pub(super) fn connect_timeout(&mut self) {
        let due = self
            .connecting
            .as_ref()
            .is_some_and(|c| c.deadline != u64::MAX && now_us() >= c.deadline);
        if due {
            if let Some(c) = self.connecting.as_mut() {
                c.deadline = u64::MAX;
            }
            if self.command(OP_LE_CREATE_CONNECTION_CANCEL, &[]).is_err() {
                // Nothing to cancel any more: say so ourselves
                if let Some(c) = self.connecting.take() {
                    self.push(Event::new(IRQ_PERIPHERAL_DISCONNECT, &[NO_HANDLE, c.addr_type as i32]).data(&c.addr));
                }
            }
        }
    }

    fn push(&mut self, e: Event) {
        if self.events.len() < EVENTS {
            self.events.push_back(e);
        }
    }

    /// A command sent without waiting for it (from inside packet handling).
    fn command_nowait(&mut self, opcode: u16, params: &[u8]) {
        let mut packet = [0u8; 8];
        packet[0] = HCI_COMMAND;
        packet[1..3].copy_from_slice(&opcode.to_le_bytes());
        packet[3] = params.len() as u8;
        packet[4..4 + params.len()].copy_from_slice(params);
        let _ = self.conn.write(&packet[..4 + params.len()]);
    }

    /// An L2CAP frame on channel `cid` of the connection.
    fn send_l2cap(&mut self, cid: u16, payload: &[u8]) {
        let Some(handle) = self.link.as_ref().map(|l| l.handle) else {
            return;
        };
        let mut pkt = [0u8; 9 + ATT_MTU];
        let n = payload.len().min(ATT_MTU);
        pkt[0] = HCI_ACL;
        // (packet boundary 00: the first fragment of a non-flushable PDU)
        pkt[1..3].copy_from_slice(&handle.to_le_bytes());
        pkt[3..5].copy_from_slice(&((n + 4) as u16).to_le_bytes());
        pkt[5..7].copy_from_slice(&(n as u16).to_le_bytes());
        pkt[7..9].copy_from_slice(&cid.to_le_bytes());
        pkt[9..9 + n].copy_from_slice(&payload[..n]);
        if self.acl.free > 0 && self.acl.queue.is_empty() {
            self.acl.free -= 1;
            let _ = self.conn.write(&pkt[..9 + n]);
        } else if self.acl.queue.len() < ACL_QUEUE {
            self.acl.queue.push_back((pkt, (9 + n) as u8));
        }
    }

    /// Packets waiting, while the controller has buffers for them.
    fn acl_flush(&mut self) {
        while self.acl.free > 0 {
            let Some((pkt, len)) = self.acl.queue.pop_front() else {
                break;
            };
            self.acl.free -= 1;
            let _ = self.conn.write(&pkt[..len as usize]);
        }
    }

    /// At the start: the controller's ACL buffers for LE (or, when it has
    /// none of its own, the shared ones).
    pub(super) fn read_acl_slots(&mut self) {
        let mut le = [0u8; 3];
        let mut slots = match self.command_reply(OP_LE_READ_BUFFER_SIZE, &[], &mut le) {
            Ok(3) => le[2],
            _ => 0,
        };
        if slots == 0 {
            // [ACL length (2), SCO length, ACL packets (2), SCO packets (2)]
            let mut shared = [0u8; 7];
            if let Ok(7) = self.command_reply(OP_READ_BUFFER_SIZE, &[], &mut shared) {
                slots = u16::from_le_bytes([shared[3], shared[4]]).min(255) as u8;
            }
        }
        self.acl.slots = slots.max(1);
        self.acl.reset();
    }

    fn send_att(&mut self, pdu: &[u8]) {
        self.send_l2cap(CID_ATT, pdu);
    }

    fn request_services(&mut self, start: u16) {
        let s = start.to_le_bytes();
        // Read By Group Type: start..0xFFFF, "Primary Service" (0x2800)
        self.send_att(&[0x10, s[0], s[1], 0xFF, 0xFF, 0x00, 0x28]);
    }

    fn request_chars(&mut self, start: u16, end: u16) {
        let (s, e) = (start.to_le_bytes(), end.to_le_bytes());
        // Read By Type: start..end, "Characteristic" (0x2803)
        self.send_att(&[0x08, s[0], s[1], e[0], e[1], 0x03, 0x28]);
    }

    /// Connection events and ACL data: true if `p` was one.
    pub(super) fn link_packet(&mut self, p: &[u8]) -> bool {
        match p {
            [HCI_EVENT, EVT_LE_META, _, LE_CONNECTION_COMPLETE, status, h0, h1, _role, peer_type, a @ ..]
                if a.len() >= 6 =>
            {
                let handle = u16::from_le_bytes([*h0, *h1]) & 0x0FFF;
                let mut addr = [0u8; 6];
                for (i, b) in a[..6].iter().rev().enumerate() {
                    addr[i] = *b;
                }
                match self.connecting.take() {
                    Some(_) if *status == 0 => {
                        self.acl.reset();
                        self.link = Some(Conn {
                            handle,
                            addr_type: *peer_type,
                            addr,
                            op: Op::Idle,
                            filter: Uuid::NONE,
                        });
                        self.push(
                            Event::new(IRQ_PERIPHERAL_CONNECT, &[handle as i32, *peer_type as i32])
                                .data(&addr),
                        );
                    }
                    Some(c) => self.push(
                        Event::new(IRQ_PERIPHERAL_DISCONNECT, &[NO_HANDLE, c.addr_type as i32])
                            .data(&c.addr),
                    ),
                    // Not asked for: hung up
                    None if *status == 0 => {
                        self.command_nowait(OP_DISCONNECT, &[*h0, *h1 & 0x0F, 0x13])
                    }
                    None => {}
                }
                true
            }
            [HCI_EVENT, EVT_DISCONNECTION_COMPLETE, _, 0, h0, h1, _reason, ..] => {
                let handle = u16::from_le_bytes([*h0, *h1]) & 0x0FFF;
                if self.link.as_ref().is_some_and(|l| l.handle == handle) {
                    if let Some(link) = self.link.take() {
                        self.acl.reset();
                        self.push(
                            Event::new(IRQ_PERIPHERAL_DISCONNECT, &[handle as i32, link.addr_type as i32])
                                .data(&link.addr),
                        );
                    }
                }
                true
            }
            // Buffers given back: [n, (handle, count) * n]
            [HCI_EVENT, EVT_NUM_COMPLETED_PACKETS, _, n, rest @ ..] => {
                for i in 0..*n as usize {
                    if let Some(c) = rest.get(i * 4..i * 4 + 4) {
                        let done = u16_at(c, 2);
                        self.acl.free = (self.acl.free as u16 + done).min(self.acl.slots as u16) as u8;
                    }
                }
                self.acl_flush();
                true
            }
            // The peer starts encryption: no keys here (no pairing)
            [HCI_EVENT, EVT_LE_META, _, LE_LTK_REQUEST, h0, h1, ..] => {
                self.command_nowait(OP_LE_LTK_NEGATIVE_REPLY, &[*h0, *h1]);
                true
            }
            [HCI_ACL, h0, h1, _, _, data @ ..] => {
                let handle = u16::from_le_bytes([*h0, *h1 & 0x0F]);
                let first = (*h1 >> 4) & 0x03 != 0x01; // (not a continuation)
                if first && data.len() >= 4 && self.link.as_ref().is_some_and(|l| l.handle == handle) {
                    let len = (u16_at(data, 0) as usize).min(data.len() - 4);
                    let cid = u16_at(data, 2);
                    let payload = &data[4..4 + len];
                    match cid {
                        CID_ATT => self.att(payload),
                        CID_SIGNALING => self.signaling(payload),
                        CID_SMP => {
                            // Pairing or a security request: not supported
                            if matches!(payload.first(), Some(0x01 | 0x0B)) {
                                self.send_l2cap(CID_SMP, &[0x05, 0x05]);
                            }
                        }
                        _ => {}
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// L2CAP's LE signalling channel: a connection parameter update request
    /// is refused, other requests rejected, answers ignored.
    fn signaling(&mut self, p: &[u8]) {
        let [code, id, ..] = *p else {
            return;
        };
        match code {
            0x12 => self.send_l2cap(CID_SIGNALING, &[0x13, id, 2, 0, 1, 0]),
            0x01 | 0x13 | 0x15 | 0x16 => {}
            _ => self.send_l2cap(CID_SIGNALING, &[0x01, id, 2, 0, 0, 0]),
        }
    }

    /// An ATT PDU from the peer.
    fn att(&mut self, p: &[u8]) {
        let Some(&opcode) = p.first() else {
            return;
        };
        let Some((conn, op)) = self.link.as_ref().map(|l| (l.handle as i32, l.op)) else {
            return;
        };
        match opcode {
            // Error Response: [01, request, handle, code]
            0x01 if p.len() >= 5 => self.finish(conn, op, p[4]),
            // Read By Group Type Response: [11, length, (start, end, uuid)...]
            0x11 if p.len() >= 2 && p[1] >= 6 => {
                let len = p[1] as usize;
                let filter = self.link.as_ref().map_or(Uuid::NONE, |l| l.filter);
                let mut last_end = 0u16;
                for e in p[2..].chunks_exact(len) {
                    let (start, end) = (u16_at(e, 0), u16_at(e, 2));
                    last_end = end;
                    if let Some(uuid) = Uuid::new(&e[4..]) {
                        if filter.passes(&uuid) {
                            self.push(
                                Event::new(IRQ_GATTC_SERVICE_RESULT, &[conn, start as i32, end as i32])
                                    .data(uuid.bytes()),
                            );
                        }
                    }
                }
                if last_end == 0xFFFF || last_end == 0 {
                    self.finish(conn, op, ATT_NOT_FOUND);
                } else {
                    self.set_op(Op::Services { next: last_end + 1 });
                    self.request_services(last_end + 1);
                }
            }
            // Read By Type Response: [09, length, (handle, props, value, uuid)...]
            0x09 if p.len() >= 2 && p[1] >= 7 => {
                let Op::Chars { end, mut pending, .. } = op else {
                    return;
                };
                let len = p[1] as usize;
                let filter = self.link.as_ref().map_or(Uuid::NONE, |l| l.filter);
                let mut last = 0u16;
                for e in p[2..].chunks_exact(len) {
                    let Some(uuid) = Uuid::new(&e[5..]) else { continue };
                    let found = Char { def: u16_at(e, 0), props: e[2], value: u16_at(e, 3), uuid };
                    if let Some(prev) = pending {
                        self.report_char(conn, prev, found.def.saturating_sub(1), &filter);
                    }
                    pending = Some(found);
                    last = found.def;
                }
                if last == 0 || last >= end {
                    self.set_op(Op::Chars { next: end, end, pending });
                    self.finish(conn, Op::Chars { next: end, end, pending }, ATT_NOT_FOUND);
                } else {
                    self.set_op(Op::Chars { next: last + 1, end, pending });
                    self.request_chars(last + 1, end);
                }
            }
            // Read Response: [0B, value]
            0x0B => {
                if let Op::Read(h) = op {
                    self.push(Event::new(IRQ_GATTC_READ_RESULT, &[conn, h as i32]).data(&p[1..]));
                    self.push(Event::new(IRQ_GATTC_READ_DONE, &[conn, h as i32, 0]));
                    self.set_op(Op::Idle);
                }
            }
            // Write Response
            0x13 => {
                if let Op::Write(h) = op {
                    self.push(Event::new(IRQ_GATTC_WRITE_DONE, &[conn, h as i32, 0]));
                    self.set_op(Op::Idle);
                }
            }
            // Notification / indication (confirmed): [1B/1D, handle, value]
            0x1B | 0x1D if p.len() >= 3 => {
                let code = if opcode == 0x1B { IRQ_GATTC_NOTIFY } else { IRQ_GATTC_INDICATE };
                self.push(Event::new(code, &[conn, u16_at(p, 1) as i32]).data(&p[3..]));
                if opcode == 0x1D {
                    self.send_att(&[0x1E]);
                }
            }
            // Exchange MTU: ours is the default
            0x02 => self.send_att(&[0x03, ATT_MTU as u8, 0]),
            // Other requests (we serve no attributes): "request not supported"
            r if r & 0x40 == 0 && r & 1 == 0 && r != 0x1E => self.send_att(&[0x01, r, 0, 0, 0x06]),
            _ => {}
        }
    }

    fn set_op(&mut self, op: Op) {
        if let Some(link) = self.link.as_mut() {
            link.op = op;
        }
    }

    fn report_char(&mut self, conn: i32, c: Char, end: u16, filter: &Uuid) {
        if filter.passes(&c.uuid) {
            self.push(
                Event::new(
                    IRQ_GATTC_CHARACTERISTIC_RESULT,
                    &[conn, end as i32, c.value as i32, c.props as i32],
                )
                .data(c.uuid.bytes()),
            );
        }
    }

    /// The end of operation `op`: its `_DONE` event, with `code` (ATT's
    /// "Attribute Not Found" ends a discovery: status 0).
    fn finish(&mut self, conn: i32, op: Op, code: u8) {
        let status = |c: u8| if c == ATT_NOT_FOUND { 0 } else { c as i32 };
        match op {
            Op::Services { .. } => {
                self.push(Event::new(IRQ_GATTC_SERVICE_DONE, &[conn, status(code)]))
            }
            Op::Chars { end, pending, .. } => {
                let filter = self.link.as_ref().map_or(Uuid::NONE, |l| l.filter);
                if let Some(c) = pending {
                    self.report_char(conn, c, end, &filter);
                }
                self.push(Event::new(IRQ_GATTC_CHARACTERISTIC_DONE, &[conn, status(code)]));
            }
            Op::Read(h) => self.push(Event::new(IRQ_GATTC_READ_DONE, &[conn, h as i32, code as i32])),
            Op::Write(h) => {
                self.push(Event::new(IRQ_GATTC_WRITE_DONE, &[conn, h as i32, code as i32]))
            }
            Op::Idle => {}
        }
        self.set_op(Op::Idle);
    }
}
