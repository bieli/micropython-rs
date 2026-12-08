//! The PC's network for `socket` (`modules/socket.py`), as the native module
//! `_net`: TCP clients and servers, UDP, name lookups, through the OS
//! (`std::net`: Linux, macOS, Windows). IPv4 and IPv6.
//!
//! As `devices` does: each socket a handle, errors a negative errno with
//! words for `_net.error(errno)`. The numbers are MicroPython's (Linux's) on
//! every OS, so a script's `e.errno == errno.ETIMEDOUT` (110) holds on
//! Windows too. Waits go in slices, so Ctrl-C stops them; a timeout of -1
//! waits for ever, 0 not at all (`EAGAIN` when nothing is there).
//!
//! `tls_wrap` makes a connected TCP socket a TLS client's (`tls`, for
//! `ssl`): `send`, `recv`, `ready` and `close` then carry its plain text.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use micropython_rs::{Arg, Error, HwFn, Module, Returns};
use rustls::{ClientConnection, StreamOwned};

use crate::bridge::ABORT;
use crate::tls;

pub const NET_MODULE: Module = Module {
    name: "_net",
    doc: "The PC's network for socket: TCP, UDP, name lookups",
    functions: &[
        HwFn::new(
            "getaddrinfo",
            "host, port",
            "[(family, ip, port)] (or -errno)",
        )
        .returning_values(),
        HwFn::new(
            "tcp_connect",
            "ip, port, timeout_ms",
            "A connected socket's handle (or -errno)",
        ),
        HwFn::new(
            "tcp_listen",
            "ip, port, backlog",
            "A listening socket's handle (or -errno)",
        ),
        HwFn::new(
            "accept",
            "h, timeout_ms",
            "(handle, ip, port) of a new connection (or -errno)",
        )
        .returning_values(),
        HwFn::new("udp_bind", "ip, port", "A UDP socket's handle (or -errno)"),
        HwFn::new("send", "h, data", "Bytes sent (or -errno)"),
        HwFn::new("sendto", "h, data, ip, port", "Bytes sent (or -errno)"),
        HwFn::new(
            "recv",
            "h, n, timeout_ms",
            "Up to n bytes, b'' at the end (or -errno)",
        )
        .returning_values(),
        HwFn::new(
            "recvfrom",
            "h, n, timeout_ms",
            "(data, ip, port) (or -errno)",
        )
        .returning_values(),
        HwFn::new("name", "h", "(ip, port) of the socket's own end").returning_values(),
        HwFn::new("broadcast", "h, on", "SO_BROADCAST on a UDP socket"),
        HwFn::new(
            "ready",
            "h",
            "What the socket can do now: POLLIN 1, POLLOUT 4, POLLERR 8 (or -errno)",
        ),
        HwFn::with_args(
            "tls_wrap",
            5,
            5,
            "h, server_hostname, verify, cadata, timeout_ms",
            "Makes connected TCP socket h a TLS client's: the handshake (0 or -errno)",
        ),
        HwFn::new(
            "tls_peercert",
            "h",
            "The server's certificate (DER) of TLS socket h (or -errno)",
        )
        .returning_values(),
        HwFn::new("close", "h", "Closes the socket"),
        HwFn::new("error", "errno", "The last error's words").returning_values(),
    ],
    constants: &[],
};

/// How long a wait goes without looking at Ctrl-C.
const SLICE: Duration = Duration::from_millis(20);

/// MicroPython's errno numbers (Linux's), with their names.
const EAGAIN: i32 = 11;
const EINVAL: i32 = 22;
const ETIMEDOUT: i32 = 110;
const ERRNOS: &[(i32, &str)] = &[
    (1, "EPERM"),
    (2, "ENOENT"),
    (5, "EIO"),
    (9, "EBADF"),
    (11, "EAGAIN"),
    (13, "EACCES"),
    (22, "EINVAL"),
    (32, "EPIPE"),
    (98, "EADDRINUSE"),
    (99, "EADDRNOTAVAIL"),
    (101, "ENETUNREACH"),
    (103, "ECONNABORTED"),
    (104, "ECONNRESET"),
    (107, "ENOTCONN"),
    (110, "ETIMEDOUT"),
    (111, "ECONNREFUSED"),
    (113, "EHOSTUNREACH"),
];

