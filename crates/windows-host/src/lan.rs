// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypted LAN gateway. The existing capture, input and game servers still
//! require their individual credentials and bind exclusively to loopback.
use openstreamxr_protocol::{
    lan::{self, Incoming, Proof, Role},
    parse_token_hex,
};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io,
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 12;
fn refuse() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn json(path: &Path) -> io::Result<Value> {
    serde_json::from_slice(&fs::read(path)?).map_err(|_| refuse())
}
fn lock(root: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("pair.lock"))?;
    file.try_lock()
        .map_err(|_| io::Error::other("pairing busy"))?;
    Ok(file)
}
fn trusted(root: &Path) -> io::Result<[u8; 32]> {
    parse_token_hex(fs::read_to_string(root.join("trusted.key"))?.trim())
}
struct Window {
    serial: String,
    used: u8,
}
struct Server {
    root: PathBuf,
    id: u64,
    profile: Vec<u8>,
    ports: [Option<u16>; 3],
    attempts: Mutex<Window>,
    stopped: AtomicBool,
}

impl Server {
    fn gate(&self) -> io::Result<(String, String)> {
        let v = json(&self.root.join("gate.json"))?;
        let expiry = v["until"].as_u64().ok_or_else(refuse)?;
        if expiry <= now() || expiry > now() + 121 {
            return Err(refuse());
        }
        Ok((
            v["serial"].as_str().ok_or_else(refuse)?.into(),
            v["code"].as_str().ok_or_else(refuse)?.into(),
        ))
    }
    fn enroll(&self, incoming: Incoming) -> io::Result<()> {
        let (serial, code) = self.gate()?;
        {
            let mut attempts = self.attempts.lock().unwrap();
            if attempts.serial != serial {
                attempts.serial = serial.clone();
                attempts.used = 0;
            }
            if attempts.used >= 5 {
                return Err(refuse());
            }
            attempts.used += 1;
        }
        let mut channel = incoming.accept(Proof::Code(&code))?;
        let key = lan::random_key()?;
        // Never hold the file lock during a network operation. A stale
        // enrollment cannot finish after a revoke, replacement or expiry.
        channel.send(&key)?;
        if channel.receive(5)? != b"saved" {
            return Err(refuse());
        }
        {
            let _guard = lock(&self.root)?;
            if self.stopped.load(Ordering::Acquire) || self.gate()?.0 != serial {
                return Err(refuse());
            }
            let tmp = self.root.join("trusted.tmp");
            fs::write(&tmp, lan::hex(&key))?;
            fs::remove_file(self.root.join("gate.json"))?;
            fs::rename(tmp, self.root.join("trusted.key"))?;
        }
        channel.send(b"ok")
    }
    fn handle(
        &self,
        stream: TcpStream,
        session: &Mutex<Option<([u8; 32], Role)>>,
    ) -> io::Result<()> {
        let incoming = Incoming::read(stream, self.id)?;
        let role = incoming.role;
        if role == Role::Enroll {
            return self.enroll(incoming);
        }
        let key = trusted(&self.root)?;
        let mut channel = incoming.accept(Proof::Key(&key))?;
        *session.lock().unwrap() = Some((key, role));
        if self.stopped.load(Ordering::Acquire) || trusted(&self.root)? != key {
            return Err(refuse());
        }
        let port = match role {
            Role::Profile => return channel.send(&self.profile),
            Role::Video => self.ports[0],
            Role::Control => self.ports[1],
            Role::Games => self.ports[2],
            Role::Enroll => return Err(refuse()),
        }
        .ok_or_else(refuse)?;
        let local = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(350),
        )?;
        channel.bridge(local)
    }
}
struct Worker {
    socket: TcpStream,
    info: Arc<Mutex<Option<([u8; 32], Role)>>>,
    task: JoinHandle<()>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

pub(super) struct Gateway(Arc<Server>, Option<JoinHandle<()>>);
impl Gateway {
    pub(super) fn start(root: &Path, profile: &[u8], ports: [Option<u16>; 3]) -> io::Result<Self> {
        let settings = json(&root.join("host.json"))?;
        let id = u64::from_str_radix(settings["id"].as_str().ok_or_else(refuse)?, 16)
            .map_err(|_| refuse())?;
        let ip: Ipv4Addr = settings["ip"]
            .as_str()
            .ok_or_else(refuse)?
            .parse()
            .map_err(|_| refuse())?;
        let prefix = settings["prefix"]
            .as_u64()
            .filter(|v| (8..=30).contains(v))
            .ok_or_else(refuse)?;
        let name = settings["computer"].as_str().ok_or_else(refuse)?;
        let isolated = cfg!(test) && ip == Ipv4Addr::LOCALHOST;
        if !(ip.is_private() || isolated)
            || name.len() > 48
            || name.is_empty()
            || profile.len() > 4096
            || id == 0
        {
            return Err(refuse());
        }
        let mask = u32::MAX << (32 - prefix);
        let broadcast = if isolated {
            ip
        } else {
            Ipv4Addr::from(u32::from(ip) | !mask)
        };
        let local_peer = move |peer: std::net::SocketAddr| match peer.ip() {
            std::net::IpAddr::V4(addr) if isolated => addr == ip,
            std::net::IpAddr::V4(addr) => {
                addr.is_private() && (u32::from(addr) & mask) == (u32::from(ip) & mask)
            }
            _ => false,
        };
        let listener = TcpListener::bind((ip, lan::PORT))?;
        listener.set_nonblocking(true)?;
        let discovery =
            UdpSocket::bind((if isolated { ip } else { Ipv4Addr::UNSPECIFIED }, lan::PORT))?;
        discovery.set_nonblocking(true)?;
        let beacon = UdpSocket::bind((ip, 0))?;
        beacon.set_broadcast(true)?;
        let mut announcement = lan::ANNOUNCE.to_vec();
        announcement.extend_from_slice(&id.to_be_bytes());
        announcement.extend_from_slice(name.as_bytes());
        let server = Arc::new(Server {
            root: root.to_owned(),
            id,
            profile: profile.to_vec(),
            ports,
            attempts: Mutex::new(Window {
                serial: String::new(),
                used: 0,
            }),
            stopped: AtomicBool::new(false),
        });
        let srv = server.clone();
        let task = thread::Builder::new()
            .name("lan-gateway".into())
            .spawn(move || {
                let mut workers = Vec::<Worker>::new();
                let connected = srv.root.join("connected");
                let mut video = false;
                let mut next = Instant::now();
                let mut check = Instant::now();
                let mut buffer = [0; 128];
                while !srv.stopped.load(Ordering::Acquire) {
                    if Instant::now() >= next {
                        let _ = beacon.send_to(&announcement, (broadcast, lan::PORT + 1));
                        next = Instant::now() + Duration::from_secs(2);
                    }
                    for _ in 0..8 {
                        let Ok((n, peer)) = discovery.recv_from(&mut buffer) else {
                            break;
                        };
                        if local_peer(peer) && &buffer[..n] == lan::DISCOVER {
                            let _ = beacon.send_to(&announcement, peer);
                        }
                    }
                    workers.retain(|w| !w.task.is_finished());
                    if Instant::now() >= check {
                        let current = trusted(&srv.root).ok();
                        let mut receiving = false;
                        for worker in &workers {
                            if let Some((key, role)) = *worker.info.lock().unwrap() {
                                if Some(key) != current {
                                    let _ = worker.socket.shutdown(Shutdown::Both);
                                } else {
                                    receiving |= role == Role::Video;
                                }
                            }
                        }
                        if video != receiving {
                            video = receiving;
                            if video {
                                let _ = fs::write(&connected, b"active");
                            } else {
                                let _ = fs::remove_file(&connected);
                            }
                        }
                        check = Instant::now() + Duration::from_millis(150);
                    }
                    if let Ok((stream, peer)) = listener.accept() {
                        if workers.len() < LIMIT
                            && local_peer(peer)
                            && let Ok(socket) = stream.try_clone()
                        {
                            let info = Arc::new(Mutex::new(None));
                            let state = info.clone();
                            let host = srv.clone();
                            if let Ok(task) =
                                thread::Builder::new()
                                    .name("lan-peer".into())
                                    .spawn(move || {
                                        let _result = host.handle(stream, &state);
                                        #[cfg(test)]
                                        if let Err(e) = _result {
                                            eprintln!("test gateway: {e:?}");
                                        }
                                    })
                            {
                                workers.push(Worker { socket, info, task });
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(12));
                }
                drop(workers);
                let _ = fs::remove_file(connected);
                let _ = fs::remove_file(srv.root.join("gate.json"));
            })?;
        println!(
            "lan ready port={} scope=local-subnet encrypted=true",
            lan::PORT
        );
        Ok(Self(server, Some(task)))
    }
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Release);
        if let Some(task) = self.1.take() {
            let _ = task.join();
        }
    }
}
