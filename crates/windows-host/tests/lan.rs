// SPDX-License-Identifier: MIT OR Apache-2.0
//! Run both production network implementations with isolated loopback sockets.
//! No desktop capture, device, control injection or game launcher is used.
#[path = "../src/lan.rs"]
mod host;
#[path = "../../../src/lan.rs"]
mod quest;
use openstreamxr_protocol::lan::{self, Proof, Role};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
fn log_message(_: i32, _: &str) {}
#[track_caller]
fn wait(mut test: impl FnMut() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "deadline exceeded"
        );
        thread::sleep(Duration::from_millis(16));
    }
}
fn service() -> TcpListener {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}
fn tunnel(listener: &TcpListener, config: &Value, name: &str) -> (TcpStream, TcpStream) {
    let local = TcpStream::connect(config[name].as_str().unwrap()).unwrap();
    local
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut accepted = None;
    wait(|| {
        accepted = listener.accept().ok();
        accepted.is_some()
    });
    let remote = accepted.unwrap().0;
    remote.set_nonblocking(false).unwrap();
    remote
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    (local, remote)
}
fn disconnected(socket: &mut TcpStream) -> bool {
    match socket.read(&mut [0; 1]) {
        Ok(0) => true,
        Err(e) => matches!(
            e.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
        ),
        _ => false,
    }
}
#[test]
fn discovery_pairing_real_channels_reconnect_and_revocation() {
    let root = std::env::temp_dir().join(format!(
        "nf-test-{}",
        lan::hex(&lan::random_key().unwrap()[..8])
    ));
    let client = root.join("quest");
    fs::create_dir_all(&client).unwrap();
    fs::write(
        root.join("host.json"),
        json!({"id":"000000000000002a","ip":"127.0.0.1","prefix":8,"computer":"Lab"}).to_string(),
    )
    .unwrap();
    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let gate = |serial: &str, until: u64| {
        fs::write(
            root.join("gate.json"),
            json!({"serial":serial,"until":until,"code":"00000420"}).to_string(),
        )
        .unwrap()
    };
    let video = service();
    let controls = service();
    let games = service();
    let ports = [&video, &controls, &games].map(|s| Some(s.local_addr().unwrap().port()));
    let mut profile = json!({"codec":"av1","frameRate":60,"endpoint":"invalid","tokenHex":"aa".repeat(32),
       "controlEndpoint":"invalid","controlTokenHex":"bb".repeat(32),"gameEndpoint":"invalid",
       "gameTokenHex":"cc".repeat(32),"gameReadyTokenHex":"dd".repeat(32)});
    let server = host::Gateway::start(&root, profile.to_string().as_bytes(), ports).unwrap();
    let app = quest::Client::start(Some(client.clone()));
    wait(|| {
        app.snapshot()
            .hosts
            .iter()
            .any(|h| h.name == "Lab" && h.id == 42 && !h.trusted)
    });
    let authorize = |code: &str| {
        lan::connect(
            (Ipv4Addr::LOCALHOST, lan::PORT).into(),
            42,
            Role::Enroll,
            Proof::Code(code),
        )
    };
    assert!(authorize("00000420").is_err());
    gate("expired", expiry - 1);
    assert!(authorize("00000420").is_err());
    gate("first", expiry + 115);
    app.pair(42, "01234567");
    wait(|| app.snapshot().state == quest::State::Rejected);
    assert!(!root.join("trusted.key").exists());
    for _ in 0..4 {
        assert!(authorize("11234567").is_err());
    }
    assert!(authorize("00000420").is_err(), "sixth attempt");
    gate("second", expiry + 115);
    app.pair(42, "00000420");
    wait(|| {
        assert_ne!(app.snapshot().state, quest::State::Offline);
        app.snapshot().state == quest::State::Connected
    });
    assert!(!root.join("gate.json").exists());
    assert!(authorize("00000420").is_err(), "single use");
    assert!(
        lan::connect(
            (Ipv4Addr::LOCALHOST, lan::PORT).into(),
            42,
            Role::Profile,
            Proof::Key(&[0; 32])
        )
        .is_err()
    );
    let read_config = |path: std::path::PathBuf| {
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()
    };
    let config = read_config(app.config_path().unwrap());
    assert!(config.get("gameReadyTokenHex").is_none());
    assert_eq!(
        read_config(client.join("lan-game.json"))["gameTokenHex"],
        "dd".repeat(32)
    );
    assert_eq!(config["gameTokenHex"], "cc".repeat(32));
    assert!(
        config["endpoint"]
            .as_str()
            .unwrap()
            .starts_with("127.0.0.1:")
    );
    let (mut viewer, mut source) = tunnel(&video, &config, "endpoint");
    let (mut input, mut sink) = tunnel(&controls, &config, "controlEndpoint");
    let (mut rpc, mut game) = tunnel(&games, &config, "gameEndpoint");
    let picture = (0..131139_u32).map(|i| (i % 241) as u8).collect::<Vec<_>>();
    source.write_all(&picture).unwrap();
    input.write_all(b"cursor").unwrap();
    let mut data = [0; 6];
    sink.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"cursor");
    sink.write_all(b"reply!").unwrap();
    input.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"reply!");
    rpc.write_all(b"select").unwrap();
    game.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"select");
    game.write_all(b"queued").unwrap();
    drop(game);
    rpc.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"queued");
    let mut out = vec![0; picture.len()];
    viewer.read_exact(&mut out).unwrap();
    assert!(out == picture);
    wait(|| root.join("connected").exists());
    drop(server);
    assert!(disconnected(&mut source));
    assert!(disconnected(&mut sink));
    profile["codec"] = json!("hevc");
    let revision = app.snapshot().revision;
    let server = host::Gateway::start(&root, profile.to_string().as_bytes(), ports).unwrap();
    wait(|| app.snapshot().revision > revision);
    assert_eq!(read_config(app.config_path().unwrap())["codec"], "hevc");
    drop(app);
    assert!(!client.join("lan-desktop.json").exists());
    let app = quest::Client::start(Some(client.clone()));
    wait(|| app.snapshot().state == quest::State::Connected);
    assert!(app.snapshot().hosts.iter().any(|h| h.id == 42 && h.trusted));
    app.select(42);
    let config = read_config(app.config_path().unwrap());
    let (mut viewer, _source) = tunnel(&video, &config, "endpoint");
    wait(|| root.join("connected").exists());
    let (mut input, mut sink) = tunnel(&controls, &config, "controlEndpoint");
    let (mut rpc, mut game) = tunnel(&games, &config, "gameEndpoint");
    fs::remove_file(root.join("trusted.key")).unwrap();
    assert!(disconnected(&mut input));
    assert!(disconnected(&mut sink));
    assert!(disconnected(&mut rpc));
    assert!(disconnected(&mut game));
    assert!(disconnected(&mut viewer));
    wait(|| !root.join("connected").exists());
    wait(|| app.snapshot().state == quest::State::Offline);
    app.forget();
    wait(|| app.snapshot().selected.is_none());
    assert_eq!(
        app.config_path().unwrap(),
        client.join("desktop-session.json")
    );
    assert!(!client.join("lan-game.json").exists());
    drop(app);
    drop(server);
    fs::remove_dir_all(root).unwrap();
}
