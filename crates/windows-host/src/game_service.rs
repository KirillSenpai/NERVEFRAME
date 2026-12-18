// SPDX-License-Identifier: MIT OR Apache-2.0
//! Opt-in local game launcher. The video and input workers do not wait for Steam.

use openstreamxr_protocol::{
    games::{REPLY_LEN, REQUEST_LEN, Reply, Request},
    parse_token_hex,
};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(1);
const REPLY_TIMEOUT: Duration = Duration::from_millis(250);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const LAUNCH_INTERVAL: Duration = Duration::from_secs(2);
const PENDING_WINDOW: Duration = Duration::from_secs(90);

struct Tokens {
    desktop: [u8; 32],
    pcvr: [u8; 32],
}

impl Tokens {
    fn authenticate(&self, packet: &[u8; REQUEST_LEN]) -> io::Result<Request> {
        if let Ok(request @ (Request::Status | Request::LaunchTheLab)) =
            Request::from_bytes(packet, &self.desktop)
        {
            return Ok(request);
        }
        if matches!(
            Request::from_bytes(packet, &self.pcvr),
            Ok(Request::PcvrReady)
        ) {
            return Ok(Request::PcvrReady);
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "game request authentication rejected",
        ))
    }
}

pub(super) struct Listener {
    socket: TcpListener,
    tokens: Tokens,
}

impl Listener {
    pub(super) fn bind(
        config_bytes: &[u8],
        port: u16,
        video_port: u16,
        control_port: Option<u16>,
    ) -> io::Result<Self> {
        let config: serde_json::Value = serde_json::from_slice(config_bytes)?;
        let endpoint = config["gameEndpoint"]
            .as_str()
            .and_then(|endpoint| endpoint.parse::<SocketAddr>().ok())
            .filter(|endpoint| endpoint.ip().is_loopback() && endpoint.port() == port)
            .ok_or_else(|| {
                io::Error::other("game endpoint must match the configured loopback port")
            })?;
        let configured_video_port = config["endpoint"]
            .as_str()
            .and_then(|endpoint| endpoint.parse::<SocketAddr>().ok())
            .map(|endpoint| endpoint.port());
        if port < 1024
            || port == video_port
            || Some(port) == configured_video_port
            || Some(port) == control_port
        {
            return Err(io::Error::other(
                "game service requires a distinct nonprivileged port",
            ));
        }
        let read_token = |name: &str| {
            config[name]
                .as_str()
                .and_then(|value| parse_token_hex(value).ok())
        };
        let desktop = read_token("gameTokenHex")
            .ok_or_else(|| io::Error::other("game token missing or invalid"))?;
        let pcvr = read_token("gameReadyTokenHex")
            .ok_or_else(|| io::Error::other("game readiness token missing or invalid"))?;
        if desktop == pcvr
            || ["tokenHex", "controlTokenHex"]
                .into_iter()
                .any(|name| read_token(name).is_some_and(|token| token == desktop || token == pcvr))
        {
            return Err(io::Error::other(
                "game service requires separate session tokens",
            ));
        }
        let socket = TcpListener::bind(endpoint)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            tokens: Tokens { desktop, pcvr },
        })
    }

    pub(super) fn start(
        self,
        host_stopping: impl Fn() -> bool + Send + 'static,
    ) -> io::Result<Worker> {
        let port = self.socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("game-service".into())
            .spawn(move || {
                println!("game service listening on loopback port {port}");
                let stopping = || worker_stop.load(Ordering::Acquire) || host_stopping();
                let mut queue = LaunchQueue::default();
                while !stopping() {
                    match self.socket.accept() {
                        Ok((stream, _)) => {
                            let _ = serve(stream, &self.tokens, &mut queue, &stopping, handle);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::park_timeout(POLL_INTERVAL);
                        }
                        Err(error) => {
                            eprintln!("game service stopped: {error}");
                            break;
                        }
                    }
                }
            })?;
        Ok(Worker {
            stop,
            thread: Some(thread),
        })
    }
}

pub(super) struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct LaunchQueue {
    pending_until: Option<Instant>,
    last_attempt: Option<Instant>,
}

