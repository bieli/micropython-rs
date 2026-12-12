//! HTTPS: a TLS 1.3 client (`embedded-tls`: no_std, no allocator) on one
//! of the W5500's TCP sockets. The RP2040 does the cryptography (ECDHE on
//! P-256, AES-128-GCM, SHA-256); the W5500 carries the bytes. One session at
//! a time.
//!
//! The server's certificate is NOT verified (`UnsecureProvider`), as with
//! MicroPython's ssl module by default (CERT_NONE): the connection is
//! encrypted against eavesdroppers, but a machine in the middle could pose
//! as the server. The server name goes out (SNI), so virtual hosts work.
//!
//! RAM: the record buffers, 20.6 KB of statics (a TLS record can be 16 KB,
//! and few servers agree to smaller ones); the handshake runs on the main
//! stack (`STACK_NEEDED`).
//!
//! The random numbers: a ChaCha20 generator seeded from the ring
//! oscillator's random bit (ROSC.RANDOMBIT, 1024 samples) and the
//! microsecond timer, reseeded at every handshake.

use core::cell::UnsafeCell;

use embedded_io::{ErrorKind, ErrorType, Read, Write};
use embedded_tls::blocking::{Aes128GcmSha256, TlsConfig, TlsConnection, TlsContext};
use embedded_tls::UnsecureProvider;
use micropython_rs::Error;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha20Rng;

use crate::clock;
use crate::w5500::W5500;

/// The largest TLS record (16 KB of data plus its overhead).
const READ_BUF: usize = 16_640;
/// Writes: requests are small (a longer one goes as several records)
const WRITE_BUF: usize = 2048;

/// A W5500 TCP socket as the byte stream under TLS. (Its socket calls use
/// only the chip, not the driver's state: a fresh `W5500` value does.)
pub struct Tcp {
    n: u8,
}

/// How long a read waits for the server (the session's timeout).
static mut READ_TIMEOUT_US: u64 = 10_000_000;

#[derive(Debug)]
pub struct TcpError;

impl core::fmt::Display for TcpError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("W5500 TCP error")
    }
}

impl core::error::Error for TcpError {}

impl embedded_io::Error for TcpError {
    fn kind(&self) -> ErrorKind {
        ErrorKind::Other
    }
}

impl ErrorType for Tcp {
    type Error = TcpError;
}

impl Read for Tcp {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, TcpError> {
        // SAFETY: only the interpreter's thread runs TLS
        let timeout = unsafe { *core::ptr::addr_of!(READ_TIMEOUT_US) };
        let chunk = buf.len().min(2048);
        W5500::new()
            .tcp_recv(self.n, &mut buf[..chunk], timeout)
            .map_err(|e| {
                note_tcp(if matches!(e, Error::Interrupted) {
                    CTRL_C
                } else {
                    "TCP read: timeout"
                });
                TcpError
            })
    }
}

impl Write for Tcp {
    fn write(&mut self, buf: &[u8]) -> Result<usize, TcpError> {
        W5500::new().tcp_send(self.n, buf).map_err(|_| {
            note_tcp("TCP write failed (closed by the server?)");
            TcpError
        })?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> Result<(), TcpError> {
        Ok(())
    }
}

type Session = TlsConnection<'static, Tcp, Aes128GcmSha256>;

/// The stack a TLS call may take: a handshake took 8.2 KB (measured on
/// the painted free stack; the same with example.com, google.com,
/// github.com, wikipedia.org and httpbin.org: P-256 and the key schedule,
/// not the certificates), so 12 KB. TLS runs on the main stack, shared with
/// Python's calls (a stack of its own would take that RAM for good); a call
/// with less left raises RecursionError instead of faulting on the guard.
const STACK_NEEDED: usize = 12 * 1024;

/// Runs a TLS call if the stack has `STACK_NEEDED` left.
fn with_stack<R>(f: impl FnOnce() -> Result<R, Error>) -> Result<R, Error> {
    let marker = 0u8;
    let sp = core::hint::black_box(&marker) as *const u8 as usize;
    if sp < crate::stack_bottom() + STACK_NEEDED {
        return Err(Error::RecursionLimit);
    }
    note_tcp("");
    f()
}

struct Buffers {
    read: UnsafeCell<[u8; READ_BUF]>,
    write: UnsafeCell<[u8; WRITE_BUF]>,
}
// SAFETY: only the interpreter's thread uses them, and only one session at a time
unsafe impl Sync for Buffers {}

static BUFFERS: Buffers = Buffers {
    read: UnsafeCell::new([0; READ_BUF]),
    write: UnsafeCell::new([0; WRITE_BUF]),
};
static mut SESSION: Option<(u8, Session)> = None;
/// The read buffer is the Modbus server's (`lend_memory`).
static mut LENT: bool = false;

fn lent() -> bool {
    // SAFETY: only the interpreter's thread uses it
    unsafe { *core::ptr::addr_of!(LENT) }
}

/// The read buffer, for the Modbus server's tables: no TLS until
/// `memory_back`. `None` while a session has it, or when it is lent.
pub fn lend_memory() -> Option<&'static mut [u8; READ_BUF]> {
    if session().is_some() || lent() {
        return None;
    }
    // SAFETY: no session uses the buffer, and none starts while it is lent
    unsafe {
        *core::ptr::addr_of_mut!(LENT) = true;
        Some(&mut *BUFFERS.read.get())
    }
}

