// SPDX-License-Identifier: MIT OR Apache-2.0
use openstreamxr_protocol::{
    games::{REPLY_LEN, Reply, Request},
    parse_token_hex,
};
use std::{
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
const REQUEST_TIMEOUT: Duration = Duration::from_millis(1500);

pub enum Delivery {
    Reply(Reply),
    Unavailable,
    Unknown,
}

pub struct GameLink {
    generation: Arc<AtomicU64>,
    requests: Option<SyncSender<(u64, Request)>>,
    replies: Receiver<(u64, Delivery)>,
    worker: Option<JoinHandle<()>>,
}

impl GameLink {
    pub fn from_config(path: &Path) -> io::Result<Option<Self>> {
        let config: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        let Some(endpoint) = config.get("gameEndpoint") else {
            return Ok(None);
        };
        let address = endpoint
            .as_str()
            .and_then(|value| value.parse::<SocketAddr>().ok())
            .filter(|address| address.ip().is_loopback() && address.port() >= 1024)
            .ok_or_else(|| io::Error::other("invalid game loopback endpoint"))?;
        let token = parse_token_hex(
            config["gameTokenHex"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing game token"))?,
        )?;
        let (requests, queued) = mpsc::sync_channel(1);
        let (completed, replies) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let live = Arc::clone(&generation);
        let worker = thread::Builder::new()
            .name("game-launch".into())
            .spawn(move || {
                while let Ok((tag, request)) = queued.recv() {
                    let current = || live.load(Ordering::Acquire) == tag;
                    if current()
                        && let Some(delivery) = exchange(address, &token, request, current)
                    {
                        if completed.send((tag, delivery)).is_err() {
                            break;
                        }
                    }
                }
            })?;
        Ok(Some(Self {
            generation,
            requests: Some(requests),
            replies,
            worker: Some(worker),
        }))
    }

    pub fn cancel_pending(&self) {
        // Old results and requests waiting to be sent are discarded. A launch
        // already transmitted can complete; it is never retried automatically.
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn send(&self, request: Request) -> bool {
        let tag = self.generation.load(Ordering::Acquire);
        self.requests
            .as_ref()
            .is_some_and(|sender| sender.try_send((tag, request)).is_ok())
    }

    pub fn poll(&self) -> Option<Delivery> {
        let current = self.generation.load(Ordering::Acquire);
        self.replies
            .try_iter()
            .filter(|(tag, _)| *tag == current)
            .last()
            .map(|(_, reply)| reply)
    }
}

impl Drop for GameLink {
    fn drop(&mut self) {
        self.cancel_pending();
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn exchange(
    address: SocketAddr,
    token: &[u8; 32],
    request: Request,
    current: impl Fn() -> bool,
) -> Option<Delivery> {
    let Ok(mut stream) = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) else {
        return Some(Delivery::Unavailable);
    };
    if stream
        .set_nodelay(true)
        .and_then(|_| stream.set_write_timeout(Some(REQUEST_TIMEOUT)))
        .is_err()
    {
        return Some(Delivery::Unavailable);
    }
    if !current() {
        return None;
    }
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let reply = stream
        .write_all(&request.to_bytes(token))
        .and_then(|_| read_reply(&mut stream, deadline));
    Some(match reply {
        Ok(reply) => Delivery::Reply(reply),
        Err(_) if request != Request::Status => Delivery::Unknown,
        Err(_) => Delivery::Unavailable,
    })
}

fn read_reply(stream: &mut TcpStream, deadline: Instant) -> io::Result<Reply> {
    let mut bytes = [0; REPLY_LEN];
    let mut offset = 0;
    while offset < bytes.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(remaining))?;
        match stream.read(&mut bytes[offset..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => offset += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Reply::from_bytes(&bytes)
}