impl LaunchQueue {
    fn dispatch(
        &mut self,
        request: Request,
        now: Instant,
        may_launch: impl Fn() -> bool,
        handle: impl FnOnce(Request, &dyn Fn() -> bool) -> Reply,
    ) -> Reply {
        match request {
            Request::Status => handle(request, &may_launch),
            Request::LaunchTheLab => {
                if self.pending_until.is_some_and(|deadline| now < deadline)
                    || self
                        .last_attempt
                        .is_some_and(|last| now.saturating_duration_since(last) < LAUNCH_INTERVAL)
                {
                    return Reply::Busy;
                }
                self.last_attempt = Some(now);
                let reply = handle(request, &may_launch);
                self.pending_until = (reply == Reply::LaunchQueued).then(|| now + PENDING_WINDOW);
                reply
            }
            Request::PcvrReady => {
                // Consume an existing intent before rechecking Steam. A failed launch
                // or an interrupted reply must not replay it on the next connection.
                let Some(deadline) = self.pending_until.take().filter(|deadline| now < *deadline)
                else {
                    return Reply::NoPending;
                };
                self.last_attempt = Some(now);
                handle(request, &|| may_launch() && Instant::now() < deadline)
            }
        }
    }
}

fn handle(request: Request, may_launch: &dyn Fn() -> bool) -> Reply {
    let mut commands = match super::games::prepare_the_lab() {
        Ok(command) => command,
        Err(reply) => return reply,
    };
    match request {
        Request::Status => Reply::Ready,
        // Steam registry, library volumes and manifests are checked before either final gate.
        Request::LaunchTheLab if may_launch() && commands.start_steamvr.spawn().is_ok() => {
            Reply::LaunchQueued
        }
        Request::PcvrReady if may_launch() && commands.start_game.spawn().is_ok() => {
            Reply::LaunchAccepted
        }
        Request::LaunchTheLab | Request::PcvrReady => Reply::LaunchFailed,
    }
}

