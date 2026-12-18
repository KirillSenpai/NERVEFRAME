// SPDX-License-Identifier: MIT OR Apache-2.0
//! NERVEFRAME LAN v1. Discovery is a hint only. SPAKE2 authenticates the
//! enrollment code. Every TCP channel has a fresh Noise handshake, with the
//! host ID and operation bound to the transcript. Only post-handshake records
//! can authorize enrollment or reach a service.
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

pub const PORT: u16 = 28285;
pub const DISCOVER: &[u8] = b"NERVEFRAME/1?";
pub const ANNOUNCE: &[u8] = b"NERVEFRAME/1!";
const MAGIC: [u8; 4] = *b"NFL1";
const BLOCK: usize = 32768;
const TAG: usize = 16;
const HANDSHAKE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Role {
    Enroll = 1,
    Profile,
    Video,
    Control,
    Games,
}
impl Role {
    fn header(self, id: u64) -> [u8; 13] {
        let mut bytes = [0; 13];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4] = self as u8;
        bytes[5..].copy_from_slice(&id.to_be_bytes());
        bytes
    }
}

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "LAN authentication failed")
}
pub fn random_key() -> io::Result<[u8; 32]> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|_| io::Error::other("OS randomness unavailable"))?;
    Ok(key)
}
pub fn hex(key: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(key.len() * 2);
    for b in key {
        let _ = write!(out, "{b:02x}");
    }
    out
}
pub enum Proof<'a> {
    Code(&'a str),
    Key(&'a [u8; 32]),
}

pub struct Incoming {
    stream: TcpStream,
    id: u64,
    pub role: Role,
    started: Instant,
}
impl Incoming {
    pub fn read(mut stream: TcpStream, id: u64) -> io::Result<Self> {
        let started = Instant::now();
        setup(&stream)?;
        let mut header = [0; 13];
        read_before(&mut stream, &mut header, started)?;
        let role = match header[4] {
            1 => Role::Enroll,
            2 => Role::Profile,
            3 => Role::Video,
            4 => Role::Control,
            5 => Role::Games,
            _ => return Err(denied()),
        };
        if header != role.header(id) {
            return Err(denied());
        }
        Ok(Self {
            stream,
            id,
            role,
            started,
        })
    }
    pub fn accept(self, proof: Proof<'_>) -> io::Result<Channel> {
        establish(self.stream, self.id, self.role, proof, false, self.started)
    }
}
pub fn connect(address: SocketAddr, id: u64, role: Role, proof: Proof<'_>) -> io::Result<Channel> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(750))?;
    setup(&stream)?;
    stream.write_all(&role.header(id))?;
    establish(stream, id, role, proof, true, Instant::now())
}

fn setup(stream: &TcpStream) -> io::Result<()> {
    // Winsock inherits non-blocking mode from the accept socket.
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.set_read_timeout(Some(HANDSHAKE))
}
fn read_before(stream: &mut TcpStream, mut buf: &mut [u8], started: Instant) -> io::Result<()> {
    while !buf.is_empty() {
        let remaining = HANDSHAKE
            .checked_sub(started.elapsed())
            .ok_or_else(denied)?;
        stream.set_read_timeout(Some(remaining.max(Duration::from_millis(1))))?;
        let n = stream.read(buf)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
    }
    Ok(())
}
fn establish(
    mut stream: TcpStream,
    id: u64,
    role: Role,
    proof: Proof<'_>,
    initiator: bool,
    started: Instant,
) -> io::Result<Channel> {
    let header = role.header(id);
    let key: [u8; 32] = match (role, proof) {
        (Role::Enroll, Proof::Code(code))
            if code.len() == 8 && code.bytes().all(|c| c.is_ascii_digit()) =>
        {
            let client = Identity::new(b"NERVEFRAME Quest 1");
            let server = Identity::new(&header);
            let password = Password::new(code.as_bytes());
            let (state, local) = if initiator {
                Spake2::<Ed25519Group>::start_a(&password, &client, &server)
            } else {
                Spake2::<Ed25519Group>::start_b(&password, &client, &server)
            };
            stream.write_all(&local)?;
            let mut remote = vec![0; local.len()];
            read_before(&mut stream, &mut remote, started)?;
            state
                .finish(&remote)
                .map_err(|_| denied())?
                .try_into()
                .map_err(|_| denied())?
        }
        (role, Proof::Key(key)) if role != Role::Enroll => *key,
        _ => return Err(denied()),
    };
    let params = "Noise_NNpsk0_25519_ChaChaPoly_SHA256"
        .parse()
        .map_err(|_| denied())?;
    let builder = snow::Builder::new(params)
        .psk(0, &key)
        .map_err(|_| denied())?
        .prologue(&header)
        .map_err(|_| denied())?;
    let mut state = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(|_| denied())?;
    let mut message = [0u8; 48]; // X25519 public key and tag, no early data.
    for write_turn in [initiator, !initiator] {
        if write_turn {
            let n = state
                .write_message(&[], &mut message)
                .map_err(|_| denied())?;
            if n != message.len() {
                return Err(denied());
            }
            stream.write_all(&message)?;
        } else {
            read_before(&mut stream, &mut message, started)?;
            state
                .read_message(&message, &mut [0; 48])
                .map_err(|_| denied())?;
        }
    }
    let cipher = Mutex::new(state.into_transport_mode().map_err(|_| denied())?);
    let mut channel = Channel { stream, cipher };
    if initiator {
        channel.send(b"ready")?;
    } else if channel.receive(5)? != b"ready" {
        return Err(denied());
    }
    Ok(channel)
}

pub struct Channel {
    stream: TcpStream,
    cipher: Mutex<snow::TransportState>,
}
impl Channel {
    pub fn send(&mut self, data: &[u8]) -> io::Result<()> {
        encrypt(
            &mut self.stream,
            &self.cipher,
            data,
            &mut vec![0; data.len().min(BLOCK) + TAG + 2],
        )
    }
    pub fn receive(&mut self, max: usize) -> io::Result<Vec<u8>> {
        let size = max.min(BLOCK) + TAG;
        let mut plain = vec![0; size];
        let n = decrypt(
            &mut self.stream,
            &self.cipher,
            &mut vec![0; size],
            &mut plain,
            true,
        )?;
        plain.truncate(n);
        Ok(plain)
    }
    /// Two independent directions. Neither socket I/O nor backpressure holds
    /// the cipher lock. Closing either end cancels both pumps.
    pub fn bridge(self, local: TcpStream) -> io::Result<()> {
        let Self { stream, cipher } = self;
        local.set_nonblocking(false)?;
        local.set_nodelay(true)?;
        local.set_write_timeout(Some(Duration::from_secs(2)))?;
        // Video is one-way after its initial auth. The inner protocols own
        // idle deadlines, including decoder stalls and input heartbeats.
        stream.set_read_timeout(None)?;
        let mut sender = stream.try_clone()?;
        let mut reader = local.try_clone()?;
        thread::scope(|scope| {
            let outbound =
                thread::Builder::new()
                    .name("lan-out".into())
                    .spawn_scoped(scope, || {
                        let mut buf = vec![0; BLOCK];
                        let mut frame = vec![0; BLOCK + TAG + 2];
                        let result = (|| -> io::Result<()> {
                            loop {
                                let n = reader.read(&mut buf)?;
                                if n == 0 {
                                    return Ok(());
                                }
                                encrypt(&mut sender, &cipher, &buf[..n], &mut frame)?;
                            }
                        })();
                        let _ = sender.shutdown(Shutdown::Both);
                        let _ = reader.shutdown(Shutdown::Both);
                        result
                    })?;
            let mut dest = &local;
            let mut frame = vec![0; BLOCK + TAG];
            let mut buf = vec![0; BLOCK + TAG];
            let inbound = (|| -> io::Result<()> {
                loop {
                    let n = decrypt(&stream, &cipher, &mut frame, &mut buf, false)?;
                    dest.write_all(&buf[..n])?;
                }
            })();
            let _ = local.shutdown(Shutdown::Both);
            let _ = stream.shutdown(Shutdown::Both);
            outbound
                .join()
                .map_err(|_| io::Error::other("LAN sender stopped"))??;
            inbound
        })
    }
}
fn encrypt(
    socket: &mut TcpStream,
    cipher: &Mutex<snow::TransportState>,
    data: &[u8],
    frame: &mut [u8],
) -> io::Result<()> {
    if data.is_empty() || data.len() > BLOCK {
        return Err(denied());
    }
    let n = cipher
        .lock()
        .map_err(|_| denied())?
        .write_message(data, &mut frame[2..])
        .map_err(|_| denied())?;
    frame[..2].copy_from_slice(&(n as u16).to_be_bytes());
    socket.write_all(&frame[..n + 2])
}
fn decrypt(
    mut socket: &TcpStream,
    cipher: &Mutex<snow::TransportState>,
    frame: &mut [u8],
    plain: &mut [u8],
    bounded: bool,
) -> io::Result<usize> {
    let mut len = [0; 2];
    let start = Instant::now();
    if bounded {
        read_before(&mut socket.try_clone()?, &mut len, start)?;
    } else {
        socket.read_exact(&mut len)?;
    }
    let n = u16::from_be_bytes(len) as usize;
    if n <= TAG || n > frame.len() {
        return Err(denied());
    }
    if bounded {
        read_before(&mut socket.try_clone()?, &mut frame[..n], start)?;
    } else {
        socket.read_exact(&mut frame[..n])?;
    }
    cipher
        .lock()
        .map_err(|_| denied())?
        .read_message(&frame[..n], plain)
        .map_err(|_| denied())
}