/// Ends the loan (the borrower has dropped its reference).
pub fn memory_back() {
    // SAFETY: only the interpreter's thread uses it
    unsafe { *core::ptr::addr_of_mut!(LENT) = false };
}

/// The last TLS error, as embedded-tls names it, with the TCP layer's
/// reason when it was that (lscpu: "TLS last error").
static mut LAST_ERROR: ([u8; 80], usize) = ([0; 80], 0);

fn note(e: embedded_tls::TlsError) -> Error {
    use core::fmt::Write;
    struct W<'b>(&'b mut [u8; 80], &'b mut usize);
    impl Write for W<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for &b in s.as_bytes() {
                if *self.1 < self.0.len() {
                    self.0[*self.1] = b;
                    *self.1 += 1;
                }
            }
            Ok(())
        }
    }
    // SAFETY: only the interpreter's thread runs TLS
    let (buf, len) = unsafe { &mut *core::ptr::addr_of_mut!(LAST_ERROR) };
    *len = 0;
    let mut w = W(buf, len);
    let _ = write!(w, "{:?}", e);
    if matches!(e, embedded_tls::TlsError::Io(_)) {
        let _ = write!(w, " ({})", tcp_error());
        if tcp_error() == CTRL_C {
            return Error::Interrupted;
        }
    }
    Error::IoError
}

/// The TCP layer's reason, which embedded-tls only sees as IoError.
static mut TCP_ERROR: &str = "";
/// The reason when Ctrl-C stopped a read (then KeyboardInterrupt).
const CTRL_C: &str = "TCP read: Ctrl-C";

fn note_tcp(why: &'static str) {
    // SAFETY: only the interpreter's thread runs TLS
    unsafe { *core::ptr::addr_of_mut!(TCP_ERROR) = why };
}

fn tcp_error() -> &'static str {
    // SAFETY: as note_tcp
    unsafe { *core::ptr::addr_of!(TCP_ERROR) }
}

pub fn last_error() -> &'static str {
    // SAFETY: as `note`
    let (buf, len) = unsafe { &*core::ptr::addr_of!(LAST_ERROR) };
    if *len == 0 {
        "none"
    } else {
        core::str::from_utf8(&buf[..*len]).unwrap_or("?")
    }
}

/// 32 bytes for the generator's seed: the ring oscillator's random bit
/// (it jitters against the crystal-clocked CPU), folded with the timer.
fn seed() -> [u8; 32] {
    const ROSC_RANDOMBIT: *const u32 = 0x4006_001C as *const u32;
    let mut seed = [0u8; 32];
    for i in 0..1024 {
        // SAFETY: a read of ROSC.RANDOMBIT
        let bit = unsafe { ROSC_RANDOMBIT.read_volatile() } & 1;
        let k = i % 256;
        seed[k / 8] ^= (bit as u8) << (k % 8);
        if i % 64 == 0 {
            // A few cycles' jitter between the samples
            cortex_m::asm::delay(bit + 7);
        }
    }
    let t = clock::now_us().to_le_bytes();
    for (i, b) in t.iter().enumerate() {
        seed[i] ^= b;
    }
    seed
}

fn session() -> Option<&'static mut (u8, Session)> {
    // SAFETY: only the interpreter's thread uses the session
    unsafe { (*core::ptr::addr_of_mut!(SESSION)).as_mut() }
}

