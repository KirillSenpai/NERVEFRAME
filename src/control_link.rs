// SPDX-License-Identifier: MIT OR Apache-2.0
use openstreamxr_desktop_control::protocol::{
    Command, InputEvent, RESPONSE_LEN, Response, Status, parse_token_hex, write_auth,
};
use std::{
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const IO_TIMEOUT: Duration = Duration::from_millis(250);
const IDLE_POLL: Duration = Duration::from_millis(12);
const INPUT_LEASE_MS: u64 = 150;

struct Shared {
    // Odd epochs enable input. A new epoch always owns a new connection.
    epoch: AtomicU64,
    ready: AtomicU64,
    stop: AtomicBool,
    origin: Instant,
    last_input_ms: AtomicU64,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64
    }

    fn is_live(&self, epoch: u64) -> bool {
        epoch & 1 != 0
            && self.epoch.load(Ordering::Acquire) == epoch
            && !self.stop.load(Ordering::Acquire)
            && self
                .now_ms()
                .saturating_sub(self.last_input_ms.load(Ordering::Acquire))
                < INPUT_LEASE_MS
    }
}

type Batch = (u64, Vec<InputEvent>);

pub(crate) struct ControlLink {
    shared: Arc<Shared>,
    tx: SyncSender<Batch>,
    worker: Option<JoinHandle<()>>,
}

impl ControlLink {
    pub fn from_config(path: &Path) -> io::Result<Option<Self>> {
        let config: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        let Some(endpoint) = config.get("controlEndpoint") else {
            return Ok(None);
        };
        let address: SocketAddr = endpoint
            .as_str()
            .and_then(|value| value.parse().ok())
            .filter(|address: &SocketAddr| address.ip().is_loopback() && address.port() >= 1024)
            .ok_or_else(|| io::Error::other("invalid control loopback endpoint"))?;
        let token = parse_token_hex(
            config["controlTokenHex"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing control token"))?,
        )?;
        let shared = Arc::new(Shared {
            epoch: AtomicU64::new(0),
            ready: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            origin: Instant::now(),
            last_input_ms: AtomicU64::new(0),
        });
        let (tx, rx) = mpsc::sync_channel(4);
        let thread_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("desktop-input".into())
            .spawn(move || run(&thread_shared, rx, address, token))?;
        Ok(Some(Self {
            shared,
            tx,
            worker: Some(worker),
        }))
    }

    pub fn enable(&self, active: bool) {
        let bit = u64::from(active);
        // A live focus/pose sample renews the link. If the frame loop stops
        // sampling, heartbeats must stop even when the TCP worker is healthy.
        let expired = if active {
            let now = self.shared.now_ms();
            now.saturating_sub(self.shared.last_input_ms.swap(now, Ordering::AcqRel))
                >= INPUT_LEASE_MS
        } else {
            false
        };
        let _ = self
            .shared
            .epoch
            .try_update(Ordering::AcqRel, Ordering::Acquire, |epoch| {
                if epoch & 1 != bit {
                    Some(epoch.wrapping_add(1))
                } else if expired {
                    Some(epoch.wrapping_add(2))
                } else {
                    None
                }
            });
    }

    pub fn ready_epoch(&self) -> Option<u64> {
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        (self.shared.is_live(epoch) && self.shared.ready.load(Ordering::Acquire) == epoch)
            .then_some(epoch)
    }

    pub fn send(&self, epoch: u64, events: Vec<InputEvent>) {
        if events.is_empty() || self.ready_epoch() != Some(epoch) {
            return;
        }
        // A stalled link drops its whole epoch. The server releases held
        // input on disconnect and pending button transitions are never replayed.
        if self.tx.try_send((epoch, events)).is_err() {
            invalidate(&self.shared, epoch);
        }
    }
}

impl Drop for ControlLink {
    fn drop(&mut self) {
        self.enable(false);
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn invalidate(shared: &Shared, epoch: u64) {
    let _ = shared.epoch.compare_exchange(
        epoch,
        epoch.wrapping_add(2),
        Ordering::AcqRel,
        Ordering::Acquire,
    );
}

fn run(shared: &Shared, rx: Receiver<Batch>, address: SocketAddr, token: [u8; 32]) {
    let mut retry = Instant::now();
    let mut logged_error = false;
    while !shared.stop.load(Ordering::Acquire) {
        let epoch = shared.epoch.load(Ordering::Acquire);
        if !shared.is_live(epoch) || Instant::now() < retry {
            let _ = rx.recv_timeout(IDLE_POLL);
            continue;
        }
        let result = session(shared, &rx, address, &token, epoch);
        shared.ready.store(0, Ordering::Release);
        invalidate(shared, epoch);
        if let Err(error) = result {
            if !logged_error {
                crate::log_message(5, &format!("desktop control disconnected: {error}"));
            }
            logged_error = true;
            retry = Instant::now() + Duration::from_millis(500);
        } else {
            logged_error = false;
        }
    }
}

fn session(
    shared: &Shared,
    rx: &Receiver<Batch>,
    address: SocketAddr,
    token: &[u8; 32],
    epoch: u64,
) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&address, IO_TIMEOUT)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    write_auth(&mut stream, token)?;
    ack(&mut stream, 0)?;
    if !shared.is_live(epoch) {
        return Ok(());
    }
    shared.ready.store(epoch, Ordering::Release);
    crate::log_message(4, "desktop control authenticated");
    let mut sequence = 0;
    let mut last_send = Instant::now();
    while shared.is_live(epoch) {
        match rx.recv_timeout(IDLE_POLL) {
            Ok((tag, events)) if tag == epoch => {
                for event in events {
                    if !shared.is_live(epoch) {
                        return Ok(());
                    }
                    send(&mut stream, &mut sequence, event)?;
                    last_send = Instant::now();
                }
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if shared.is_live(epoch) && last_send.elapsed() >= Duration::from_millis(500) {
                    send(&mut stream, &mut sequence, InputEvent::Heartbeat)?;
                    last_send = Instant::now();
                }
            }
        }
    }
    Ok(())
}

fn send(stream: &mut TcpStream, sequence: &mut u64, event: InputEvent) -> io::Result<()> {
    *sequence += 1;
    stream.write_all(
        &Command {
            sequence: *sequence,
            event,
        }
        .to_bytes()?,
    )?;
    ack(stream, *sequence)
}

fn ack(stream: &mut TcpStream, sequence: u64) -> io::Result<()> {
    let mut bytes = [0; RESPONSE_LEN];
    stream.read_exact(&mut bytes)?;
    let response = Response::from_bytes(&bytes)?;
    if response.sequence != sequence || response.status != Status::Ok {
        return Err(io::Error::other(format!(
            "control acknowledgement {:?}, detail={}",
            response.status, response.detail
        )));
    }
    Ok(())
}
