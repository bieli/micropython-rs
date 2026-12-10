//! Sockets for scripts (MicroPython's `socket`, modules/socket.py): TCP
//! clients and servers and UDP, over the same smoltcp interfaces as DHCP,
//! DNS and NTP. A socket lives on the station's interface or the access
//! point's: a connection on the one its address is reached through (the
//! access point's network 192.168.4.0/24, or the station's), a server on
//! both that are on.
//!
//! Scripts see a socket as a number, an index into `Wifi::socks`. Closing a
//! TCP connection keeps it in the interface until its FIN is through (or for
//! `CLOSE_LINGER_MS`), so a server's last bytes reach the browser; a soft
//! reset drops them all.
//!
//! Memory: the sockets' buffers come out of the radio heap (68 KB on the
//! ESP32), which the Wi-Fi driver also takes each frame's buffer from: with
//! the access point on, the driver keeps 44 KB and 24 KB are left. A socket
//! takes about 3 KB, and one is made only while `RESERVE` stays free for the
//! driver (it drops frames without it: connections stall); otherwise the
//! closed connections still saying goodbye go first, then `MemoryError`.
//!
//! Every wait polls both interfaces (packets in and out, the access point's
//! DHCP server) and stops on Ctrl-C; a timeout of -1 waits forever.

extern crate alloc;

use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use micropython_rs::Error;
use smoltcp::iface::SocketHandle;
use smoltcp::socket::{tcp, udp};
use smoltcp::wire::{IpAddress, IpEndpoint, Ipv4Address, Ipv4Cidr};

use super::{Net, Wifi, AP_IP, AP_PREFIX};

/// Sockets a script can have at once (a server counts once).
pub const MAX_SOCKETS: usize = 8;
/// A TCP connection's buffers: the receive window (a full segment, 1438
/// bytes, fits) and the bytes in flight.
const TCP_RX: usize = 1536;
const TCP_TX: usize = 1536;
/// A UDP socket's buffers: a datagram of up to 1472 bytes each way (or a
/// few small ones waiting).
const UDP_RX: usize = 1536;
const UDP_TX: usize = 1536;
const UDP_PACKETS: usize = 4;
/// What a socket takes of the heap: its buffers, the socket and its place
/// in the interface's set (measured: ~0.5 KB beside the buffers).
const TCP_COST: usize = TCP_RX + TCP_TX + 512;
const UDP_COST: usize = UDP_RX + UDP_TX + 512;
/// The radio heap kept free for the Wi-Fi driver's frames.
const RESERVE: usize = 10 * 1024;
/// Connections a server keeps waiting for `accept()`, on each interface.
const MAX_BACKLOG: usize = 2;
/// How long a closed connection may take to say goodbye (FIN, ACK).
const CLOSE_LINGER_MS: u64 = 3000;

/// The interface a socket is on.
#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Sta,
    Ap,
}

#[derive(Clone)]
pub enum Sock {
    Tcp(Side, SocketHandle),
    /// A server: its port, the sockets listening on it, how many should
    /// listen on each interface (`refill_listeners`).
    Listen(u16, Vec<(Side, SocketHandle)>, u8),
    Udp(Side, SocketHandle),
}

/// MicroPython's errno numbers (`connect()`'s failures).
const ETIMEDOUT: i64 = 110;
const ECONNREFUSED: i64 = 111;
const EHOSTUNREACH: i64 = 113;

/// `select`'s bits (`_ready()`): POLLIN, POLLOUT, POLLERR.
const POLLIN: i64 = 1;
const POLLOUT: i64 = 4;
const POLLERR: i64 = 8;

/// `n` zeroed items, or `MemoryError` (not a panic) when the heap is out.
fn buffer<T: Clone>(n: usize, zero: T) -> Result<Vec<T>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)?;
    v.resize(n, zero);
    Ok(v)
}