/// An OS error as MicroPython's errno.
fn errno(err: &io::Error) -> i32 {
    match err.kind() {
        ErrorKind::PermissionDenied => 13,
        ErrorKind::ConnectionRefused => 111,
        ErrorKind::ConnectionReset => 104,
        ErrorKind::ConnectionAborted => 103,
        ErrorKind::NotConnected => 107,
        ErrorKind::AddrInUse => 98,
        ErrorKind::AddrNotAvailable => 99,
        ErrorKind::BrokenPipe => 32,
        ErrorKind::WouldBlock => EAGAIN,
        ErrorKind::TimedOut => ETIMEDOUT,
        ErrorKind::InvalidInput => EINVAL,
        ErrorKind::HostUnreachable => 113,
        ErrorKind::NetworkUnreachable => 101,
        _ => 5,
    }
}

#[derive(Debug)]
struct Failure {
    errno: i32,
    text: String,
    interrupted: bool,
}

impl Failure {
    fn new(errno: i32, text: String) -> Failure {
        Failure {
            errno,
            text,
            interrupted: false,
        }
    }

    fn io(err: io::Error, what: &str) -> Failure {
        let words = err.to_string();
        let words = words.split(" (os error").next().unwrap_or("").to_string();
        Failure::new(errno(&err), format!("{what}: {words}"))
    }
}

type Result<T> = std::result::Result<T, Failure>;

enum Sock {
    Tcp(TcpStream),
    /// A listening socket, and the connection `ready` took from it (the
    /// next `accept`'s).
    Listener(TcpListener, Option<(TcpStream, SocketAddr)>),
    Udp(UdpSocket),
    /// A TLS client's connection (`tls_wrap`)
    Tls(Box<Tls>),
}

type Tls = StreamOwned<ClientConnection, TcpStream>;

/// A TLS error (a certificate refused, an alert) as `EIO`, in rustls's words.
fn tls_failure(err: io::Error, what: &str) -> Failure {
    if err.kind() == ErrorKind::InvalidData {
        Failure::new(5, format!("{what}: {err}"))
    } else {
        Failure::io(err, what)
    }
}

/// The TLS handshake, in slices (Ctrl-C, the timeout).
fn handshake(t: &mut Tls, timeout_ms: i64) -> Result<()> {
    let what = "TLS handshake";
    let end = deadline(timeout_ms);
    t.sock
        .set_nonblocking(false)
        .map_err(|e| Failure::io(e, what))?;
    while t.conn.is_handshaking() {
        let wait = slice(end, what)?;
        t.sock
            .set_read_timeout(Some(wait))
            .map_err(|e| Failure::io(e, what))?;
        match t.conn.complete_io(&mut t.sock) {
            Ok((0, 0)) if t.conn.is_handshaking() => {
                return Err(Failure::new(
                    104,
                    format!("{what}: the server closed the connection"),
                ))
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(tls_failure(e, what)),
        }
    }
    Ok(())
}

/// `select`'s events (MicroPython's numbers).
const POLLIN: i64 = 1;
const POLLOUT: i64 = 4;
const POLLERR: i64 = 8;

#[derive(Default)]
pub struct Net {
    /// Handle h is `socks[h - 1]`
    socks: Vec<Option<Sock>>,
    errno: i32,
    text: String,
}

fn ip_arg(arg: &Arg<'_>) -> std::result::Result<String, Error> {
    match *arg {
        Arg::Str(s) => Ok(s.to_string()),
        _ => Err(Error::TypeError),
    }
}

fn data_arg<'a>(arg: &Arg<'a>) -> std::result::Result<&'a [u8], Error> {
    match *arg {
        Arg::Bytes(b) => Ok(b),
        Arg::Str(s) => Ok(s.as_bytes()),
        _ => Err(Error::TypeError),
    }
}

