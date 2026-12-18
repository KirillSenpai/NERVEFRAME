// SPDX-License-Identifier: MIT OR Apache-2.0
//! Windows desktop capture, streaming, and optional authenticated input and game launch.

#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod video;
#[cfg(windows)]
mod control;
#[cfg(windows)]
mod games;
#[cfg(windows)]
mod game_service;
#[cfg(windows)]
mod lan;

use openstreamxr_protocol::{FrameHeader, MAX_HEIGHT, MAX_WIDTH, StreamConfig, parse_token_hex, verify_auth};
use std::{
    env, fs,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
const AUTH_TIMEOUT: Duration = Duration::from_secs(2);
const AUTH_POLL: Duration = Duration::from_millis(100);

struct Options {
    config: Option<PathBuf>, bind: Option<SocketAddr>, width: u32, height: u32,
    fps: u32, quality: u8, duration: Option<Duration>, capture_once: Option<PathBuf>,
    save_first_frame: Option<PathBuf>,
    codec: String, ffmpeg: Option<PathBuf>, bitrate: u32,
    control_port: Option<u16>, game_port: Option<u16>, stop_file: Option<PathBuf>,
    lan_dir: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut result = Self { config: None, bind: None, width:1280, height:720,
            fps:15, quality:80, duration:None, capture_once:None, save_first_frame:None,
            codec:"jpeg".into(), ffmpeg:None, bitrate:40_000_000, control_port:None, game_port:None, stop_file:None, lan_dir:None };
        let mut args = env::args().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--help" || arg == "-h" {
                println!("NERVEFRAME Host\n\
                    --config session.json [--bind 127.0.0.1:28282] [--width 1280] [--height 720]\n\
                    [--fps 15] [--quality 80] [--duration SECONDS] [--save-first-frame local.jpg]\n\
                    --capture-once local.jpg (capture/encode one frame without opening a socket)\n\
                    --codec av1|hevc|h264 --ffmpeg path/to/ffmpeg.exe [--fps 60] [--bitrate 40000000]\n\
                    [--control-port 28283] [--game-port 28284] [--stop-file path/to/stop-request]\n\
                    JPEG uses scaled primary capture. Video uses native DXGI capture and NVENC; no software fallback.\n\
                    games list --json | games launch APP_ID");
                std::process::exit(0);
            }
            let value = args.next().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("missing value for {arg}")))?;
            match arg.as_str() {
                "--config" => result.config = Some(value.into()),
                "--bind" => result.bind = Some(value.parse()?),
                "--width" => result.width = value.parse()?,
                "--height" => result.height = value.parse()?,
                "--fps" => result.fps = value.parse()?,
                "--quality" => result.quality = value.parse()?,
                "--duration" => result.duration = Some(Duration::from_secs(value.parse()?)),
                "--capture-once" => result.capture_once = Some(value.into()),
                "--save-first-frame" => result.save_first_frame = Some(value.into()),
                "--codec" => result.codec = value,
                "--ffmpeg" => result.ffmpeg = Some(value.into()),
                "--bitrate" => result.bitrate = value.parse()?,
                "--control-port" => result.control_port = Some(value.parse()?),
                "--game-port" => result.game_port = Some(value.parse()?),
                "--stop-file" => result.stop_file = Some(value.into()),
                "--lan-dir" => result.lan_dir = Some(value.into()),
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("unknown option {arg}")).into()),
            }
        }
        if !(1..=MAX_WIDTH).contains(&result.width) || !(1..=MAX_HEIGHT).contains(&result.height)
            || !(1..=60).contains(&result.fps) || !(1..=100).contains(&result.quality)
            || result.duration.is_some_and(|duration| duration.is_zero()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "width/height/fps/quality/duration outside supported bounds").into());
        }
        if result.lan_dir.is_some() && result.codec == "jpeg" {
            return Err(io::Error::other("LAN requires AV1, HEVC or H.264").into());
        }
        if !matches!(result.codec.as_str(), "jpeg" | "h264" | "hevc" | "av1") || !(1_000_000..=200_000_000).contains(&result.bitrate) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "unsupported codec or video bitrate").into());
        }
        if result.codec != "jpeg" && (result.ffmpeg.is_none() || result.capture_once.is_some() || result.save_first_frame.is_some()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Hardware video requires --ffmpeg and does not support JPEG capture options").into());
        }
        if result.control_port.is_some_and(|port| port < 1024 || result.codec == "jpeg") {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "desktop control requires hardware video and a nonprivileged port").into());
        }
        if result.game_port.is_some_and(|port| port < 1024 || result.codec == "jpeg" || Some(port) == result.control_port || result.bind.is_some_and(|bind| bind.port() == port)) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "game service requires hardware video and a distinct nonprivileged port").into());
        }
        Ok(result)
    }
}

