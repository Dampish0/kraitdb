//! TLS 1.3 for PostgreSQL. No PSK, early data or client authentication.
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use crypto::{Hash, Secret, Aead, PrivateKey, Transcript};

mod connect;
pub use connect::connect;
mod codec;
mod record;
mod hello;
mod handshake;
mod cert;
mod proxy;
use codec::*;
use record::*;
pub use proxy::Proxy;
pub use cert::{Identity, Verify};

type T<Ty> = Result<Ty, u8>;
const UNEXPECTED: u8 = 10;
const MAC: u8 = 20;
const OVERFLOW: u8 = 22;
const FAILURE: u8 = 40;
const BAD_CERT: u8 = 42;
const EXPIRED: u8 = 45;
const INVALID: u8 = 47;
const UNKNOWN_CA: u8 = 48;
const DECODE: u8 = 50;
const DECRYPT: u8 = 51;
const VERSION: u8 = 70;
const INTERNAL: u8 = 80;
const MISSING: u8 = 109;
const UNSUPPORTED: u8 = 110;
const ALPN: u8 = 120;
// Local transport failure or peer alert. Don't answer an alert with an alert.
const CLOSED: u8 = 255;

pub const CIPHERS: &str = "TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384";
const SUITES: [u16;3] = [0x1303,0x1301,0x1302];

pub fn cipher(id: u16) -> &'static str {
    match id {
        0x1303 => "TLS_CHACHA20_POLY1305_SHA256",
        0x1301 => "TLS_AES_128_GCM_SHA256",
        0x1302 => "TLS_AES_256_GCM_SHA384",
        _ => "",
    }
}

fn hash(id: u16) -> Hash {
    if id == 0x1302 { Hash::Sha384 } else { Hash::Sha256 }
}

/// Client handshake policy actually completed. Server-side and plaintext
/// streams have no client verification mode, even with a PROXY SSL flag.
#[derive(Clone, Copy, PartialEq)]
pub enum Verification {
    Require,
    Ca,
    Full,
    Pin,
}

/// Whether the peer has closed the connection.
pub fn closed(raw: &TcpStream) -> io::Result<bool> {
    raw.set_nonblocking(true)?;
    let result = raw.peek(&mut [0u8]);
    raw.set_nonblocking(false)?;
    match result {
        Ok(n) => Ok(n == 0),
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Ownership of a socket never changes at the PostgreSQL upgrade boundary.
/// Keep the record buffers empty until TLS is actually negotiated.
pub struct Stream {
    raw: TcpStream,
    peer: Option<SocketAddr>,
    pub encrypted: bool,
    verification: Option<Verification>,
    pub sni: Option<String>,
    pub suite: u16,
    pub endpoint: Option<Vec<u8>>,
    rx: Option<Traffic>,
    tx: Option<Traffic>,
    input: Vec<u8>,
    pos: usize,
    output: Vec<u8>,
    pending: Vec<u8>,
    prefix: Vec<u8>,
    budget: Option<(Instant,Duration)>,
    done: bool,
    failed: bool,
    eof: bool,
}

impl Stream {
    pub fn new(raw: TcpStream) -> Self {
        Self { raw, peer:None, encrypted:false, verification:None, sni:None, suite:0, endpoint:None,
            rx:None, tx:None, input:Vec::new(), pos:0, output:Vec::new(),
            pending:Vec::new(), prefix:Vec::new(), budget:None, done:false, failed:false, eof:false }
    }

    /// Probe a queued connection without consuming a byte or changing
    /// the blocking mode across an I/O operation. The session owns the socket.
    pub fn disconnected(&self) -> io::Result<bool> { closed(&self.raw) }

    /// A second handle of the socket, only to watch with `closed` while the
    /// stream is in use elsewhere.
    pub fn watcher(&self) -> io::Result<TcpStream> { self.raw.try_clone() }

    /// Wait for the peer's next byte without consuming it. False means
    /// that it stayed silent for this long. Reads block as before afterwards.
    pub fn wait(&mut self, limit: Duration) -> io::Result<bool> {
        if self.pos < self.input.len() || self.eof || self.failed { return Ok(true); }
        let start = Instant::try_now()?;
        loop {
            let left = limit.saturating_sub(Instant::try_now()?.duration_since(start)).max(Duration::from_millis(1));
            self.raw.set_read_timeout(Some(left))?;
            let result = self.raw.peek(&mut [0u8]);
            self.raw.set_read_timeout(None)?;
            match result {
                Ok(_) => return Ok(true),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if Instant::try_now()?.duration_since(start) >= limit { return Ok(false); }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub fn verification(&self) -> Option<Verification> { self.verification }

    pub fn verified(&self) -> bool {
        matches!(self.verification, Some(Verification::Ca | Verification::Full | Verification::Pin))
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        match self.peer { Some(p) => Ok(p), None => self.raw.peer_addr() }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> { self.raw.local_addr() }
    pub fn set_nodelay(&self, yes: bool) -> io::Result<()> { self.raw.set_nodelay(yes) }
    pub fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> { self.raw.set_read_timeout(d) }
    pub fn set_write_timeout(&self, d: Option<Duration>) -> io::Result<()> { self.raw.set_write_timeout(d) }

    pub fn deadline(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.budget = match timeout { Some(t) => Some((Instant::try_now()?,t)), None => None };
        Ok(())
    }

    pub fn accept(&mut self, id: &Identity, prefix: &[u8]) -> io::Result<()> {
        if self.done || self.failed { return Err(invalid()); }
        self.prefix.extend_from_slice(prefix);
        match self.server(id, !prefix.is_empty()) {
            Ok(()) => { self.done = true; self.encrypted = true; Ok(()) }
            Err(e) => Err(self.fail(e)),
        }
    }

    /// The caller has explicitly requested TLS. A refusal is terminal.
    pub fn upgrade(&mut self, host: &str, verify: &Verify) -> io::Result<()> {
        if self.done || self.failed { return Err(invalid()); }
        self.raw.write_all(&[0,0,0,8,4,210,22,47])?;
        let mut reply = [0u8];
        self.raw.read_exact(&mut reply)?;
        if reply != [b'S'] { self.failed = true; return Err(invalid()); }
        match self.client(host, verify) {
            Ok(()) => {
                self.verification = Some(verify.mode());
                self.done = true;
                self.encrypted = true;
                Ok(())
            }
            Err(e) => Err(self.fail(e)),
        }
    }

    pub fn close_notify(&mut self) {
        if self.done && !self.failed {
            let _ = self.send(21, &[1,0]);
            self.failed = true;
        }
    }
}

fn invalid() -> io::Error { io::Error::from(io::ErrorKind::InvalidData) }