/// An address from an IP's text (`''`: any) or a host's name, and a port.
fn addr(host: &str, port: i64) -> Result<SocketAddr> {
    let port = u16::try_from(port).map_err(|_| Failure::new(EINVAL, format!("port {port}")))?;
    if host.is_empty() {
        return Ok(SocketAddr::new(IpAddr::from([0, 0, 0, 0]), port));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    lookup(host, port.into())?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::new(2, format!("no address for '{host}'")))
}

/// A timeout's end: `None` for ever.
fn deadline(timeout_ms: i64) -> Option<Instant> {
    (timeout_ms >= 0).then(|| Instant::now() + Duration::from_millis(timeout_ms as u64))
}

/// How long the next wait may be, or the error when the time is up (or
/// Ctrl-C was pressed).
fn slice(end: Option<Instant>, what: &str) -> Result<Duration> {
    if ABORT.load(Ordering::Relaxed) {
        return Err(Failure {
            errno: 4,
            text: String::new(),
            interrupted: true,
        });
    }
    match end {
        None => Ok(SLICE),
        Some(end) => {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                Err(Failure::new(ETIMEDOUT, format!("{what}: timed out")))
            } else {
                Ok(left.min(SLICE))
            }
        }
    }
}

/// Retries `op` while it would block, in slices, until `end`. A timeout of 0
/// (an `end` already past) tries once: `EAGAIN`.
fn waiting<T>(
    timeout_ms: i64,
    what: &str,
    mut set_wait: impl FnMut(Option<Duration>) -> io::Result<()>,
    mut op: impl FnMut() -> io::Result<T>,
) -> Result<T> {
    let end = deadline(timeout_ms);
    loop {
        let wait = if timeout_ms == 0 {
            None
        } else {
            Some(slice(end, what)?)
        };
        set_wait(wait).map_err(|e| Failure::io(e, what))?;
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if timeout_ms == 0 {
                    return Err(Failure::new(EAGAIN, format!("{what}: nothing yet")));
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(Failure::io(e, what)),
        }
    }
}

impl Net {
    fn add(&mut self, sock: Sock) -> i64 {
        match self.socks.iter().position(Option::is_none) {
            Some(i) => {
                self.socks[i] = Some(sock);
                i as i64 + 1
            }
            None => {
                self.socks.push(Some(sock));
                self.socks.len() as i64
            }
        }
    }

    fn sock(&mut self, h: i64) -> Result<&mut Sock> {
        usize::try_from(h - 1)
            .ok()
            .and_then(|i| self.socks.get_mut(i))
            .and_then(Option::as_mut)
            .ok_or_else(|| Failure::new(9, "the socket is closed".into()))
    }

    /// Closes every socket (a soft reset).
    pub fn close_all(&mut self) {
        self.socks.clear();
    }

    fn fail(&mut self, err: Failure) -> std::result::Result<i64, Error> {
        if err.interrupted {
            return Err(Error::Interrupted);
        }
        self.errno = err.errno;
        self.text = err.text;
        Ok(-i64::from(err.errno))
    }