struct Frame { header: FrameHeader, jpeg: Vec<u8> }

struct Shared {
    latest: Mutex<Option<Arc<Frame>>>, changed: Condvar,
    stop: AtomicBool, deadline: Option<Instant>, error: Mutex<Option<String>>,
    captured: AtomicU64, sent: AtomicU64, skipped: AtomicU64,
}

impl Shared {
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || INTERRUPTED.load(Ordering::Relaxed)
            || self.deadline.is_some_and(|deadline| Instant::now() >= deadline)
    }
    fn report(&self, elapsed: Duration) {
        println!("frames captured={} sent={} skipped={} elapsed_s={:.1}",
            self.captured.load(Ordering::Relaxed), self.sent.load(Ordering::Relaxed),
            self.skipped.load(Ordering::Relaxed), elapsed.as_secs_f64());
    }
}

fn main() {
    if let Err(error) = run() { eprintln!("host error: {error}"); std::process::exit(1); }
}

#[cfg(not(windows))]
fn run() -> Result<()> { Err(io::Error::new(io::ErrorKind::Unsupported, "desktop capture requires Windows").into()) }

#[cfg(windows)]
fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "games") {
        return games::run(args);
    }
    let options = Options::parse()?;
    capture::install_interrupt_handler()?;
    let _stop_watch = options.stop_file.clone().map(control::StopWatch::new).transpose()?;
    if options.codec != "jpeg" { return video::run(&options); }
    if let Some(path) = &options.capture_once {
        let mut capture = capture::DesktopCapture::new(options.width, options.height)?;
        let begin = Instant::now();
        let frame = capture_frame(&mut capture, options.quality, 1)?;
        fs::write(path, &frame.jpeg)?;
        println!("capture complete width={} height={} jpeg_bytes={} capture_encode_ms={:.2}",
            frame.header.width, frame.header.height, frame.jpeg.len(), begin.elapsed().as_secs_f64()*1000.0);
        return Ok(());
    }
    let config_path = options.config.as_ref().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--config is required for streaming"))?;
    // serde errors report location, never the contents of the secret session file.
    let config: StreamConfig = serde_json::from_slice(&fs::read(config_path)?)?;
    config.validate()?;
    let token = parse_token_hex(&config.token_hex)?;
    let address = match options.bind { Some(address) => address, None => config.endpoint.parse()? };
    if !address.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "this preview host only binds loopback; use the ADB tunnel").into());
    }
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    let deadline = options.duration.map(|duration| start.checked_add(duration)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "duration is too large"))).transpose()?;
    let shared = Arc::new(Shared { latest:Mutex::new(None), changed:Condvar::new(),
        stop:AtomicBool::new(false), deadline, error:Mutex::new(None),
        captured:AtomicU64::new(0), sent:AtomicU64::new(0), skipped:AtomicU64::new(0) });
    let producer_state = Arc::clone(&shared);
    let producer = thread::Builder::new().name("desktop-capture".into()).spawn(move || {
        if let Err(error) = produce(&options, &producer_state, start) {
            *producer_state.error.lock().unwrap() = Some(error.to_string());
            producer_state.stop.store(true, Ordering::Relaxed);
            producer_state.changed.notify_all();
        }
    })?;
    println!("host listening {} transport=JPEG/TCP scope=loopback", listener.local_addr()?);
    while !shared.stopping() {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Err(error) = serve_client(&mut stream, &token, &shared) {
                    if error.kind() == io::ErrorKind::PermissionDenied { eprintln!("authentication rejected"); }
                    else if !shared.stopping() { eprintln!("client disconnected: {error}"); }
                }
                let _ = stream.shutdown(Shutdown::Both);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                *shared.error.lock().unwrap() = Some(format!("accept failed: {error}"));
                break;
            }
        }
    }
    shared.stop.store(true, Ordering::Relaxed);
    shared.changed.notify_all();
    producer.join().map_err(|_| io::Error::other("capture thread panicked"))?;
    shared.report(start.elapsed());
    println!("host stopped");
    if let Some(error) = shared.error.lock().unwrap().take() { return Err(io::Error::other(error).into()); }
    Ok(())
}

