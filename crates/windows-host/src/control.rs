// SPDX-License-Identifier: MIT OR Apache-2.0
use super::{capture, INTERRUPTED};
use openstreamxr_desktop_control::{
    BackendError, BackendErrorKind, InputBackend,
    protocol::{InputEvent, parse_token_hex},
    server::{ControlServer, ServerConfig},
    windows::WindowsBackend,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    thread::{self, JoinHandle},
    time::Duration,
};

struct SingleMonitor {
    backend: WindowsBackend,
    size: (u32, u32),
}

impl InputBackend for SingleMonitor {
    fn check_access(&mut self) -> Result<(), BackendError> {
        self.backend.check_access()
    }

    fn inject(&mut self, event: InputEvent) -> Result<(), BackendError> {
        // Permit key/button releases even after the monitor has changed.
        let release = matches!(event, InputEvent::Button { down: false, .. } | InputEvent::Key { down: false, .. });
        if !release && !capture::single_monitor_has_size(self.size) {
            return Err(BackendError {
                kind: BackendErrorKind::Unavailable,
                operation: "capture monitor changed; restart the desktop session",
                os_code: None,
            });
        }
        self.backend.inject(event)
    }
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<io::Result<()>>>,
}

impl Worker {
    pub fn start(path: &Path, port: u16, size: (u32, u32)) -> super::Result<Self> {
        if !capture::single_monitor_has_size(size) {
            return Err(io::Error::other("desktop input preview requires one active monitor").into());
        }
        let config: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        let token = config["controlTokenHex"].as_str().ok_or_else(|| io::Error::other("control token missing"))?;
        let mut config = ServerConfig::loopback(parse_token_hex(token)?);
        config.bind.set_port(port);
        let server = ControlServer::bind(config)?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let handle = thread::Builder::new().name("desktop-control".into()).spawn(move || {
            let mut backend = SingleMonitor { backend: WindowsBackend::default(), size };
            println!("desktop control listening on loopback port {port}");
            let result = server.run(&mut backend, &worker_stop, |notice| println!("desktop control: {notice:?}"));
            result.map_err(|error| {
                eprintln!("desktop control stopped: {error}");
                INTERRUPTED.store(true, Ordering::Release);
                io::Error::other(error)
            })
        })?;
        Ok(Self { stop, handle: Some(handle) })
    }

    fn join(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.join().map_err(|_| io::Error::other("desktop control worker panicked"))??;
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> { self.join() }
}

impl Drop for Worker {
    fn drop(&mut self) { let _ = self.join(); }
}

pub struct StopWatch {
    done: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl StopWatch {
    pub fn new(path: PathBuf) -> io::Result<Self> {
        let done = Arc::new(AtomicBool::new(false));
        let worker_done = Arc::clone(&done);
        let handle = thread::Builder::new().name("session-stop-watch".into()).spawn(move || {
            while !worker_done.load(Ordering::Acquire) {
                if path.is_file() {
                    INTERRUPTED.store(true, Ordering::Release);
                    break;
                }
                thread::park_timeout(Duration::from_millis(50));
            }
        })?;
        Ok(Self { done, handle: Some(handle) })
    }
}

impl Drop for StopWatch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}
