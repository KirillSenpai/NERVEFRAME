// SPDX-License-Identifier: MIT OR Apache-2.0
//! Discovery, pairing and encrypted desktop links live outside the XR thread.
//! A LAN profile is published only after authenticating the selected PC.
use openstreamxr_protocol::{
    lan::{self, Proof, Role},
    parse_token_hex,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs, io,
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Host {
    pub id: u64,
    pub name: String,
    pub trusted: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum State {
    #[default]
    Idle,
    Pairing,
    Connecting,
    Connected,
    Rejected,
    Offline,
}
#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct Snapshot {
    pub hosts: Vec<Host>,
    pub state: State,
    pub selected: Option<u64>,
    pub revision: u64,
}
enum Command {
    Pair(u64, String),
    Select(u64),
    Forget,
}
type View = Arc<Mutex<Arc<Snapshot>>>;
pub struct Client {
    root: Option<PathBuf>,
    view: View,
    commands: Option<SyncSender<Command>>,
    worker: Option<JoinHandle<()>>,
}
impl Client {
    pub fn start(root: Option<PathBuf>) -> Self {
        let view = View::default();
        let (tx, rx) = mpsc::sync_channel(4);
        let worker = root.clone().and_then(|path| {
            let shared = view.clone();
            let _ = fs::create_dir_all(&path);
            // Ephemeral local sockets never survive a process restart.
            clear_profiles(&path);
            let store = Store::load(&path);
            let initial = Snapshot {
                selected: store.selected,
                state: if store.selected.is_some() {
                    State::Connecting
                } else {
                    State::Idle
                },
                ..Default::default()
            };
            *shared.lock().unwrap() = Arc::new(initial);
            thread::Builder::new()
                .name("network-discovery".into())
                .spawn(move || {
                    if let Err(e) = discover(&path, store, &shared, rx) {
                        crate::log_message(
                            5,
                            &format!("lan_discovery=stopped reason={:?}", e.kind()),
                        );
                    }
                    clear_profiles(&path);
                })
                .ok()
        });
        Self {
            root,
            view,
            commands: Some(tx),
            worker,
        }
    }
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.view.lock().unwrap().clone()
    }
    pub fn config_path(&self) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        if self.snapshot().selected.is_some() {
            let file = root.join("lan-desktop.json");
            return file.is_file().then_some(file);
        }
        Some(root.join("desktop-session.json"))
    }
    fn enqueue(&self, cmd: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.try_send(cmd);
        }
    }
    pub fn pair(&self, id: u64, code: &str) {
        if code.len() == 8 && code.bytes().all(|c| c.is_ascii_digit()) {
            self.enqueue(Command::Pair(id, code.into()));
        }
    }
    pub fn select(&self, id: u64) {
        self.enqueue(Command::Select(id));
    }
    pub fn forget(&self) {
        self.enqueue(Command::Forget);
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn invalid() -> io::Error {
    io::Error::other("invalid LAN data")
}
fn save(path: &Path, data: &Value) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec(data)?)?;
    fs::rename(tmp, path)
}
fn clear_profiles(root: &Path) {
    for file in ["lan-desktop.json", "lan-game.json"] {
        let _ = fs::remove_file(root.join(file));
    }
}
#[derive(Clone)]
struct Trusted {
    name: String,
    ip: Ipv4Addr,
    key: [u8; 32],
}
#[derive(Clone, Default)]
struct Store {
    known: BTreeMap<u64, Trusted>,
    selected: Option<u64>,
}
impl Store {
    fn load(root: &Path) -> Self {
        let mut store = Self::default();
        let Ok(data) = fs::read(root.join("lan-peers.json")) else {
            return store;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&data) else {
            return store;
        };
        if value["version"] != 1 {
            return store;
        }
        if let Some(peers) = value["hosts"].as_array() {
            for p in peers.iter().take(16) {
                if let (Some(id), Some(name), Some(ip), Some(key)) = (
                    p["id"].as_u64(),
                    p["name"].as_str(),
                    p["ip"].as_str().and_then(|s| s.parse::<Ipv4Addr>().ok()),
                    p["key"].as_str().and_then(|s| parse_token_hex(s).ok()),
                ) && allowed_ip(ip)
                    && id != 0
                    && valid_name(name)
                {
                    store.known.insert(
                        id,
                        Trusted {
                            name: name.into(),
                            ip,
                            key,
                        },
                    );
                }
            }
        }
        store.selected = value["selected"]
            .as_u64()
            .filter(|id| store.known.contains_key(id));
        store
    }
    fn save(&self, root: &Path) -> io::Result<()> {
        let hosts:Vec<_>=self.known.iter().map(|(id,t)|json!({"id":id,"name":t.name,"ip":t.ip.to_string(),"key":lan::hex(&t.key)})).collect();
        save(
            &root.join("lan-peers.json"),
            &json!({"version":1,"selected":self.selected,"hosts":hosts}),
        )
    }
}