fn tcp_socket() -> Result<tcp::Socket<'static>, Error> {
    let mut s = tcp::Socket::new(
        tcp::SocketBuffer::new(buffer(TCP_RX, 0u8)?),
        tcp::SocketBuffer::new(buffer(TCP_TX, 0u8)?),
    );
    // A peer that vanishes (out of range, unplugged) ends the connection
    s.set_keep_alive(Some(smoltcp::time::Duration::from_secs(30)));
    s.set_timeout(Some(smoltcp::time::Duration::from_secs(60)));
    Ok(s)
}

fn udp_socket() -> Result<udp::Socket<'static>, Error> {
    Ok(udp::Socket::new(
        udp::PacketBuffer::new(
            buffer(UDP_PACKETS, udp::PacketMetadata::EMPTY)?,
            buffer(UDP_RX, 0u8)?,
        ),
        udp::PacketBuffer::new(buffer(2, udp::PacketMetadata::EMPTY)?, buffer(UDP_TX, 0u8)?),
    ))
}

fn heap_free() -> usize {
    esp_alloc::HEAP.free()
}

fn ms_now() -> u64 {
    esp_hal::time::Instant::now()
        .duration_since_epoch()
        .as_millis()
}

impl Wifi {
    fn net(&mut self, side: Side) -> &mut Net {
        match side {
            Side::Sta => &mut self.sta,
            Side::Ap => &mut self.ap,
        }
    }

    fn net_ref(&self, side: Side) -> &Net {
        match side {
            Side::Sta => &self.sta,
            Side::Ap => &self.ap,
        }
    }

    /// Whether a socket of `cost` bytes leaves the driver its `RESERVE`:
    /// if not, the closed connections still saying goodbye go now.
    fn make_room(&mut self, cost: usize) -> Result<(), Error> {
        if heap_free() >= cost + RESERVE {
            return Ok(());
        }
        for (side, handle, _) in core::mem::take(&mut self.closing) {
            let net = self.net(side);
            net.sockets.get_mut::<tcp::Socket>(handle).abort();
            net.poll();
            net.sockets.remove(handle);
        }
        if heap_free() >= cost + RESERVE {
            Ok(())
        } else {
            Err(Error::OutOfMemory)
        }
    }

    /// A new TCP socket in `side`'s interface, if there's room.
    fn add_tcp(&mut self, side: Side) -> Result<SocketHandle, Error> {
        self.make_room(TCP_COST)?;
        let s = tcp_socket()?;
        Ok(self.net(side).sockets.add(s))
    }

    /// Tops up a server's listening sockets (one is used by each
    /// connection accepted) as far as the memory allows; whether any listen.
    fn refill_listeners(&mut self, index: usize) -> bool {
        let want = |on: bool, per_side: u8| if on { per_side as usize } else { 0 };
        match &self.socks[index] {
            Some(Sock::Listen(_, handles, per_side))
                if handles.len()
                    < want(self.sta_active, *per_side) + want(self.ap_active, *per_side) => {}
            Some(Sock::Listen(_, handles, _)) => return !handles.is_empty(),
            _ => return false,
        }
        // (taken out while it grows: `add_tcp` borrows the whole `Wifi`)
        let Some(Sock::Listen(port, handles, per_side)) = self.socks[index].take() else {
            return false;
        };
        let mut handles = handles;
        for side in [Side::Sta, Side::Ap] {
            let on = match side {
                Side::Sta => self.sta_active,
                Side::Ap => self.ap_active,
            };
            let have = handles.iter().filter(|(s, _)| *s == side).count();
            for _ in have..want(on, per_side) {
                let Ok(handle) = self.add_tcp(side) else {
                    break;
                };
                let s = self.net(side).sockets.get_mut::<tcp::Socket>(handle);
                if s.listen(port).is_err() {
                    self.net(side).sockets.remove(handle);
                    break;
                }
                handles.push((side, handle));
            }
        }
        let any = !handles.is_empty();
        self.socks[index] = Some(Sock::Listen(port, handles, per_side));
        any
    }

    fn free_slot(&self) -> Result<usize, Error> {
        self.socks
            .iter()
            .position(Option::is_none)
            .ok_or(Error::OutOfMemory) // "too many sockets"
    }