#[cfg(windows)]
fn capture_frame(capture: &mut capture::DesktopCapture, quality: u8, sequence: u64) -> Result<Frame> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros().try_into()?;
    let (width, height) = (capture.width, capture.height);
    let rgb = capture.capture_rgb()?;
    let mut jpeg = Vec::with_capacity(256 * 1024);
    jpeg_encoder::Encoder::new(&mut jpeg, quality).encode(rgb, width as u16,
        height as u16, jpeg_encoder::ColorType::Rgb)?;
    let header = FrameHeader::new(jpeg.len().try_into()?, width, height, sequence, timestamp)?;
    Ok(Frame { header, jpeg })
}

#[cfg(windows)]
fn produce(options: &Options, shared: &Shared, start: Instant) -> Result<()> {
    let mut capture = capture::DesktopCapture::new(options.width, options.height)?;
    println!("capture source=primary-monitor output={}x{} fps={} quality={}", capture.width, capture.height, options.fps, options.quality);
    let interval = Duration::from_secs_f64(1.0 / options.fps as f64);
    let mut next = Instant::now();
    let mut next_report = next + Duration::from_secs(2);
    let mut sequence = 0;
    while !shared.stopping() {
        let frame_start = Instant::now();
        sequence += 1;
        let frame = capture_frame(&mut capture, options.quality, sequence)?;
        if sequence == 1 {
            if let Some(path) = &options.save_first_frame { fs::write(path, &frame.jpeg)?; }
        }
        let bytes = frame.jpeg.len();
        // Replacing this one slot drops stale frames. The socket never blocks the producer.
        *shared.latest.lock().unwrap() = Some(Arc::new(frame));
        shared.captured.store(sequence, Ordering::Relaxed);
        shared.changed.notify_all();
        if Instant::now() >= next_report {
            shared.report(start.elapsed());
            println!("capture_encode_ms={:.2} jpeg_bytes={bytes}", frame_start.elapsed().as_secs_f64()*1000.0);
            next_report = Instant::now() + Duration::from_secs(2);
        }
        next += interval;
        if next < Instant::now() { next = Instant::now(); }
        while Instant::now() < next && !shared.stopping() {
            thread::sleep(next.saturating_duration_since(Instant::now()).min(Duration::from_millis(10)));
        }
    }
    Ok(())
}

/// A socket timeout alone is per read: a peer sending one byte at a time could
/// keep read_exact alive. Bound the whole handshake and observe host shutdown.
struct AuthReader<'a> {
    stream: &'a mut TcpStream,
    shared: &'a Shared,
    deadline: Instant,
}

impl AuthReader<'_> {
    fn remaining(&self) -> io::Result<Duration> {
        if self.shared.stopping() {
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "host stopped during authentication"));
        }
        self.deadline.checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "session authentication deadline expired"))
    }
}