/// Starts TLS on connected TCP socket `n`: the handshake with `server_name`
/// (for SNI; may be empty), about a second on this chip.
pub fn wrap(n: u8, server_name: &str, timeout_ms: u32) -> Result<(), Error> {
    if session().is_some() || lent() {
        return Err(Error::IoError); // one session at a time, and none beside Modbus
    }
    with_stack(|| wrap_here(n, server_name, timeout_ms))
}

fn wrap_here(n: u8, server_name: &str, timeout_ms: u32) -> Result<(), Error> {
    // SAFETY: nobody uses the buffers (`wrap` checked), so these are the
    // only references to them until it ends (`close`)
    let (read, write) = unsafe { (&mut *BUFFERS.read.get(), &mut *BUFFERS.write.get()) };
    // SAFETY: only the interpreter's thread runs TLS
    unsafe { *core::ptr::addr_of_mut!(READ_TIMEOUT_US) = timeout_ms as u64 * 1000 };
    let mut tls: Session = TlsConnection::new(Tcp { n }, read, write);
    let mut config = TlsConfig::new();
    if !server_name.is_empty() {
        config = config.with_server_name(server_name);
    }
    let rng = ChaCha20Rng::from_seed(seed());
    let provider = UnsecureProvider::new::<Aes128GcmSha256>(rng);
    tls.open(TlsContext::new(&config, provider)).map_err(note)?;
    // SAFETY: only the interpreter's thread uses the session
    unsafe { *core::ptr::addr_of_mut!(SESSION) = Some((n, tls)) };
    Ok(())
}

pub fn send(n: u8, data: &[u8]) -> Result<usize, Error> {
    with_stack(|| send_here(n, data))
}

fn send_here(n: u8, data: &[u8]) -> Result<usize, Error> {
    let (sock, tls) = session().ok_or(Error::IoError)?;
    if *sock != n {
        return Err(Error::ValueError);
    }
    let mut sent = 0;
    while sent < data.len() {
        sent += tls.write(&data[sent..]).map_err(note)?;
    }
    tls.flush().map_err(note)?;
    Ok(sent)
}

/// Up to `buf.len()` decrypted bytes; 0 when the server has closed.
pub fn recv(n: u8, buf: &mut [u8], timeout_us: u64) -> Result<usize, Error> {
    with_stack(|| recv_here(n, buf, timeout_us))
}

fn recv_here(n: u8, buf: &mut [u8], timeout_us: u64) -> Result<usize, Error> {
    let (sock, tls) = session().ok_or(Error::IoError)?;
    if *sock != n {
        return Err(Error::ValueError);
    }
    // SAFETY: only the interpreter's thread runs TLS
    unsafe { *core::ptr::addr_of_mut!(READ_TIMEOUT_US) = timeout_us };
    match tls.read(buf) {
        Ok(k) => Ok(k),
        // The server closing the connection is the end of the data: with
        // close_notify (ConnectionClosed), or just the TCP connection's end
        // (IoError: a read of 0 bytes; google.com does that after the
        // response, and MicroPython's mbedtls takes it as the end too)
        Err(embedded_tls::TlsError::ConnectionClosed | embedded_tls::TlsError::IoError) => Ok(0),
        Err(e) => Err(note(e)),
    }
}

/// Ends the session (close_notify to the server); the TCP socket stays for
/// the caller to close.
pub fn close(n: u8) {
    // Without the stack for close_notify, the session just ends (the TCP
    // socket's close follows)
    if with_stack(|| {
        close_here(n);
        Ok(())
    })
    .is_err()
    {
        drop_session(n);
    }
}

fn drop_session(n: u8) {
    if session().is_some_and(|s| s.0 == n) {
        reset();
    }
}

fn close_here(n: u8) {
    // SAFETY: only the interpreter's thread uses the session
    let taken = unsafe { (*core::ptr::addr_of_mut!(SESSION)).take() };
    if let Some((sock, tls)) = taken {
        if sock == n {
            let _ = tls.close();
        } else {
            // SAFETY: as above: put back a session that isn't this socket's
            unsafe { *core::ptr::addr_of_mut!(SESSION) = Some((sock, tls)) };
        }
    }
}

/// Drops a session without telling the server (a soft reset).
pub fn reset() {
    // SAFETY: only the interpreter's thread uses the session
    unsafe { *core::ptr::addr_of_mut!(SESSION) = None };
}