fn serve(
    mut stream: TcpStream,
    tokens: &Tokens,
    queue: &mut LaunchQueue,
    stopping: &impl Fn() -> bool,
    handle: impl FnOnce(Request, &dyn Fn() -> bool) -> Reply,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut packet = [0; REQUEST_LEN];
    let mut unread = packet.as_mut_slice();
    while !unread.is_empty() {
        stream.set_read_timeout(Some(remaining(deadline, stopping)?.min(POLL_INTERVAL)))?;
        match stream.read(unread) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(count) => unread = &mut unread[count..],
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    remaining(deadline, stopping)?;
    let request = tokens.authenticate(&packet)?;
    let reply = queue.dispatch(
        request,
        Instant::now(),
        || remaining(deadline, stopping).is_ok(),
        handle,
    );
    if request != Request::Status {
        println!("game service The Lab: {reply:?}");
    }
    stream.set_write_timeout(Some(remaining(deadline, stopping)?.min(REPLY_TIMEOUT)))?;
    // A short write is an incomplete reply and the client must not retry a launch.
    if stream.write(&reply.to_bytes())? != REPLY_LEN {
        return Err(io::Error::from(io::ErrorKind::WriteZero));
    }
    Ok(())
}

fn remaining(deadline: Instant, stopping: &impl Fn() -> bool) -> io::Result<Duration> {
    if stopping() {
        return Err(io::Error::from(io::ErrorKind::ConnectionAborted));
    }
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_rejects_lan_duplicate_ports_and_shared_tokens() {
        let config = |endpoint: &str, desktop: &str, pcvr: &str| {
            serde_json::to_vec(&serde_json::json!({
                "endpoint": "127.0.0.1:28282",
                "tokenHex": "01".repeat(32),
                "controlTokenHex": "02".repeat(32),
                "gameEndpoint": endpoint,
                "gameTokenHex": desktop.repeat(32),
                "gameReadyTokenHex": pcvr.repeat(32),
            }))
            .unwrap()
        };
        for (endpoint, port, video, control, desktop, pcvr) in [
            ("0.0.0.0:28284", 28284, 28282, None, "03", "04"),
            ("127.0.0.1:28284", 28285, 28282, None, "03", "04"),
            ("127.0.0.1:28282", 28282, 28285, None, "03", "04"),
            ("127.0.0.1:28284", 28284, 28284, None, "03", "04"),
            ("127.0.0.1:28284", 28284, 28282, Some(28284), "03", "04"),
            ("127.0.0.1:28284", 28284, 28282, None, "01", "04"),
            ("127.0.0.1:28284", 28284, 28282, None, "02", "04"),
            ("127.0.0.1:28284", 28284, 28282, None, "03", "01"),
            ("127.0.0.1:28284", 28284, 28282, None, "03", "02"),
            ("127.0.0.1:28284", 28284, 28282, None, "03", "03"),
            ("127.0.0.1:28284", 28284, 28282, None, "03", ""),
        ] {
            assert!(
                Listener::bind(&config(endpoint, desktop, pcvr), port, video, control).is_err()
            );
        }
    }

    #[test]
    fn loopback_defers_launch_to_one_authenticated_pcvr_ready() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let desktop = [7; 32];
        let pcvr = [8; 32];
        let worker = thread::spawn(move || {
            let tokens = Tokens { desktop, pcvr };
            let mut queue = LaunchQueue::default();
            let mut operations = Vec::new();
            for _ in 0..10 {
                let (stream, _) = listener.accept().unwrap();
                let _ = serve(
                    stream,
                    &tokens,
                    &mut queue,
                    &|| false,
                    |request, may_launch| {
                        assert!(may_launch());
                        operations.push(request);
                        match request {
                            Request::Status => Reply::Ready,
                            Request::LaunchTheLab => Reply::LaunchQueued,
                            Request::PcvrReady => Reply::LaunchAccepted,
                        }
                    },
                );
            }
            operations
        });
        let exchange = |request: Request, token: &[u8; 32]| {
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream.write_all(&request.to_bytes(token)).unwrap();
            let mut reply = [0; REPLY_LEN];
            stream.read_exact(&mut reply)?;
            Reply::from_bytes(&reply)
        };
        assert!(exchange(Request::LaunchTheLab, &[9; 32]).is_err());
        assert!(exchange(Request::LaunchTheLab, &pcvr).is_err());
        assert_eq!(exchange(Request::Status, &desktop).unwrap(), Reply::Ready);
        assert_eq!(
            exchange(Request::PcvrReady, &pcvr).unwrap(),
            Reply::NoPending
        );
        assert_eq!(
            exchange(Request::LaunchTheLab, &desktop).unwrap(),
            Reply::LaunchQueued
        );
        assert_eq!(
            exchange(Request::LaunchTheLab, &desktop).unwrap(),
            Reply::Busy
        );
        assert!(exchange(Request::PcvrReady, &desktop).is_err());
        assert_eq!(
            exchange(Request::PcvrReady, &pcvr).unwrap(),
            Reply::LaunchAccepted
        );
        assert_eq!(
            exchange(Request::PcvrReady, &pcvr).unwrap(),
            Reply::NoPending
        );
        assert_eq!(
            exchange(Request::LaunchTheLab, &desktop).unwrap(),
            Reply::Busy
        );
        assert_eq!(
            worker.join().unwrap(),
            [Request::Status, Request::LaunchTheLab, Request::PcvrReady]
        );
    }

    #[test]
    fn expired_or_failed_intents_cannot_launch_later() {
        let mut queue = LaunchQueue::default();
        let now = Instant::now();
        let can_launch = || true;
        assert_eq!(
            queue.dispatch(Request::LaunchTheLab, now, can_launch, |_, _| {
                Reply::LaunchQueued
            }),
            Reply::LaunchQueued
        );
        let expired = now + PENDING_WINDOW;
        assert_eq!(
            queue.dispatch(Request::PcvrReady, expired, can_launch, |_, _| panic!(
                "expired"
            )),
            Reply::NoPending
        );
        assert_eq!(
            queue.dispatch(Request::LaunchTheLab, expired, can_launch, |_, _| {
                Reply::LaunchFailed
            }),
            Reply::LaunchFailed
        );
        assert_eq!(
            queue.dispatch(Request::PcvrReady, expired, can_launch, |_, _| panic!(
                "never queued"
            )),
            Reply::NoPending
        );
        let later = expired + LAUNCH_INTERVAL;
        assert_eq!(
            queue.dispatch(Request::LaunchTheLab, later, can_launch, |_, _| {
                Reply::LaunchQueued
            }),
            Reply::LaunchQueued
        );
        assert_eq!(
            queue.dispatch(Request::PcvrReady, later, can_launch, |_, _| {
                Reply::LaunchFailed
            }),
            Reply::LaunchFailed
        );
        assert_eq!(
            queue.dispatch(Request::PcvrReady, later, can_launch, |_, _| panic!(
                "already consumed"
            )),
            Reply::NoPending
        );
    }
}
