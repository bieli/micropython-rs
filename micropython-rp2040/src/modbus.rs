//! A Modbus TCP server on the W5500 (`lan_modbus_*`): the protocol is
//! `micropython_port::modbus`'s, the sockets are here. A script starts it,
//! calls `lan_modbus_poll` in its loop and reads or changes the tables in
//! between; the requests are answered natively, inside the poll.
//!
//! Every socket it has listens on the port at once (the chip allows that),
//! so clients can connect together. A pass over the sockets never waits for
//! one: a request is taken once it's whole in the chip's buffer, one per
//! client and pass, and an answer's end is looked for in the next passes. A
//! client that went away without a word (a pulled cable) is found by the
//! chip's keep-alive, or by its silence.
//!
//! The tables live in the TLS read buffer (16 KB that only HTTPS uses), so
//! they cost no RAM, and no HTTPS works meanwhile.

use micropython_port::modbus::{frame_len, Tables, MAX_FRAME};
use micropython_port::ABORT;
use micropython_rs::Error;

use crate::clock;
use crate::w5500::{self, Connection, W5500};

/// Coils and discrete inputs, each.
pub const BITS: usize = 2000;
/// Holding and input registers, each.
pub const REGISTERS: usize = 4000;
const MEMORY: usize = 2 * (BITS / 8) + 4 * REGISTERS;

/// How long a closing connection may take before the socket is just reset.
const CLOSING_US: u64 = 2_000_000;

#[derive(Clone, Copy, Default)]
struct Client {
    /// Connected, and let in.
    up: bool,
    /// We ended it at this time; 0: not.
    closing: u64,
    /// An answer is on its way out.
    sending: bool,
    /// When the request that's waiting is answered (`delay`); 0: none waits.
    due: u64,
    /// When it last asked something.
    heard: u64,
}

#[derive(Clone, Copy, Default)]
pub struct Stats {
    pub requests: u64,
    pub received: u64,
    pub sent: u64,
    pub exceptions: u64,
    pub connections: u64,
}

pub struct Modbus {
    port: u16,
    /// Its sockets, a bit each.
    pub socks: u8,
    idle_us: u64,
    /// The clients let in; none: everybody.
    allow: [[u8; 4]; 8],
    allowed: usize,
    clients: [Client; 8],
    pub stats: Stats,
    pub tables: Tables<'static>,
}

impl Modbus {
    /// Starts on the sockets `socks`; `IoError` while HTTPS has the memory.
    pub fn start(port: u16, socks: u8, read_only: bool, idle_s: u32) -> Result<Self, Error> {
        let memory = crate::tls::lend_memory().ok_or(Error::IoError)?;
        let memory = &mut memory[..MEMORY];
        memory.fill(0);
        let (coils, rest) = memory.split_at_mut(BITS / 8);
        let (discrete, rest) = rest.split_at_mut(BITS / 8);
        let (holding, input) = rest.split_at_mut(2 * REGISTERS);
        Ok(Self {
            port,
            socks,
            idle_us: idle_s as u64 * 1_000_000,
            allow: [[0; 4]; 8],
            allowed: 0,
            clients: [Client::default(); 8],
            stats: Stats::default(),
            tables: Tables {
                coils,
                discrete,
                holding,
                input,
                read_only,
                ident: ["micropython-rs", "W5500-EVB-Pico", crate::VERSION],
            },
        })
    }

    /// Lets this address in (and from the first on, only the ones named).
    pub fn allow(&mut self, ip: [u8; 4]) -> Result<(), Error> {
        *self.allow.get_mut(self.allowed).ok_or(Error::ValueError)? = ip;
        self.allowed += 1;
        Ok(())
    }

    /// Clients connected now.
    pub fn connected(&self) -> usize {
        self.clients.iter().filter(|c| c.up).count()
    }

    /// Serves for `ms` (0: one pass), each request `delay_ms` after it came:
    /// how many were answered.
    pub fn poll(&mut self, lan: &mut W5500, ms: u32, delay_ms: u32) -> Result<u32, Error> {
        let start = clock::now_us();
        let mut answered = 0;
        loop {
            for n in w5500::FIRST_USER..8 {
                if self.socks & 1 << n != 0 {
                    answered += self.serve(lan, n, delay_ms as u64 * 1000) as u32;
                }
            }
            if ABORT.load(core::sync::atomic::Ordering::Relaxed) {
                return Err(Error::Interrupted);
            }
            if clock::now_us() - start >= ms as u64 * 1000 {
                return Ok(answered);
            }
        }
    }

    /// One look at socket `n`: whether a request was answered.
    fn serve(&mut self, lan: &mut W5500, n: u8, delay_us: u64) -> bool {
        let now = clock::now_us();
        let c = &mut self.clients[n as usize];
        let state = lan.connection(n);
        match state {
            Connection::None => {
                *c = Client::default();
                // (If it fails, the next pass tries again)
                let _ = lan.tcp_listen(n, self.port);
                return false;
            }
            Connection::Listening => return false,
            Connection::Changing if c.closing == 0 => return false,
            Connection::Open | Connection::PeerClosed if c.closing == 0 => {}
            _ => {
                if now - c.closing > CLOSING_US {
                    lan.close(n);
                }
                return false;
            }
        }
        if !c.up {
            self.stats.connections += 1;
            *c = Client {
                up: true,
                heard: now,
                ..Client::default()
            };
            lan.keep_alive(n, 2);
            let ip = lan.peer(n);
            if self.allowed > 0 && !self.allow[..self.allowed].contains(&ip) {
                return Self::end(lan, n, c, now);
            }
        }
        if self.idle_us > 0 && now - c.heard > self.idle_us {
            return Self::end(lan, n, c, now);
        }
        if c.sending {
            match lan.send_done(n) {
                Ok(true) => c.sending = false,
                Ok(false) => return false,
                Err(_) => {
                    lan.close(n); // the peer is gone
                    return false;
                }
            }
        }
        // A whole request? Until then its bytes stay in the chip
        let waiting = lan.available(n);
        let mut head = [0u8; 6];
        let mut len = usize::MAX;
        if waiting >= head.len() {
            lan.peek(n, &mut head);
            match frame_len(&head) {
                Some(l) => len = l,
                None => return Self::end(lan, n, c, now),
            }
        }
        if waiting < len {
            if state == Connection::PeerClosed {
                return Self::end(lan, n, c, now);
            }
            return false;
        }
        if delay_us > 0 {
            if c.due == 0 {
                c.due = now + delay_us;
            }
            if now < c.due {
                return false;
            }
        }
        if lan.send_room(n) < MAX_FRAME {
            return false; // it doesn't read its answers
        }
        c.due = 0;
        c.heard = now;
        let mut request = [0u8; MAX_FRAME];
        let mut answer = [0u8; MAX_FRAME];
        lan.take(n, &mut request[..len]);
        let (size, exception) = self.tables.answer(&request[..len], &mut answer);
        lan.send_start(n, &answer[..size]);
        c.sending = true;
        self.stats.requests += 1;
        self.stats.received += len as u64;
        self.stats.sent += size as u64;
        self.stats.exceptions += exception as u64;
        true
    }

    /// Ends a connection; the socket listens again once the chip has closed it.
    fn end(lan: &W5500, n: u8, c: &mut Client, now: u64) -> bool {
        lan.disconnect(n);
        *c = Client {
            closing: now.max(1),
            ..Client::default()
        };
        false
    }
}

impl Drop for Modbus {
    /// The memory goes back to HTTPS (the sockets are the board's to close).
    fn drop(&mut self) {
        crate::tls::memory_back();
    }
}