#[derive(Clone)]
struct Seen {
    name: String,
    ip: Ipv4Addr,
    last: Instant,
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn allowed_ip(ip: Ipv4Addr) -> bool {
    if cfg!(test) {
        return ip == Ipv4Addr::LOCALHOST;
    }
    ip.is_private()
}
fn announcement(bytes: &[u8], peer: SocketAddr) -> Option<(u64, Seen)> {
    let std::net::IpAddr::V4(ip) = peer.ip() else {
        return None;
    };
    if !allowed_ip(ip) {
        return None;
    }
    let body = bytes.strip_prefix(lan::ANNOUNCE)?;
    let id = u64::from_be_bytes(body.get(..8)?.try_into().ok()?);
    let name = std::str::from_utf8(body.get(8..)?).ok()?;
    (id != 0 && valid_name(name)).then(|| {
        (
            id,
            Seen {
                name: name.into(),
                ip,
                last: Instant::now(),
            },
        )
    })
}

fn enroll(root: &Path, store: &Store, id: u64, pc: &Seen, code: &str) -> io::Result<Store> {
    if store.known.len() >= 16 && !store.known.contains_key(&id) {
        return Err(invalid());
    }
    let mut link = lan::connect(
        (pc.ip, lan::PORT).into(),
        id,
        Role::Enroll,
        Proof::Code(code),
    )?;
    let key = link.receive(32)?.try_into().map_err(|_| invalid())?;
    let mut next = store.clone();
    next.known.insert(
        id,
        Trusted {
            name: pc.name.clone(),
            ip: pc.ip,
            key,
        },
    );
    next.selected = Some(id);
    // Keep the old selection until the host has consumed this window.
    let pending = root.join("pending");
    fs::create_dir_all(&pending)?;
    next.save(&pending)?;
    let result = (|| -> io::Result<()> {
        link.send(b"saved")?;
        if link.receive(2)? != b"ok" {
            return Err(invalid());
        }
        fs::rename(pending.join("lan-peers.json"), root.join("lan-peers.json"))
    })();
    let _ = fs::remove_file(pending.join("lan-peers.json"));
    result?;
    Ok(next)
}

struct Relay {
    role: Role,
    listener: TcpListener,
    active: Vec<(TcpStream, JoinHandle<()>)>,
}
impl Relay {
    fn new(role: Role) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            role,
            listener,
            active: Vec::new(),
        })
    }
    fn pump(&mut self, ip: Ipv4Addr, id: u64, key: [u8; 32]) {
        self.active.retain(|(_, t)| !t.is_finished());
        if let Ok((local, _)) = self.listener.accept()
            && self.active.len() < 3
            && let Ok(cancel) = local.try_clone()
        {
            let role = self.role;
            if let Ok(task) = thread::Builder::new()
                .name("lan-stream".into())
                .spawn(move || {
                    if let Ok(channel) =
                        lan::connect((ip, lan::PORT).into(), id, role, Proof::Key(&key))
                    {
                        let _ = channel.bridge(local);
                    }
                })
            {
                self.active.push((cancel, task));
            }
        }
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        for (socket, _) in &self.active {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}
struct Routes {
    ip: Ipv4Addr,
    id: u64,
    key: [u8; 32],
    profile: Vec<u8>,
    relays: Vec<Relay>,
}
impl Routes {
    fn publish(
        root: &Path,
        ip: Ipv4Addr,
        id: u64,
        key: [u8; 32],
        profile: Vec<u8>,
    ) -> io::Result<Self> {
        let remote: Value = serde_json::from_slice(&profile)?;
        let codec = remote["codec"]
            .as_str()
            .filter(|s| matches!(*s, "av1" | "hevc" | "h264"))
            .ok_or_else(invalid)?;
        let fps = remote["frameRate"]
            .as_u64()
            .filter(|v| (1..=60).contains(v))
            .ok_or_else(invalid)?;
        let mut config = json!({"codec":codec,"frameRate":fps});
        let mut relays = Vec::new();
        let mut ready = json!({});
        for (role, endpoint, credential) in [
            (Role::Video, "endpoint", "tokenHex"),
            (Role::Control, "controlEndpoint", "controlTokenHex"),
            (Role::Games, "gameEndpoint", "gameTokenHex"),
        ] {
            if role != Role::Video && remote.get(endpoint).is_none() {
                continue;
            }
            let token = remote[credential].as_str().ok_or_else(invalid)?;
            parse_token_hex(token)?;
            let relay = Relay::new(role)?;
            // The PC may never nominate another host or a local service.
            config[endpoint] = json!(relay.listener.local_addr()?.to_string());
            config[credential] = json!(token);
            if role == Role::Games {
                let ready_token = remote["gameReadyTokenHex"].as_str().ok_or_else(invalid)?;
                parse_token_hex(ready_token)?;
                ready = json!({"gameEndpoint":config[endpoint],"gameTokenHex":ready_token});
            }
            relays.push(relay);
        }
        save(&root.join("lan-game.json"), &ready)?;
        save(&root.join("lan-desktop.json"), &config)?;
        Ok(Self {
            ip,
            id,
            key,
            profile,
            relays,
        })
    }
}
fn discover(root: &Path, mut store: Store, view: &View, rx: Receiver<Command>) -> io::Result<()> {
    let local = if cfg!(test) {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let probe = if cfg!(test) {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::BROADCAST
    };
    let socket =
        UdpSocket::bind((local, lan::PORT + 1)).or_else(|_| UdpSocket::bind((local, 0)))?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    let mut seen = BTreeMap::<u64, Seen>::new();
    let mut next_probe = Instant::now();
    let mut next_profile = Instant::now();
    let mut routes = None::<Routes>;
    let mut snapshot = (**view.lock().unwrap()).clone();
    let mut buf = [0; 128];
    loop {
        if let Some(r) = routes.as_mut() {
            for relay in &mut r.relays {
                relay.pump(r.ip, r.id, r.key);
            }
        }
        let now = Instant::now();
        if now >= next_probe {
            let _ = socket.send_to(lan::DISCOVER, (probe, lan::PORT));
            if let Some(t) = store.selected.and_then(|id| store.known.get(&id)) {
                let _ = socket.send_to(lan::DISCOVER, (t.ip, lan::PORT));
            }
            next_probe = now + Duration::from_secs(2);
            seen.retain(|_, s| s.last.elapsed() < Duration::from_secs(8));
        }
        for _ in 0..16 {
            let Ok((n, peer)) = socket.recv_from(&mut buf) else {
                break;
            };
            if let Some((id, s)) = announcement(&buf[..n], peer)
                && (seen.len() < 24 || seen.contains_key(&id) || store.known.contains_key(&id))
            {
                seen.insert(id, s);
            }
        }
        let cmd = match rx.recv_timeout(Duration::from_millis(12)) {
            Ok(cmd) => Some(cmd),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => None,
        };
        if let Some(cmd) = cmd {
            let updated = match cmd {
                Command::Forget => {
                    let mut next = store.clone();
                    if let Some(id) = next.selected.take() {
                        next.known.remove(&id);
                    }
                    next.save(root).map(|_| next)
                }
                Command::Select(id) if store.known.contains_key(&id) => {
                    let mut next = store.clone();
                    next.selected = Some(id);
                    next.save(root).map(|_| next)
                }
                Command::Pair(id, code) if seen.contains_key(&id) => {
                    snapshot.state = State::Pairing;
                    *view.lock().unwrap() = Arc::new(snapshot.clone());
                    enroll(root, &store, id, &seen[&id], &code)
                }
                _ => Err(invalid()),
            };
            match updated {
                Ok(next) => {
                    let changed = store.selected != next.selected;
                    store = next;
                    snapshot.selected = store.selected;
                    if changed {
                        routes = None;
                        clear_profiles(root);
                        snapshot.revision += 1;
                    }
                    snapshot.state = if store.selected.is_some() {
                        State::Connecting
                    } else {
                        State::Idle
                    };
                    next_profile = Instant::now();
                }
                Err(_error) => {
                    #[cfg(test)]
                    eprintln!("test client: {_error:?}");
                    snapshot.state = State::Rejected;
                }
            }
        }
        if let Some(id) = store.selected
            && let Some(t) = store.known.get_mut(&id)
            && Instant::now() >= next_profile
        {
            let ip = seen.get(&id).map_or(t.ip, |s| s.ip);
            let result = (|| -> io::Result<()> {
                let profile = lan::connect(
                    (ip, lan::PORT).into(),
                    id,
                    Role::Profile,
                    Proof::Key(&t.key),
                )?
                .receive(4096)?;
                if !routes.as_ref().is_some_and(|r| {
                    r.id == id && r.ip == ip && r.key == t.key && r.profile == profile
                }) {
                    routes = Some(Routes::publish(root, ip, id, t.key, profile)?);
                    snapshot.revision += 1;
                    crate::log_message(4, "lan_profile=authenticated");
                }
                Ok(())
            })();
            if result.is_ok() {
                snapshot.state = State::Connected;
                if t.ip != ip {
                    t.ip = ip;
                    let _ = store.save(root);
                }
            } else {
                snapshot.state = State::Offline;
            }
            next_profile = Instant::now() + Duration::from_secs(if result.is_ok() { 5 } else { 2 });
        }
        snapshot.hosts.clear();
        for (&id, t) in &store.known {
            snapshot.hosts.push(Host {
                id,
                name: t.name.clone(),
                trusted: true,
            });
        }
        for (&id, t) in &seen {
            if !store.known.contains_key(&id) {
                snapshot.hosts.push(Host {
                    id,
                    name: t.name.clone(),
                    trusted: false,
                });
            }
        }
        let mut current = view.lock().unwrap();
        if **current != snapshot {
            *current = Arc::new(snapshot.clone());
        }
    }
    Ok(())
}