impl Read for AuthReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() { return Ok(0); }
        loop {
            let mut wait = self.remaining()?.min(AUTH_POLL);
            if let Some(deadline) = self.shared.deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "host stopped during authentication"));
                }
                wait = wait.min(remaining);
            }
            self.stream.set_read_timeout(Some(wait))?;
            match self.stream.read(buffer) {
                Ok(count) => {
                    // Bytes that arrive at/after a deadline must not turn a
                    // timed-out or cancelled handshake into successful auth.
                    self.remaining()?;
                    return Ok(count);
                }
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock
                    | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn authenticate_client(stream: &mut TcpStream, token: &[u8; 32], shared: &Shared,
                       deadline: Instant) -> io::Result<()> {
    verify_auth(&mut AuthReader { stream, shared, deadline }, token)
}

fn serve_client(stream: &mut TcpStream, token: &[u8; 32], shared: &Shared) -> io::Result<()> {
    // Winsock accept inherits the nonblocking listener's socket properties.
    // This path uses blocking I/O with explicit authentication/write deadlines.
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    authenticate_client(stream, token, shared, Instant::now() + AUTH_TIMEOUT)?;
    println!("client authenticated");
    let mut previous = 0;
    while !shared.stopping() {
        let mut latest = shared.latest.lock().unwrap();
        while latest.as_ref().is_none_or(|frame| frame.header.sequence == previous) && !shared.stopping() {
            latest = shared.changed.wait_timeout(latest, Duration::from_millis(100)).unwrap().0;
        }
        if shared.stopping() { break; }
        let frame = Arc::clone(latest.as_ref().unwrap());
        drop(latest);
        frame.header.write_to(stream)?;
        stream.write_all(&frame.jpeg)?;
        if previous != 0 { shared.skipped.fetch_add(frame.header.sequence.saturating_sub(previous + 1), Ordering::Relaxed); }
        previous = frame.header.sequence;
        shared.sent.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openstreamxr_protocol::write_auth;
    use std::sync::atomic::AtomicUsize;

    fn connection_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        (server, client)
    }

    fn shared(deadline: Option<Instant>) -> Shared {
        Shared { latest: Mutex::new(None), changed: Condvar::new(), stop: AtomicBool::new(false),
            deadline, error: Mutex::new(None), captured: AtomicU64::new(0),
            sent: AtomicU64::new(0), skipped: AtomicU64::new(0) }
    }

    #[test]
    fn complete_authentication_is_accepted() {
        let (mut server, mut client) = connection_pair();
        write_auth(&mut client, &[7; 32]).unwrap();
        authenticate_client(&mut server, &[7; 32], &shared(None),
            Instant::now() + Duration::from_millis(50)).unwrap();
    }

    #[test]
    fn partial_handshake_has_an_overall_deadline() {
        let (mut server, mut client) = connection_pair();
        client.write_all(b"OSXR0001").unwrap();
        let start = Instant::now();
        let error = authenticate_client(&mut server, &[7; 32], &shared(None),
            start + Duration::from_millis(50)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_millis(500), "partial auth exceeded its deadline");
    }

    #[test]
    fn progress_from_dripped_bytes_does_not_extend_the_deadline() {
        let (mut server, mut client) = connection_pair();
        let writes = Arc::new(AtomicUsize::new(0));
        let writer_count = Arc::clone(&writes);
        let start = Instant::now();
        let deadline = start + Duration::from_millis(50);
        let writer = thread::spawn(move || {
            let mut handshake = Vec::new();
            write_auth(&mut handshake, &[7; 32]).unwrap();
            for byte in handshake {
                if client.write_all(&[byte]).is_err() { break; }
                writer_count.fetch_add(1, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(5));
            }
        });
        let error = authenticate_client(&mut server, &[7; 32], &shared(None), deadline).unwrap_err();
        let elapsed = start.elapsed();
        let _ = server.shutdown(Shutdown::Both);
        writer.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(writes.load(Ordering::Relaxed) >= 2, "test must exercise partial progress");
        assert!(elapsed < Duration::from_millis(500), "dripped auth extended the deadline");
    }

    #[test]
    fn stopping_host_cancels_a_partial_handshake() {
        let (mut server, mut client) = connection_pair();
        client.write_all(b"OSXR0001").unwrap();
        let shared = Arc::new(shared(None));
        let server_state = Arc::clone(&shared);
        let worker = thread::spawn(move || authenticate_client(&mut server, &[7; 32],
            &server_state, Instant::now() + AUTH_TIMEOUT));
        thread::sleep(Duration::from_millis(20));
        let stopped_at = Instant::now();
        shared.stop.store(true, Ordering::Relaxed);
        let error = worker.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert!(stopped_at.elapsed() < Duration::from_millis(500), "auth did not observe host stop");
    }

    #[test]
    fn session_duration_cancels_a_partial_handshake() {
        let (mut server, mut client) = connection_pair();
        client.write_all(b"OSXR0001").unwrap();
        let start = Instant::now();
        let shared = shared(Some(start + Duration::from_millis(50)));
        let error = authenticate_client(&mut server, &[7; 32], &shared, start + AUTH_TIMEOUT).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert!(start.elapsed() < Duration::from_millis(500), "auth delayed the session duration");
    }

    #[test]
    fn rejected_authentication_never_writes_an_available_desktop_frame() {
        let (mut server, mut client) = connection_pair();
        write_auth(&mut client, &[8; 32]).unwrap();
        let shared = shared(None);
        *shared.latest.lock().unwrap() = Some(Arc::new(Frame {
            header: FrameHeader::new(1, 1, 1, 1, 0).unwrap(), jpeg: vec![42],
        }));
        let error = serve_client(&mut server, &[7; 32], &shared).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        drop(server);
        client.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let mut received = Vec::new();
        client.read_to_end(&mut received).unwrap();
        assert!(received.is_empty(), "desktop bytes were sent before successful authentication");
        assert_eq!(shared.sent.load(Ordering::Relaxed), 0);
    }
}