    fn sock(&self, n: i64) -> Result<&Sock, Error> {
        usize::try_from(n)
            .ok()
            .and_then(|i| self.socks.get(i))
            .and_then(Option::as_ref)
            .ok_or(Error::IoError) // closed (EBADF)
    }

    fn tcp_of(&self, n: i64) -> Result<(Side, SocketHandle), Error> {
        match self.sock(n)? {
            Sock::Tcp(side, h) => Ok((*side, *h)),
            _ => Err(Error::IoError),
        }
    }

    fn udp_of(&self, n: i64) -> Result<(Side, SocketHandle), Error> {
        match self.sock(n)? {
            Sock::Udp(side, h) => Ok((*side, *h)),
            _ => Err(Error::IoError),
        }
    }

    /// A local port for a client socket (49152-65535, in turn).
    fn ephemeral_port(&mut self) -> u16 {
        self.next_port = if self.next_port < 49152 || self.next_port == u16::MAX {
            49152
        } else {
            self.next_port + 1
        };
        self.next_port
    }

    /// The interface `ip` is reached through.
    fn side_for(&self, ip: Ipv4Address) -> Result<Side, Error> {
        let ap_net = Ipv4Cidr::new(AP_IP, AP_PREFIX);
        if self.ap_active && ap_net.contains_addr(&ip) {
            return Ok(Side::Ap);
        }
        if self.sta_active && self.ip.is_some() {
            return Ok(Side::Sta);
        }
        Err(Error::IoError) // not connected (EHOSTUNREACH)
    }

    /// The interface a server or a UDP socket is on: the station when it's
    /// on, otherwise the access point.
    fn default_side(&self) -> Result<Side, Error> {
        if self.sta_active {
            Ok(Side::Sta)
        } else if self.ap_active {
            Ok(Side::Ap)
        } else {
            Err(Error::IoError)
        }
    }