    pub fn call(
        &mut self,
        name: &str,
        args: &[Arg<'_>],
    ) -> std::result::Result<Option<i64>, Error> {
        let int = |i: usize| args[i].int();
        let result = match name {
            "tcp_connect" => self.tcp_connect(&ip_arg(&args[0])?, int(1)?, int(2)?),
            "tcp_listen" => self.tcp_listen(&ip_arg(&args[0])?, int(1)?),
            "udp_bind" => self.udp_bind(&ip_arg(&args[0])?, int(1)?),
            "send" => self.send(int(0)?, data_arg(&args[1])?),
            "sendto" => self.sendto(int(0)?, data_arg(&args[1])?, &ip_arg(&args[2])?, int(3)?),
            "broadcast" => self.broadcast(int(0)?, int(1)? != 0),
            "ready" => self.ready(int(0)?),
            "tls_wrap" => self.tls_wrap(
                int(0)?,
                &ip_arg(&args[1])?,
                int(2)? != 0,
                data_arg(&args[3])?,
                int(4)?,
            ),
            "close" => {
                if let Some(slot) = usize::try_from(int(0)? - 1)
                    .ok()
                    .and_then(|i| self.socks.get_mut(i))
                {
                    match slot {
                        Some(Sock::Tcp(s)) => {
                            let _ = s.shutdown(Shutdown::Both);
                        }
                        Some(Sock::Tls(t)) => {
                            // (the server is told: close_notify)
                            t.conn.send_close_notify();
                            let _ = t.sock.set_nonblocking(false);
                            while t.conn.wants_write() {
                                if t.conn.write_tls(&mut t.sock).is_err() {
                                    break;
                                }
                            }
                            let _ = t.sock.shutdown(Shutdown::Both);
                        }
                        _ => {}
                    }
                    *slot = None;
                }
                return Ok(None);
            }
            _ => return Err(Error::UnknownIdentifier),
        };
        result.or_else(|e| self.fail(e)).map(Some)
    }

    pub fn call_values(
        &mut self,
        name: &str,
        args: &[Arg<'_>],
        out: &mut Returns<'_>,
    ) -> std::result::Result<(), Error> {
        let int = |i: usize| args[i].int();
        let result = match name {
            "error" => {
                let errno = int(0)? as i32;
                let words = if errno == self.errno {
                    self.text.clone()
                } else {
                    String::new()
                };
                let name = ERRNOS.iter().find(|(n, _)| *n == errno).map(|(_, s)| *s);
                return match (name, words.is_empty()) {
                    (Some(name), false) => out.str(&format!("{name}: {words}")),
                    (Some(name), true) => out.str(name),
                    (None, _) => out.str(&words),
                };
            }
            "getaddrinfo" => {
                let host = ip_arg(&args[0])?;
                match lookup(&host, int(1)?) {
                    Ok(found) => {
                        out.begin_list()?;
                        for a in found {
                            out.begin_tuple()?;
                            out.int(if a.is_ipv4() { 2 } else { 10 })?;
                            out.str(&a.ip().to_string())?;
                            out.int(a.port().into())?;
                            out.end()?;
                        }
                        return out.end();
                    }
                    Err(e) => Err(e),
                }
            }
            "accept" => match self.accept(int(0)?, int(1)?) {
                Ok((h, peer)) => {
                    out.begin_tuple()?;
                    out.int(h)?;
                    out.str(&peer.ip().to_string())?;
                    out.int(peer.port().into())?;
                    return out.end();
                }
                Err(e) => Err(e),
            },
            "recv" => match self.recv(int(0)?, int(1)?, int(2)?) {
                Ok(data) => return out.bytes(&data),
                Err(e) => Err(e),
            },
            "recvfrom" => match self.recvfrom(int(0)?, int(1)?, int(2)?) {
                Ok((data, from)) => {
                    out.begin_tuple()?;
                    out.bytes(&data)?;
                    out.str(&from.ip().to_string())?;
                    out.int(from.port().into())?;
                    return out.end();
                }
                Err(e) => Err(e),
            },
            "tls_peercert" => match self.sock(int(0)?) {
                Ok(Sock::Tls(t)) => match t.conn.peer_certificates().and_then(|c| c.first()) {
                    Some(cert) => return out.bytes(cert),
                    None => Err(Failure::new(107, "no certificate".into())),
                },
                Ok(_) => Err(Failure::new(EINVAL, "not a TLS socket".into())),
                Err(e) => Err(e),
            },
            "name" => match self.local_name(int(0)?) {
                Ok(a) => {
                    out.begin_tuple()?;
                    out.str(&a.ip().to_string())?;
                    out.int(a.port().into())?;
                    return out.end();
                }
                Err(e) => Err(e),
            },
            _ => return Err(Error::UnknownIdentifier),
        };
        match result {
            Ok(()) => Ok(()),
            Err(e) => {
                let n = self.fail(e)?;
                out.int(n)
            }
        }
    }

    fn tcp_connect(&mut self, ip: &str, port: i64, timeout_ms: i64) -> Result<i64> {
        let to = addr(ip, port)?;
        let what = format!("connecting to {to}");
        // The OS's own connect, on a thread, waited for in slices: Ctrl-C
        // and the timeout end the wait (the thread then ends by itself)
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(TcpStream::connect(to));
        });
        let end = deadline(timeout_ms);
        let stream = loop {
            match rx.recv_timeout(slice(end, &what)?) {
                Ok(result) => break result.map_err(|e| Failure::io(e, &what))?,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(Failure::new(5, format!("{what}: failed"))),
            }
        };
        let _ = stream.set_nodelay(true);
        Ok(self.add(Sock::Tcp(stream)))
    }

