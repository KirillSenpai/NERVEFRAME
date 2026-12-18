// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{
    protocol::{self, Command, Response, Status},
    state::{ApplyError, CleanupFailure, PressedState},
    BackendError, BackendErrorKind, InputBackend,
};
use std::{
    fmt,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub const DEFAULT_PORT: u16 = 28283;
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(2);
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(3);
pub const WRITE_TIMEOUT: Duration = Duration::from_millis(250);
pub const EVENTS_PER_SECOND: f64 = 1000.0;
pub const EVENT_BURST: f64 = 128.0;

pub struct ServerConfig {
    pub bind: SocketAddr,
    pub token: [u8; 32],
}
impl ServerConfig {
    pub fn loopback(token: [u8; 32]) -> Self {
        Self {
            bind: ([127, 0, 0, 1], DEFAULT_PORT).into(),
            token,
        }
    }
}
impl fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerConfig")
            .field("bind", &self.bind)
            .field("token", &"[redacted]")
            .finish()
    }
}

#[derive(Debug)]
pub enum Notice {
    Authenticated,
    Rejected(Status),
    Closed(Status),
    Backend(BackendError),
    Transport(io::ErrorKind),
}
#[derive(Debug)]
pub enum RunError {
    Io(io::Error),
    Cleanup(CleanupFailure),
}
impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => e.fmt(f),
            Self::Cleanup(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for RunError {}
impl From<io::Error> for RunError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub struct ControlServer {
    listener: TcpListener,
    token: [u8; 32],
}
impl ControlServer {
    /// This development transport deliberately rejects LAN binds. A later LAN
    /// transport needs its own security design rather than silently exposing it.
    pub fn bind(config: ServerConfig) -> io::Result<Self> {
        if !config.bind.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "desktop control binds loopback only",
            ));
        }
        let listener = TcpListener::bind(config.bind)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            token: config.token,
        })
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    /// Blocking dedicated worker. The observer must return promptly and must not
    /// panic. No input event or typed text is logged by this crate.
    pub fn run(
        self,
        backend: &mut impl InputBackend,
        stop: &AtomicBool,
        mut observer: impl FnMut(Notice),
    ) -> Result<(), RunError> {
        while !stop.load(Ordering::Acquire) {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let outcome = self.serve(&mut stream, backend, stop, &mut observer);
                    let _ = stream.shutdown(Shutdown::Both);
                    outcome?;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
    fn serve(
        &self,
        stream: &mut TcpStream,
        backend: &mut impl InputBackend,
        stop: &AtomicBool,
        observer: &mut impl FnMut(Notice),
    ) -> Result<(), RunError> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        let mut auth = [0; protocol::AUTH_LEN];
        if let Err(error) = read_bounded(stream, &mut auth, Instant::now() + AUTH_TIMEOUT, stop) {
            observer(Notice::Transport(error.kind()));
            return Ok(());
        }
        if protocol::verify_auth(&auth, &self.token).is_err() {
            let _ = reply(
                stream,
                Response {
                    sequence: 0,
                    status: Status::AuthRejected,
                    detail: 0,
                },
                stop,
            );
            observer(Notice::Rejected(Status::AuthRejected));
            return Ok(());
        }
        if let Err(error) = backend.check_access() {
            let status = backend_status(&error);
            let detail = error.os_code.unwrap_or(0) as u32;
            observer(Notice::Backend(error));
            let _ = reply(
                stream,
                Response {
                    sequence: 0,
                    status,
                    detail,
                },
                stop,
            );
            return Ok(());
        }
        if let Err(error) = reply(
            stream,
            Response {
                sequence: 0,
                status: Status::Ok,
                detail: 0,
            },
            stop,
        ) {
            observer(Notice::Transport(error.kind()));
            return Ok(());
        }
        observer(Notice::Authenticated);
        let mut pressed = PressedState::default();
        let mut sequences = Sequence::default();
        let mut rate = Rate::new();
        let start = Instant::now();
        let end = loop {
            let mut bytes = [0; protocol::COMMAND_LEN];
            if let Err(error) =
                read_bounded(stream, &mut bytes, Instant::now() + IDLE_TIMEOUT, stop)
            {
                let status = if stop.load(Ordering::Acquire) {
                    Status::Stopping
                } else if error.kind() == io::ErrorKind::TimedOut {
                    Status::IdleTimeout
                } else {
                    Status::Ok
                };
                observer(Notice::Transport(error.kind()));
                break Response {
                    sequence: sequences.last,
                    status,
                    detail: 0,
                };
            }
            let command = match Command::from_bytes(&bytes) {
                Ok(command) => command,
                Err(_) => {
                    break Response {
                        sequence: 0,
                        status: Status::Malformed,
                        detail: 0,
                    }
                }
            };
            if !sequences.accept(command.sequence) {
                break Response {
                    sequence: command.sequence,
                    status: Status::Sequence,
                    detail: 0,
                };
            }
            if !rate.consume(start.elapsed()) {
                break Response {
                    sequence: command.sequence,
                    status: Status::RateLimited,
                    detail: 0,
                };
            }
            if let Err(error) = pressed.apply(command.event, backend) {
                let (status, detail) = match error {
                    ApplyError::Backend(error) => {
                        let status = backend_status(&error);
                        let detail = error.os_code.unwrap_or(0) as u32;
                        observer(Notice::Backend(error));
                        (status, detail)
                    }
                    ApplyError::Cleanup(error) => {
                        // Retry through the common finalizer below; failed
                        // releases remain tracked, never hidden by a new client.
                        for cause in error.errors {
                            observer(Notice::Backend(cause));
                        }
                        (Status::CleanupFailed, 0)
                    }
                    ApplyError::HeldKeyLimit => (Status::RateLimited, 0),
                    ApplyError::Invalid(_) => (Status::Malformed, 0),
                };
                break Response {
                    sequence: command.sequence,
                    status,
                    detail,
                };
            }
            if let Err(error) = reply(
                stream,
                Response {
                    sequence: command.sequence,
                    status: Status::Ok,
                    detail: 0,
                },
                stop,
            ) {
                observer(Notice::Transport(error.kind()));
                break Response {
                    sequence: command.sequence,
                    status: Status::Ok,
                    detail: 0,
                };
            }
        };
        // Always finalize after authenticated transport/protocol/backend errors,
        // rate limits, idle timeout and stop. Never accept another client if any
        // remote-owned input could not be released.
        if let Err(error) = pressed.release_all(backend) {
            let _ = reply(
                stream,
                Response {
                    status: Status::CleanupFailed,
                    ..end
                },
                stop,
            );
            for cause in &error.errors {
                observer(Notice::Backend(cause.clone()));
            }
            observer(Notice::Closed(Status::CleanupFailed));
            return Err(RunError::Cleanup(error));
        }
        if end.status != Status::Ok {
            let _ = reply(stream, end, stop);
        }
        observer(Notice::Closed(end.status));
        Ok(())
    }
}
fn backend_status(error: &BackendError) -> Status {
    if error.kind == BackendErrorKind::AccessDenied {
        Status::BackendDenied
    } else {
        Status::BackendFailure
    }
}