    /// Polls both interfaces until `done` gives a result, `timeout_ms`
    /// passes (< 0: never; `OSError`) or Ctrl-C.
    fn wait_io<T>(
        &mut self,
        timeout_ms: i64,
        mut done: impl FnMut(&mut Self) -> Option<Result<T, Error>>,
    ) -> Result<T, Error> {
        let start = ms_now();
        loop {
            self.poll();
            if let Some(result) = done(self) {
                return result;
            }
            if crate::ABORT.load(Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            if timeout_ms >= 0 && ms_now() - start >= timeout_ms as u64 {
                return Err(Error::IoError); // timed out (ETIMEDOUT)
            }
        }
    }

    /// `socket.connect((host, port))` for TCP: a connection, once the peer
    /// has accepted it (its number), or minus MicroPython's errno for why
    /// not: `ECONNREFUSED`, `ETIMEDOUT`, `EHOSTUNREACH` (not connected).
    pub fn tcp_open(&mut self, host: &str, port: u16, timeout_ms: i64) -> Result<i64, Error> {
        if port == 0 {
            return Err(Error::ValueError);
        }
        let slot = self.free_slot()?;
        let resolve_ms = if timeout_ms < 0 {
            5000
        } else {
            timeout_ms as u64
        };
        let ip = self.resolve(host, resolve_ms)?;
        let Ok(side) = self.side_for(ip) else {
            return Ok(-EHOSTUNREACH);
        };
        let local = self.ephemeral_port();
        let handle = self.add_tcp(side)?;
        let net = self.net(side);
        let connected = net.sockets.get_mut::<tcp::Socket>(handle).connect(
            net.iface.context(),
            (IpAddress::Ipv4(ip), port),
            local,
        );
        if connected.is_err() {
            self.net(side).sockets.remove(handle);
            return Err(Error::ValueError);
        }
        let result = self.wait_io(timeout_ms, |wifi| {
            let s = wifi.net(side).sockets.get::<tcp::Socket>(handle);
            match s.state() {
                tcp::State::Established => Some(Ok(true)),
                tcp::State::SynSent | tcp::State::SynReceived => None,
                _ => Some(Ok(false)), // refused (a RST), or no answer at all
            }
        });
        let code = match result {
            Ok(true) => {
                self.socks[slot] = Some(Sock::Tcp(side, handle));
                return Ok(slot as i64);
            }
            Ok(false) => -ECONNREFUSED,
            Err(Error::IoError) => -ETIMEDOUT,
            Err(e) => {
                self.drop_tcp(side, handle);
                return Err(e);
            }
        };
        self.drop_tcp(side, handle);
        Ok(code)
    }

    /// A connection that never was: reset and gone.
    fn drop_tcp(&mut self, side: Side, handle: SocketHandle) {
        let net = self.net(side);
        net.sockets.get_mut::<tcp::Socket>(handle).abort();
        net.poll(); // the RST
        net.sockets.remove(handle);
    }

    /// `send()` (some of `data`, at least one byte) and `sendall()` (all of
    /// it, `all`): how many bytes went into the send buffer.
    pub fn tcp_send(
        &mut self,
        n: i64,
        data: &[u8],
        timeout_ms: i64,
        all: bool,
    ) -> Result<i64, Error> {
        let (side, handle) = self.tcp_of(n)?;
        let mut sent = 0;
        let start = ms_now();
        while sent < data.len() {
            let left = if timeout_ms < 0 {
                -1
            } else {
                (timeout_ms - (ms_now() - start) as i64).max(0)
            };
            let wrote = self.wait_io(left, |wifi| {
                let s = wifi.net(side).sockets.get_mut::<tcp::Socket>(handle);
                if !s.may_send() {
                    return Some(Err(Error::IoError)); // closed (EPIPE, ECONNRESET)
                }
                if !s.can_send() {
                    return None;
                }
                Some(s.send_slice(&data[sent..]).map_err(|_| Error::IoError))
            });
            match wrote {
                Ok(k) => sent += k,
                // A timeout after part of it: how much went (as MicroPython)
                Err(Error::IoError) if sent > 0 && !all => break,
                Err(e) => return Err(e),
            }
            self.net(side).poll(); // send it now
            if !all {
                break;
            }
        }
        Ok(sent as i64)
    }

    /// `recv()`: up to `out.len()` bytes, or 0 when the peer has closed;
    /// `line`: up to the first `\n` (`readline()`).
    pub fn tcp_recv(
        &mut self,
        n: i64,
        out: &mut [u8],
        timeout_ms: i64,
        line: bool,
    ) -> Result<usize, Error> {
        let (side, handle) = self.tcp_of(n)?;
        if out.is_empty() {
            return Ok(0);
        }
        self.wait_io(timeout_ms, |wifi| {
            let s = wifi.net(side).sockets.get_mut::<tcp::Socket>(handle);
            if s.can_recv() {
                let got = s.recv(|buf| {
                    let mut k = buf.len().min(out.len());
                    if line {
                        if let Some(i) = buf[..k].iter().position(|&b| b == b'\n') {
                            k = i + 1;
                        }
                    }
                    out[..k].copy_from_slice(&buf[..k]);
                    (k, k)
                });
                return Some(Ok(got.unwrap_or(0)));
            }
            if !s.may_recv() {
                return Some(Ok(0)); // the peer closed (or reset) it
            }
            None
        })
        .inspect(|_| {
            // A window update for the peer, now that there is room
            self.net(side).poll();
        })
    }

    /// `listen()`: a server on `port`, listening on the interfaces that are
    /// on, with `backlog` connections waiting on each.
    pub fn tcp_listen(&mut self, port: u16, backlog: i64) -> Result<i64, Error> {
        if port == 0 {
            return Err(Error::ValueError);
        }
        let slot = self.free_slot()?;
        let mut sides = Vec::new();
        if self.sta_active {
            sides.push(Side::Sta);
        }
        if self.ap_active {
            sides.push(Side::Ap);
        }
        if sides.is_empty() {
            return Err(Error::IoError);
        }
        // A port another server listens on: EADDRINUSE
        if self
            .socks
            .iter()
            .flatten()
            .any(|s| matches!(s, Sock::Listen(p, _, _) if *p == port))
        {
            return Err(Error::IoError);
        }
        let backlog = (backlog.max(1) as usize).min(MAX_BACKLOG) as u8;
        self.socks[slot] = Some(Sock::Listen(port, Vec::new(), backlog));
        if !self.refill_listeners(slot) {
            self.socks[slot] = None;
            return Err(Error::OutOfMemory);
        }
        Ok(slot as i64)
    }

    /// `accept()`: the next connection to a server, as a socket of its own
    /// (another socket listens in its place), and the peer's address.
    pub fn tcp_accept(&mut self, n: i64, timeout_ms: i64) -> Result<(i64, IpEndpoint), Error> {
        let Sock::Listen(..) = self.sock(n)? else {
            return Err(Error::IoError);
        };
        let slot = self.free_slot()?;
        let index = n as usize;
        let (i, side, handle) = self.wait_io(timeout_ms, |wifi| {
            // (sockets that couldn't be made before: now, if memory allows)
            wifi.refill_listeners(index);
            let Some(Sock::Listen(_, handles, _)) = wifi.socks[index].as_ref() else {
                return Some(Err(Error::IoError));
            };
            for (i, &(side, handle)) in handles.iter().enumerate() {
                let state = wifi
                    .net_ref(side)
                    .sockets
                    .get::<tcp::Socket>(handle)
                    .state();
                if !matches!(
                    state,
                    tcp::State::Listen | tcp::State::SynReceived | tcp::State::Closed
                ) {
                    return Some(Ok((i, side, handle)));
                }
            }
            None
        })?;
        let peer = self
            .net(side)
            .sockets
            .get::<tcp::Socket>(handle)
            .remote_endpoint()
            .ok_or(Error::IoError)?;
        // Another socket listens in its place (when there is room)
        if let Some(Sock::Listen(_, handles, _)) = self.socks[index].as_mut() {
            handles.swap_remove(i);
        }
        self.socks[slot] = Some(Sock::Tcp(side, handle));
        self.refill_listeners(index);
        Ok((slot as i64, peer))
    }

    /// A UDP socket on `port` (0: one of its own).
    pub fn udp_open(&mut self, port: u16) -> Result<i64, Error> {
        let slot = self.free_slot()?;
        let side = self.default_side()?;
        let port = if port == 0 {
            self.ephemeral_port()
        } else {
            port
        };
        self.make_room(UDP_COST)?;
        let mut s = udp_socket()?;
        s.bind(port).map_err(|_| Error::ValueError)?;
        let handle = self.net(side).sockets.add(s);
        self.socks[slot] = Some(Sock::Udp(side, handle));
        Ok(slot as i64)
    }

    /// `sendto()`: one datagram.
    pub fn udp_sendto(
        &mut self,
        n: i64,
        data: &[u8],
        host: &str,
        port: u16,
        timeout_ms: i64,
    ) -> Result<i64, Error> {
        let (side, handle) = self.udp_of(n)?;
        if data.len() > UDP_TX || port == 0 {
            return Err(Error::ValueError);
        }
        let ip = self.resolve(host, 5000)?;
        let to = IpEndpoint::new(IpAddress::Ipv4(ip), port);
        self.wait_io(timeout_ms, |wifi| {
            let s = wifi.net(side).sockets.get_mut::<udp::Socket>(handle);
            match s.send_slice(data, to) {
                Ok(()) => Some(Ok(())),
                Err(udp::SendError::BufferFull) => None,
                Err(_) => Some(Err(Error::IoError)),
            }
        })?;
        self.net(side).poll();
        Ok(data.len() as i64)
    }

    /// `recvfrom()`: the next datagram (its first `out.len()` bytes) and
    /// where it came from.
    pub fn udp_recvfrom(
        &mut self,
        n: i64,
        out: &mut [u8],
        timeout_ms: i64,
    ) -> Result<(usize, IpEndpoint), Error> {
        let (side, handle) = self.udp_of(n)?;
        self.wait_io(timeout_ms, |wifi| {
            let s = wifi.net(side).sockets.get_mut::<udp::Socket>(handle);
            match s.recv() {
                Ok((data, meta)) => {
                    let k = data.len().min(out.len());
                    out[..k].copy_from_slice(&data[..k]);
                    Some(Ok((k, meta.endpoint)))
                }
                Err(_) => None,
            }
        })
    }

    /// What a socket can do now, for `select`: POLLIN (data, a connection
    /// waiting, or the peer closed), POLLOUT, POLLERR (closed).
    pub fn sock_ready(&mut self, n: i64) -> Result<i64, Error> {
        self.poll();
        let bits = match self.sock(n)?.clone() {
            Sock::Tcp(side, handle) => {
                let s = self.net(side).sockets.get::<tcp::Socket>(handle);
                let mut bits = 0;
                if s.can_recv() || !s.may_recv() {
                    bits |= POLLIN;
                }
                if s.can_send() {
                    bits |= POLLOUT;
                }
                if s.state() == tcp::State::Closed {
                    bits |= POLLERR;
                }
                bits
            }
            Sock::Listen(_, handles, _) => {
                let waiting = handles.iter().any(|&(side, handle)| {
                    !matches!(
                        self.net(side).sockets.get::<tcp::Socket>(handle).state(),
                        tcp::State::Listen | tcp::State::SynReceived | tcp::State::Closed
                    )
                });
                if waiting {
                    POLLIN
                } else {
                    0
                }
            }
            Sock::Udp(side, handle) => {
                let s = self.net(side).sockets.get::<udp::Socket>(handle);
                (if s.can_recv() { POLLIN } else { 0 }) | (if s.can_send() { POLLOUT } else { 0 })
            }
        };
        Ok(bits)
    }

    /// `close()`: a connection says goodbye in the background (FIN); a
    /// server and a UDP socket go at once. Closing twice does nothing.
    pub fn sock_close(&mut self, n: i64) {
        let Some(sock) = usize::try_from(n)
            .ok()
            .and_then(|i| self.socks.get_mut(i))
            .and_then(Option::take)
        else {
            return;
        };
        match sock {
            Sock::Tcp(side, handle) => {
                self.net(side)
                    .sockets
                    .get_mut::<tcp::Socket>(handle)
                    .close();
                self.net(side).poll();
                self.closing
                    .push((side, handle, ms_now() + CLOSE_LINGER_MS));
            }
            Sock::Listen(_, handles, _) => {
                for (side, handle) in handles {
                    let net = self.net(side);
                    net.sockets.get_mut::<tcp::Socket>(handle).abort();
                    net.poll();
                    net.sockets.remove(handle);
                }
            }
            Sock::Udp(side, handle) => {
                self.net(side).sockets.remove(handle);
            }
        }
    }

    /// Frees the closed connections that have said goodbye (or took too
    /// long). Called from `poll`.
    pub(super) fn reap_closed(&mut self) {
        if self.closing.is_empty() {
            return;
        }
        let now = ms_now();
        let mut i = 0;
        while i < self.closing.len() {
            let (side, handle, deadline) = self.closing[i];
            let s = self.net(side).sockets.get_mut::<tcp::Socket>(handle);
            let done = matches!(s.state(), tcp::State::Closed | tcp::State::TimeWait);
            if done || now >= deadline {
                if !done {
                    s.abort();
                    self.net(side).poll();
                }
                self.net(side).sockets.remove(handle);
                self.closing.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// After a soft reset: every script socket goes (connections reset).
    pub fn close_all_sockets(&mut self) {
        for n in 0..MAX_SOCKETS {
            if let Some(Sock::Tcp(side, handle)) = self.socks[n] {
                self.net(side)
                    .sockets
                    .get_mut::<tcp::Socket>(handle)
                    .abort();
                self.net(side).poll();
                self.socks[n] = None;
                self.net(side).sockets.remove(handle);
            } else {
                self.sock_close(n as i64);
            }
        }
        for (side, handle, _) in core::mem::take(&mut self.closing) {
            self.net(side).sockets.remove(handle);
        }
    }
}
