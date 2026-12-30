//! An encrypted connection to a TV that carries `wire` messages.
use crate::identity;
use crate::wire::{self, Message};
use schannel::cert_context::CertContext;
use schannel::schannel_cred::{Direction, Protocol, SchannelCred};
use schannel::tls_stream::{Builder, HandshakeError, TlsStream};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub const REMOTE: u16 = 6466;
pub const PAIRING: u16 = 6467;
pub const CAST: u16 = 8009;
/// More than any message a TV sends.
const MOST: usize = 1 << 20;

pub enum Trouble {
    /// Nothing answers there.
    Offline,
    /// It answers but does not let this PC in.
    Refused,
}

pub struct Line {
    stream: TlsStream<TcpStream>,
    data: Vec<u8>,
    port: u16,
}

impl Line {
    /// `me` is what the TV knows this PC by; Cast does not ask.
    pub fn open(me: Option<&CertContext>, address: Ipv4Addr, port: u16, wait: Duration) -> Result<Self, Trouble> {
        let tcp = TcpStream::connect_timeout(&SocketAddr::from((address, port)), wait).map_err(|_| Trouble::Offline)?;
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(wait));
        let _ = tcp.set_write_timeout(Some(wait));
        let mut cred = SchannelCred::builder();
        cred.enabled_protocols(&[Protocol::Tls12]);
        if let Some(me) = me {
            cred.cert(me.clone());
        }
        let cred = cred.acquire(Direction::Outbound);
        // a TV signs its own certificate: who it is gets checked by `fingerprint`, against the one it was paired with
        let stream = Builder::new().verify_callback(|_| Ok(())).connect(cred.map_err(|_| Trouble::Refused)?, tcp);
        let stream = stream.map_err(|error| match error {
            HandshakeError::Interrupted(_) => Trouble::Offline,
            HandshakeError::Failure(_) => Trouble::Refused,
        })?;
        stream.get_ref().set_nonblocking(true).map_err(|_| Trouble::Offline)?;
        Ok(Self { stream, data: Vec::new(), port })
    }

    pub fn peer(&self) -> io::Result<CertContext> {
        self.stream.peer_certificate()
    }

    pub fn fingerprint(&self) -> String {
        self.peer().map(|c| identity::fingerprint(&c)).unwrap_or_default()
    }

    pub fn send(&mut self, message: &Message) -> io::Result<()> {
        let data = if self.port == CAST { message.framed_wide() } else { message.framed() };
        let mut left = &data[..];
        let limit = Instant::now() + Duration::from_secs(5);
        while !left.is_empty() {
            match self.stream.write(left) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(sent) => left = &left[sent..],
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < limit => std::thread::sleep(Duration::from_millis(2)),
                Err(e) => return Err(e),
            }
        }
        loop {
            match self.stream.flush() {
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < limit => std::thread::sleep(Duration::from_millis(2)),
                done => return done,
            }
        }
    }

    /// The next message, None when there is none yet. An error when the TV hung up.
    pub fn receive(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut part = [0; 4096];
        loop {
            let take = if self.port == CAST { wire::take_wide } else { wire::take };
            if let Some(message) = take(&mut self.data) {
                return Ok(Some(message));
            }
            if self.data.len() > MOST {
                return Err(ErrorKind::InvalidData.into());
            }
            match self.stream.read(&mut part) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(count) => self.data.extend(&part[..count]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    }
}