#[derive(Default)]
struct Sequence {
    last: u64,
}
impl Sequence {
    fn accept(&mut self, value: u64) -> bool {
        if self.last.checked_add(1) != Some(value) {
            return false;
        }
        self.last = value;
        true
    }
}
struct Rate {
    tokens: f64,
    last: Duration,
}
impl Rate {
    fn new() -> Self {
        Self {
            tokens: EVENT_BURST,
            last: Duration::ZERO,
        }
    }
    fn consume(&mut self, now: Duration) -> bool {
        if now < self.last {
            return false;
        }
        self.tokens = (self.tokens
            + now.saturating_sub(self.last).as_secs_f64() * EVENTS_PER_SECOND)
            .min(EVENT_BURST);
        self.last = now;
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}
fn check_deadline(deadline: Instant, stop: &AtomicBool) -> io::Result<Duration> {
    if stop.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "control server stopping",
        ));
    }
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "control packet deadline expired"))
}
fn read_bounded(
    stream: &mut TcpStream,
    mut bytes: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> io::Result<()> {
    while !bytes.is_empty() {
        check_deadline(deadline, stop)?;
        match stream.read(bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "control peer closed",
                ))
            }
            Ok(count) => {
                bytes = &mut bytes[count..];
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => wait_io(
                stream,
                false,
                check_deadline(deadline, stop)?.min(Duration::from_millis(100)),
            )?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    check_deadline(deadline, stop)?;
    Ok(())
}
fn reply(stream: &mut TcpStream, response: Response, stop: &AtomicBool) -> io::Result<()> {
    let data = response.to_bytes();
    let mut bytes = data.as_slice();
    let deadline = Instant::now() + WRITE_TIMEOUT;
    while !bytes.is_empty() {
        check_deadline(deadline, stop)?;
        match stream.write(bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "control response write zero",
                ))
            }
            Ok(count) => {
                bytes = &bytes[count..];
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => wait_io(
                stream,
                true,
                check_deadline(deadline, stop)?.min(Duration::from_millis(100)),
            )?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn wait_io(stream: &TcpStream, write: bool, timeout: Duration) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    #[repr(C)]
    struct PollFd {
        socket: usize,
        events: i16,
        returned: i16,
    }
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAPoll(fds: *mut PollFd, count: u32, millis: i32) -> i32;
        fn WSAGetLastError() -> i32;
    }
    let mut fd = PollFd {
        socket: stream.as_raw_socket() as usize,
        events: if write { 0x10 } else { 0x100 },
        returned: 0,
    };
    // SAFETY: live socket and one valid, WSAPOLLFD-compatible descriptor.
    if unsafe {
        WSAPoll(
            &mut fd,
            1,
            timeout.as_millis().max(1).min(i32::MAX as u128) as i32,
        )
    } < 0
    {
        let error = io::Error::from_raw_os_error(unsafe { WSAGetLastError() });
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}
#[cfg(not(windows))]
fn wait_io(_stream: &TcpStream, _write: bool, timeout: Duration) -> io::Result<()> {
    thread::sleep(timeout.min(Duration::from_millis(2)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sequence_cannot_repeat_skip_rewind_or_wrap() {
        let mut seq = Sequence::default();
        assert!(!seq.accept(0));
        assert!(seq.accept(1));
        assert!(!seq.accept(1));
        assert!(!seq.accept(3));
        assert!(seq.accept(2));
        seq.last = u64::MAX;
        assert!(!seq.accept(0));
    }
    #[test]
    fn rate_has_a_bounded_burst_and_monotonic_refill() {
        let mut rate = Rate::new();
        for _ in 0..128 {
            assert!(rate.consume(Duration::ZERO));
        }
        assert!(!rate.consume(Duration::ZERO));
        assert!(rate.consume(Duration::from_millis(1)));
        assert!(!rate.consume(Duration::from_millis(1)));
        assert!(!rate.consume(Duration::ZERO));
        assert!(rate.consume(Duration::from_secs(1)));
    }
    #[test]
    fn server_config_debug_redacts_token() {
        let text = format!("{:?}", ServerConfig::loopback([0xab; 32]));
        assert!(text.contains("redacted"));
        assert!(!text.contains("171"));
    }
}