    /// Makes connected TCP socket `h` a TLS client's, after the handshake. A
    /// failed handshake closes the connection.
    fn tls_wrap(
        &mut self,
        h: i64,
        host: &str,
        verify: bool,
        cadata: &[u8],
        timeout_ms: i64,
    ) -> Result<i64> {
        let what = "TLS";
        if !matches!(self.sock(h)?, Sock::Tcp(_)) {
            return Err(Failure::new(EINVAL, "wrap a connected TCP socket".into()));
        }
        let config = tls::client_config(verify, cadata).map_err(|t| Failure::new(EINVAL, t))?;
        let slot = &mut self.socks[(h - 1) as usize];
        let Some(Sock::Tcp(stream)) = slot.take() else {
            return Err(Failure::new(EINVAL, "wrap a connected TCP socket".into()));
        };
        let peer = stream.peer_addr().map_err(|e| Failure::io(e, what))?;
        let name = tls::server_name(host, peer.ip()).map_err(|t| Failure::new(EINVAL, t))?;
        let conn =
            ClientConnection::new(config, name).map_err(|e| Failure::new(EINVAL, e.to_string()))?;
        let mut t = Box::new(StreamOwned::new(conn, stream));
        handshake(&mut t, timeout_ms)?;
        *slot = Some(Sock::Tls(t));
        Ok(0)
    }

    fn tcp_listen(&mut self, ip: &str, port: i64) -> Result<i64> {
        let at = addr(ip, port)?;
        let listener =
            TcpListener::bind(at).map_err(|e| Failure::io(e, &format!("listening on {at}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| Failure::io(e, "listening"))?;
        Ok(self.add(Sock::Listener(listener, None)))
    }

    fn accept(&mut self, h: i64, timeout_ms: i64) -> Result<(i64, SocketAddr)> {
        let Sock::Listener(listener, taken) = self.sock(h)? else {
            return Err(Failure::new(EINVAL, "accept() needs listen() first".into()));
        };
        let end = deadline(timeout_ms);
        let (stream, peer) = loop {
            if let Some(pair) = taken.take() {
                break pair;
            }
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if timeout_ms == 0 {
                        return Err(Failure::new(EAGAIN, "accept: no connection yet".into()));
                    }
                    std::thread::sleep(slice(end, "accept")?);
                }
                Err(e) => return Err(Failure::io(e, "accept")),
            }
        };
        stream
            .set_nonblocking(false)
            .map_err(|e| Failure::io(e, "accept"))?;
        let _ = stream.set_nodelay(true);
        Ok((self.add(Sock::Tcp(stream)), peer))
    }

    fn udp_bind(&mut self, ip: &str, port: i64) -> Result<i64> {
        let at = addr(ip, port)?;
        let sock = UdpSocket::bind(at).map_err(|e| Failure::io(e, &format!("binding {at}")))?;
        Ok(self.add(Sock::Udp(sock)))
    }

    fn send(&mut self, h: i64, data: &[u8]) -> Result<i64> {
        // (after a recv() that didn't wait)
        match self.sock(h)? {
            Sock::Tcp(s) => s
                .set_nonblocking(false)
                .and_then(|()| s.write_all(data))
                .map(|()| data.len() as i64)
                .map_err(|e| Failure::io(e, "send")),
            Sock::Udp(s) => s
                .set_nonblocking(false)
                .and_then(|()| s.send(data))
                .map(|n| n as i64)
                .map_err(|e| Failure::io(e, "send")),
            Sock::Tls(t) => {
                let t = &mut **t;
                t.sock
                    .set_nonblocking(false)
                    .and_then(|()| rustls::Stream::new(&mut t.conn, &mut t.sock).write_all(data))
                    .map(|()| data.len() as i64)
                    .map_err(|e| tls_failure(e, "send"))
            }
            Sock::Listener(..) => Err(Failure::new(107, "send: a listening socket".into())),
        }
    }

    fn sendto(&mut self, h: i64, data: &[u8], ip: &str, port: i64) -> Result<i64> {
        let to = addr(ip, port)?;
        match self.sock(h)? {
            Sock::Udp(s) => s
                .set_nonblocking(false)
                .and_then(|()| s.send_to(data, to))
                .map(|n| n as i64)
                .map_err(|e| Failure::io(e, &format!("sendto {to}"))),
            _ => Err(Failure::new(EINVAL, "sendto() is for UDP sockets".into())),
        }
    }

    fn broadcast(&mut self, h: i64, on: bool) -> Result<i64> {
        match self.sock(h)? {
            Sock::Udp(s) => s
                .set_broadcast(on)
                .map(|()| 0)
                .map_err(|e| Failure::io(e, "SO_BROADCAST")),
            _ => Ok(0),
        }
    }

    fn recv(&mut self, h: i64, n: i64, timeout_ms: i64) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; n.clamp(0, 64 * 1024) as usize];
        let got = match self.sock(h)? {
            // (the wait is set on the handle that reads: a `try_clone`'s
            // timeout isn't the original's on Windows, whose read then
            // waited for ever)
            Sock::Tcp(s) => {
                let s: &TcpStream = s;
                waiting(
                    timeout_ms,
                    "recv",
                    |w| {
                        s.set_nonblocking(w.is_none())?;
                        s.set_read_timeout(w)
                    },
                    || { s }.read(&mut buf),
                )?
            }
            Sock::Udp(s) => {
                let s: &UdpSocket = s;
                waiting(
                    timeout_ms,
                    "recv",
                    |w| {
                        s.set_nonblocking(w.is_none())?;
                        s.set_read_timeout(w)
                    },
                    || s.recv(&mut buf),
                )?
            }
            Sock::Tls(t) => {
                let t = &mut **t;
                let sock: &TcpStream = &t.sock;
                let conn = &mut t.conn;
                waiting(
                    timeout_ms,
                    "recv",
                    |w| {
                        sock.set_nonblocking(w.is_none())?;
                        sock.set_read_timeout(w)
                    },
                    || match rustls::Stream::new(&mut *conn, &mut { sock }).read(&mut buf) {
                        // The connection closed without TLS's goodbye
                        // (close_notify), as many web servers do: its end
                        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(0),
                        other => other,
                    },
                )?
            }
            Sock::Listener(..) => return Err(Failure::new(107, "recv: a listening socket".into())),
        };
        buf.truncate(got);
        Ok(buf)
    }

    fn recvfrom(&mut self, h: i64, n: i64, timeout_ms: i64) -> Result<(Vec<u8>, SocketAddr)> {
        let mut buf = vec![0u8; n.clamp(0, 64 * 1024) as usize];
        let Sock::Udp(s) = self.sock(h)? else {
            return Err(Failure::new(EINVAL, "recvfrom() is for UDP sockets".into()));
        };
        let s: &UdpSocket = s;
        let (got, from) = waiting(
            timeout_ms,
            "recvfrom",
            |w| {
                s.set_nonblocking(w.is_none())?;
                s.set_read_timeout(w)
            },
            || s.recv_from(&mut buf),
        )?;
        buf.truncate(got);
        Ok((buf, from))
    }

    /// What socket `h` can do now, without waiting (`select`'s question):
    /// POLLIN when a read or accept would get something (or the end, or an
    /// error), POLLOUT when it may send (always, once connected: the OS
    /// takes the bytes), POLLERR for an error.
    fn ready(&mut self, h: i64) -> Result<i64> {
        let peeked = |r: io::Result<usize>| match r {
            Ok(_) => POLLIN | POLLOUT,
            Err(e) if e.kind() == ErrorKind::WouldBlock => POLLOUT,
            // (Windows: a datagram longer than the byte peeked; recv says)
            Err(_) => POLLIN | POLLOUT | POLLERR,
        };
        let mut byte = [0u8; 1];
        Ok(match self.sock(h)? {
            Sock::Tcp(s) => {
                s.set_nonblocking(true)
                    .map_err(|e| Failure::io(e, "ready"))?;
                let r = s.peek(&mut byte);
                let _ = s.set_nonblocking(false);
                peeked(r)
            }
            Sock::Udp(s) => {
                s.set_nonblocking(true)
                    .map_err(|e| Failure::io(e, "ready"))?;
                let r = s.peek_from(&mut byte).map(|(n, _)| n);
                let _ = s.set_nonblocking(false);
                peeked(r)
            }
            // What has come is decrypted now (and kept for recv): POLLIN only
            // for plain text, the end, or an error, not for a partial record
            // or a session ticket
            Sock::Tls(t) => {
                let t = &mut **t;
                t.sock
                    .set_nonblocking(true)
                    .map_err(|e| Failure::io(e, "ready"))?;
                let mut ended = false;
                loop {
                    match t.conn.read_tls(&mut t.sock) {
                        Ok(0) => {
                            ended = true;
                            break;
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                let _ = t.sock.set_nonblocking(false);
                match t.conn.process_new_packets() {
                    Ok(state)
                        if state.plaintext_bytes_to_read() > 0
                            || state.peer_has_closed()
                            || ended =>
                    {
                        POLLIN | POLLOUT
                    }
                    Ok(_) => POLLOUT,
                    Err(_) => POLLIN | POLLOUT | POLLERR,
                }
            }
            // (the listener doesn't block: its connection is kept for accept)
            Sock::Listener(listener, taken) => {
                if taken.is_none() {
                    match listener.accept() {
                        Ok(pair) => *taken = Some(pair),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                        Err(_) => return Ok(POLLIN | POLLERR),
                    }
                }
                if taken.is_some() {
                    POLLIN
                } else {
                    0
                }
            }
        })
    }

    fn local_name(&mut self, h: i64) -> Result<SocketAddr> {
        match self.sock(h)? {
            Sock::Tcp(s) => s.local_addr(),
            Sock::Listener(s, _) => s.local_addr(),
            Sock::Udp(s) => s.local_addr(),
            Sock::Tls(t) => t.sock.local_addr(),
        }
        .map_err(|e| Failure::io(e, "getsockname"))
    }
}

/// A host's addresses, IPv4 first (as most servers a board talks to).
fn lookup(host: &str, port: i64) -> Result<Vec<SocketAddr>> {
    let port = u16::try_from(port).map_err(|_| Failure::new(EINVAL, format!("port {port}")))?;
    let mut found: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| {
            Failure::new(
                2,
                format!(
                    "no address for '{host}' ({})",
                    e.to_string().split(" (os error").next().unwrap_or("")
                ),
            )
        })?
        .collect();
    found.sort_by_key(|a| !a.is_ipv4());
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errnos_as_micropython_numbers_them() {
        assert_eq!(errno(&io::Error::from(ErrorKind::TimedOut)), 110);
        assert_eq!(errno(&io::Error::from(ErrorKind::ConnectionRefused)), 111);
        assert_eq!(errno(&io::Error::from(ErrorKind::WouldBlock)), 11);
        assert!(addr("", 80).unwrap().ip().is_unspecified());
        assert_eq!(addr("127.0.0.1", 8080).unwrap().port(), 8080);
        assert!(addr("localhost", 80).unwrap().ip().is_loopback());
        assert!(addr("no-such-host.invalid", 80).is_err());
        assert!(addr("::1", 70000).is_err());
        let found = lookup("localhost", 80).unwrap();
        assert!(found.iter().any(|a| a.ip().is_loopback()));
    }
}
