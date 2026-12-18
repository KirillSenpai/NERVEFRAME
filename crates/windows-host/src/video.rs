// SPDX-License-Identifier: MIT OR Apache-2.0
//! Native DXGI capture and NVIDIA AV1/HEVC/H264 encoding through a separately supplied FFmpeg.
//! The wire ring preserves predictive-frame order. A lagging client waits for the next IDR.

use super::{AuthReader, AUTH_TIMEOUT, Options, Result, Shared, capture};
use openstreamxr_protocol::{MAX_PAYLOAD, StreamConfig, VideoCodec, VideoHeader,
    VIDEO_FLAG_CONFIG, VIDEO_FLAG_DISCONTINUITY, VIDEO_FLAG_KEYFRAME,
    VIDEO_MAX_HEIGHT, VIDEO_MAX_WIDTH, parse_token_hex, verify_video_auth};
use std::{
    collections::VecDeque,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    os::windows::{io::AsRawSocket, process::CommandExt},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Condvar, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}},
    thread,
    time::{Duration, Instant},
};

mod matroska;

const RING_CAPACITY: usize = 8;
const WRITE_DEADLINE: Duration = Duration::from_millis(250);

#[derive(Debug)]
struct EncodedFrame {
    sequence: u64,
    pts_us: u64,
    bytes: Vec<u8>,
    keyframe: bool,
    config: Vec<u8>,
}

struct VideoState {
    control: Arc<Shared>,
    capture_stopped: AtomicBool,
    ring: Mutex<VecDeque<Arc<EncodedFrame>>>,
    changed: Condvar,
    stderr: Mutex<VecDeque<String>>,
    width: u32,
    height: u32,
    fps: u32,
    codec: VideoCodec,
}

impl VideoState {
    fn stopping(&self) -> bool {
        self.capture_stopped.load(Ordering::Relaxed) || self.control.stopping()
    }
    fn publish(&self, frame: EncodedFrame) {
        self.control.captured.fetch_add(1, Ordering::Relaxed);
        let mut ring = self.ring.lock().unwrap();
        if ring.len() == RING_CAPACITY { ring.pop_front(); }
        ring.push_back(Arc::new(frame));
        self.changed.notify_all();
    }
}

fn report(control: &Shared, elapsed: Duration) {
    println!("video_frames encoded={} sent={} skipped={} elapsed_s={:.1}",
        control.captured.load(Ordering::Relaxed), control.sent.load(Ordering::Relaxed),
        control.skipped.load(Ordering::Relaxed), elapsed.as_secs_f64());
}

/// Dropping a failed startup or unwinding must not leave desktop capture running.
struct EncoderProcess(Child);
impl EncoderProcess {
    fn stop(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.0.try_wait()? { return Ok(status); }
        if let Err(error) = self.0.kill() {
            return self.0.try_wait()?.ok_or(error);
        }
        self.0.wait()
    }
}
impl Drop for EncoderProcess {
    fn drop(&mut self) { let _ = self.stop(); }
}

pub(super) fn run(options: &Options) -> Result<()> {
    let config_path = options.config.as_ref().ok_or_else(|| invalid("--config is required for streaming"))?;
    let config_bytes = fs::read(config_path)?;
    let config: StreamConfig = serde_json::from_slice(&config_bytes)?;
    config.validate()?;
    let token = parse_token_hex(&config.token_hex)?;
    let address = match options.bind { Some(address) => address, None => config.endpoint.parse()? };
    if !address.ip().is_loopback() { return Err(invalid("video preview only binds loopback; use the ADB tunnel").into()); }
    let (width, height) = capture::primary_dimensions()?;
    if width > VIDEO_MAX_WIDTH || height > VIDEO_MAX_HEIGHT || width % 2 != 0 || height % 2 != 0 {
        return Err(invalid("native monitor dimensions exceed video limits or are not even; no implicit crop or CPU scaling is applied").into());
    }
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    let video_port = listener.local_addr()?.port();
    let games = options.game_port.map(|port| super::game_service::Listener::bind(&config_bytes, port, video_port, options.control_port)).transpose()?;
    let control = options.control_port.map(|port| super::control::Worker::start(config_path, port, (width, height))).transpose()?;
    let start = Instant::now();
    let deadline = options.duration.map(|duration| start.checked_add(duration)
        .ok_or_else(|| invalid("duration is too large"))).transpose()?;
    let shared = Arc::new(Shared {
        latest: Mutex::new(None), changed: Condvar::new(), stop: AtomicBool::new(false),
        deadline, error: Mutex::new(None), captured: AtomicU64::new(0),
        sent: AtomicU64::new(0), skipped: AtomicU64::new(0),
    });
    let codec = match options.codec.as_str() {
        "av1" => VideoCodec::Av1,
        "hevc" => VideoCodec::Hevc,
        "h264" => VideoCodec::H264,
        _ => return Err(invalid("unsupported hardware codec").into()),
    };
    let ffmpeg = options.ffmpeg.as_ref().ok_or_else(|| invalid("Hardware video requires --ffmpeg"))?;
    let fps = options.fps.to_string();
    let bitrate = options.bitrate.to_string();
    let vbv = (options.bitrate / 20).max(100_000).to_string();
    let gop = options.fps.min(60).to_string();
    // ddagrab produces D3D11 GPU frames. NVENC consumes that surface;
    // neither hwdownload, GDI capture nor a software encoder is in this graph.
    let input = format!("ddagrab=framerate={}:draw_mouse=1:output_idx=0:output_fmt=bgra", options.fps);
    let encoder_name=match codec{VideoCodec::Av1=>"av1_nvenc",VideoCodec::Hevc=>"hevc_nvenc",VideoCodec::H264=>"h264_nvenc"};
    let mut arguments:Vec<String>=["-hide_banner", "-nostdin", "-loglevel", "warning", "-f", "lavfi", "-i", &input,
            "-an", "-c:v", encoder_name, "-preset", "p4", "-tune", "ull", "-rc", "cbr",
            "-b:v", &bitrate, "-maxrate", &bitrate, "-bufsize", &vbv, "-g", &gop,
            "-bf", "0", "-rc-lookahead", "0", "-zerolatency", "1", "-delay", "0",
            "-fps_mode", "cfr", "-r", &fps].into_iter().map(str::to_owned).collect();
    if codec==VideoCodec::Av1 {
        arguments.extend(["-cluster_time_limit","1","-cluster_size_limit","1","-live","1","-write_crc32","0","-flush_packets","1","-f","matroska","pipe:1"].map(str::to_owned));
    }else{
        arguments.extend(["-aud","1","-f",if codec==VideoCodec::Hevc{"hevc"}else{"h264"},"pipe:1"].map(str::to_owned));
    }
    let _games = games.map(|listener| {
        let game_shared = Arc::clone(&shared);
        listener.start(move || game_shared.stopping())
    }).transpose()?;
    let _lan = options.lan_dir.as_ref().map(|directory| {
        super::lan::Gateway::start(directory, &config_bytes, [Some(video_port), options.control_port, options.game_port])
    }).transpose()?;
    println!("host listening {} transport={codec:?}/TCP version=2 scope=loopback", listener.local_addr()?);
    println!("video capture=DXGI/ddagrab encoder={encoder_name} output={}x{} fps={} bitrate={} gop={} bframes=0 ring={RING_CAPACITY} lifecycle=receiver",
        width, height, options.fps, options.bitrate, options.fps.min(60));
    let mut next_report = Instant::now() + Duration::from_secs(2);
    while !shared.stopping() {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let result = with_video_receiver(&mut stream, &token, &shared, |stream| {
                    let state = Arc::new(VideoState {
                        control: Arc::clone(&shared), capture_stopped: AtomicBool::new(false),
                        ring: Mutex::new(VecDeque::with_capacity(RING_CAPACITY)),
                        changed: Condvar::new(), stderr: Mutex::new(VecDeque::new()),
                        width, height, fps: options.fps, codec,
                    });
                    capture_receiver(stream, &state, ffmpeg, &arguments, start)
                });
                let _ = stream.shutdown(Shutdown::Both);
                result?;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                *shared.error.lock().unwrap() = Some(format!("accept failed: {error}"));
                break;
            }
        }
        if Instant::now() >= next_report {
            report(&shared, start.elapsed());
            next_report = Instant::now() + Duration::from_secs(2);
        }
    }
    shared.stop.store(true, Ordering::Relaxed);
    report(&shared, start.elapsed());
    println!("video host stopped");
    if let Some(control) = control { control.finish()?; }
    if let Some(error) = shared.error.lock().unwrap().take() {
        return Err(io::Error::other(error).into());
    }
    Ok(())
}

fn with_video_receiver(
    stream: &mut TcpStream, token: &[u8; 32], shared: &Shared,
    capture: impl FnOnce(&mut TcpStream) -> Result<()>,
) -> Result<()> {
    // Windows accepted sockets inherit nonblocking mode. Bound the entire auth
    // before allocating a capture ring or opening the hardware encoder.
    let auth = (|| -> io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        verify_video_auth(&mut AuthReader { stream, shared, deadline: Instant::now() + AUTH_TIMEOUT }, token)?;
        stream.set_nonblocking(true)
    })();
    match auth {
        Ok(()) if !shared.stopping() => {
            println!("video client authenticated awaiting=IDR");
            capture(stream)
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!("video authentication rejected");
            Ok(())
        }
        Err(error) if !shared.stopping() => {
            eprintln!("video client disconnected: {error}");
            Ok(())
        }
        _ => Ok(()),
    }
}

fn capture_receiver(
    stream: &mut TcpStream, state: &Arc<VideoState>, ffmpeg: &Path,
    arguments: &[String], start: Instant,
) -> Result<()> {
    let mut encoder = EncoderProcess(Command::new(ffmpeg)
        .args(arguments)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .creation_flags(0x0800_0000).spawn()?);
    println!("video_encoder=started");
    let stdout = encoder.0.stdout.take().ok_or_else(|| io::Error::other("FFmpeg stdout is unavailable"))?;
    let stderr = encoder.0.stderr.take().ok_or_else(|| io::Error::other("FFmpeg stderr is unavailable"))?;
    let error_state = Arc::clone(state);
    let stderr_reader = thread::Builder::new().name("nvenc-stderr".into()).spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
            let clipped: String = line.chars().take(2048).collect();
            eprintln!("ffmpeg: {clipped}");
            let mut errors = error_state.stderr.lock().unwrap();
            if errors.len() == 24 { errors.pop_front(); }
            errors.push_back(clipped);
        }
    })?;
    let producer_state = Arc::clone(state);
    let producer = thread::Builder::new().name("nvenc-bitstream".into()).spawn(move || {
        if let Err(error) = produce(stdout, &producer_state) {
            if !producer_state.stopping() {
                *producer_state.control.error.lock().unwrap() = Some(error.to_string());
                producer_state.control.stop.store(true, Ordering::Relaxed);
                producer_state.changed.notify_all();
            }
        }
    });
    if producer.is_ok() && let Err(error) = serve_client(stream, state, start)
        && !state.stopping()
    {
        eprintln!("video client disconnected: {error}");
    }
    // Disconnects end only the current capture. Stop the child before joining
    // the pipe readers, and start the next receiver with a fresh codec state.
    state.capture_stopped.store(true, Ordering::Relaxed);
    state.changed.notify_all();
    let status = encoder.stop()?;
    let stderr_result = stderr_reader.join();
    producer?.join().map_err(|_| io::Error::other("NVENC bitstream reader panicked"))?;
    stderr_result.map_err(|_| io::Error::other("NVENC stderr reader panicked"))?;
    println!("video_encoder=stopped exit={status}");
    if let Some(error) = state.control.error.lock().unwrap().take() {
        return Err(io::Error::other(format!("{error}; FFmpeg diagnostics: {}", state.stderr.lock().unwrap().iter().cloned().collect::<Vec<_>>().join(" | "))).into());
    }
    Ok(())
}

fn produce(mut source: impl Read, state: &VideoState) -> io::Result<()> {
    if state.codec==VideoCodec::Av1{return produce_av1(source,state);}
    let flavor=if state.codec==VideoCodec::Hevc{NalFlavor::Hevc}else{NalFlavor::H264};
    let mut parser = AnnexBParser{flavor,..Default::default()};
    let mut assembler = AccessUnitAssembler{flavor,..Default::default()};
    let mut chunk = [0_u8; 64 * 1024];
    let mut sequence = 0_u64;
    while !state.stopping() {
        let count = source.read(&mut chunk)?;
        if count == 0 { break; }
        for nal in parser.push(&chunk[..count])? {
            if let Some(unit) = assembler.push(nal)? { publish(unit, &mut sequence, state)?; }
        }
    }
    for nal in parser.finish()? {
        if let Some(unit) = assembler.push(nal)? { publish(unit, &mut sequence, state)?; }
    }
    if let Some(unit) = assembler.finish()? { publish(unit, &mut sequence, state)?; }
    if !state.stopping() { return Err(io::Error::other("GPU encoder stream ended unexpectedly; hardware encoding is required")); }
    Ok(())
}

fn publish(unit: AccessUnit, sequence: &mut u64, state: &VideoState) -> io::Result<()> {
    *sequence = sequence.checked_add(1).ok_or_else(|| invalid("video sequence overflow"))?;
    let pts_us = (*sequence - 1).checked_mul(1_000_000).ok_or_else(|| invalid("video PTS overflow"))? / u64::from(state.fps);
    if unit.keyframe && unit.config.is_empty() { return Err(invalid("keyframe has no cached codec configuration")); }
    if *sequence < 4 || unit.keyframe {
        println!("video_encoded sequence={} bytes={} idr={} config_bytes={} pts_us={pts_us}", *sequence, unit.bytes.len(), unit.keyframe, unit.config.len());
    }
    state.publish(EncodedFrame { sequence:*sequence, pts_us, bytes:unit.bytes, keyframe:unit.keyframe, config:unit.config });
    Ok(())
}

#[derive(Default)]
struct ClientCursor { last: u64, need_keyframe: bool, initialized: bool }

impl ClientCursor {
    fn next(&mut self, ring: &VecDeque<Arc<EncodedFrame>>) -> Option<(Arc<EncodedFrame>, bool)> {
        let first = ring.front()?;
        if !self.initialized {
            self.initialized = true;
            self.need_keyframe = true;
            self.last = first.sequence.saturating_sub(1);
        }
        if first.sequence > self.last.saturating_add(1) { self.need_keyframe = true; }
        let chosen = ring.iter().find(|frame| frame.sequence > self.last && (!self.need_keyframe || frame.keyframe));
        if let Some(frame) = chosen { return Some((Arc::clone(frame), self.need_keyframe)); }
        if self.need_keyframe { self.last = ring.back().unwrap().sequence; }
        None
    }
}

fn serve_client(stream: &mut TcpStream, state: &VideoState, start: Instant) -> io::Result<()> {
    let mut cursor = ClientCursor::default();
    let mut packet_sequence = 0_u64;
    let mut next_report = Instant::now() + Duration::from_secs(2);
    while !state.stopping() {
        let candidate = {
            let mut ring = state.ring.lock().unwrap();
            loop {
                if state.stopping() { return Ok(()); }
                if let Some(frame) = cursor.next(&ring) { break frame; }
                let (next, wait) = state.changed.wait_timeout(ring, Duration::from_millis(100)).unwrap();
                ring = next;
                // Observe disconnects during initial encoder startup or stalls,
                // when no outgoing packet is available to expose a dead peer.
                if wait.timed_out() {
                    match stream.peek(&mut [0]) {
                        Ok(0) => return Ok(()),
                        Ok(_) => {}
                        Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        };
        let (frame, discontinuity) = candidate;
        if discontinuity {
            if frame.config.is_empty() { cursor.last=frame.sequence; continue; }
            packet_sequence += 1;
            send_packet(stream, state, packet_sequence, &frame, &frame.config,
                VIDEO_FLAG_CONFIG | VIDEO_FLAG_DISCONTINUITY)?;
            println!("video_resync au={} pts_us={} config_bytes={}", frame.sequence, frame.pts_us, frame.config.len());
        }
        packet_sequence += 1;
        send_packet(stream, state, packet_sequence, &frame, &frame.bytes,
            if frame.keyframe { VIDEO_FLAG_KEYFRAME } else { 0 })?;
        if cursor.last != 0 && frame.sequence > cursor.last+1 {
            state.control.skipped.fetch_add(frame.sequence-cursor.last-1, Ordering::Relaxed);
        }
        cursor.last=frame.sequence;
        cursor.need_keyframe=false;
        state.control.sent.fetch_add(1,Ordering::Relaxed);
        if Instant::now() >= next_report {
            report(&state.control, start.elapsed());
            next_report=Instant::now()+Duration::from_secs(2);
        }
    }
    Ok(())
}

fn send_packet(stream: &mut TcpStream, state: &VideoState, sequence:u64, frame:&EncodedFrame,
               payload:&[u8], flags:u8) -> io::Result<()> {
    let header = VideoHeader { payload_len:payload.len().try_into().map_err(|_|invalid("video payload too large"))?,
        width:state.width, height:state.height, sequence, pts_us:frame.pts_us,
        duration_us:1_000_000/state.fps, codec:state.codec, flags };
    let deadline=Instant::now()+WRITE_DEADLINE;
    let mut writer=FrameWriter { stream,state,deadline };
    header.write_to(&mut writer)?;
    writer.write_all(payload)
}

struct FrameWriter<'a> { stream:&'a mut TcpStream, state:&'a VideoState, deadline:Instant }
impl Write for FrameWriter<'_> {
    fn write(&mut self, data:&[u8]) -> io::Result<usize> {
        if data.is_empty() { return Ok(0); }
        loop {
            self.remaining()?;
            match self.stream.write(&data[..data.len().min(64*1024)]) {
                Ok(count) => return Ok(count),
                Err(error) if error.kind()==io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind()==io::ErrorKind::WouldBlock => {
                    // A full TCP buffer is transient backpressure, not a broken
                    // predictive chain. Wait without extending this packet's
                    // original deadline or blocking shutdown indefinitely.
                    wait_writable(self.stream, self.remaining()?.min(Duration::from_millis(100)))?;
                }
                Err(error) => return Err(error),
            }
        }
    }
    fn flush(&mut self)->io::Result<()>{self.stream.flush()}
}

impl FrameWriter<'_> {
    fn remaining(&self)->io::Result<Duration> {
        if self.state.stopping() { return Err(io::Error::new(io::ErrorKind::ConnectionAborted,"video host stopped")); }
        self.deadline.checked_duration_since(Instant::now()).filter(|v|!v.is_zero())
            .ok_or_else(||io::Error::new(io::ErrorKind::TimedOut,"video frame write deadline expired; reconnect requires codec config and a keyframe"))
    }
}

#[repr(C)]
struct PollFd { socket:usize, events:i16, returned:i16 }
#[link(name="ws2_32")]
unsafe extern "system" {
    fn WSAPoll(descriptors:*mut PollFd, count:u32, timeout_ms:i32)->i32;
    fn WSAGetLastError()->i32;
}

fn wait_writable(stream:&TcpStream, timeout:Duration)->io::Result<()> {
    // POLLWRNORM: https://learn.microsoft.com/windows/win32/api/winsock2/nf-winsock2-wsapoll
    // Nonblocking send + readiness avoids reusing a socket after SO_SNDTIMEO,
    // whose state Winsock documents as indeterminate after a blocking timeout.
    let mut descriptor=PollFd { socket:stream.as_raw_socket() as usize, events:0x0010, returned:0 };
    let millis=timeout.as_millis().max(1).min(i32::MAX as u128) as i32;
    // SAFETY: descriptor is a live WSAPOLLFD-compatible structure for one socket.
    // TcpStream owns its socket throughout this synchronous call.
    let result=unsafe { WSAPoll(&mut descriptor,1,millis) };
    if result<0 {
        // SAFETY: WSAGetLastError has no preconditions and is called immediately.
        let error=io::Error::from_raw_os_error(unsafe { WSAGetLastError() });
        if error.kind()!=io::ErrorKind::Interrupted { return Err(error); }
    }
    // Timeout or a readiness race is rechecked against the absolute deadline.
    // A peer close/error is surfaced by the following send, with its real code.
    Ok(())
}

#[derive(Debug)]
struct Nal { bytes:Vec<u8>, kind:u8 }

#[derive(Clone,Copy,Default)]
enum NalFlavor{#[default] H264,Hevc}

#[derive(Default)]
struct AnnexBParser { buffer:Vec<u8>, scan:usize, start:Option<(usize,usize)>,flavor:NalFlavor }
impl AnnexBParser {
    fn push(&mut self, bytes:&[u8]) -> io::Result<Vec<Nal>> {
        if self.buffer.len()+bytes.len()>MAX_PAYLOAD+64*1024 { return Err(invalid("H264 NAL exceeds protocol bounds")); }
        self.buffer.extend_from_slice(bytes);
        let mut output=Vec::new();
        while let Some((position,prefix))=find_start_code(&self.buffer,self.scan) {
            if let Some((previous,previous_prefix))=self.start {
                if position>previous+previous_prefix { output.push(nal_for(self.buffer[previous..position].to_vec(),previous_prefix,self.flavor)?); }
            } else if self.buffer[..position].iter().any(|byte|*byte!=0) { return Err(invalid("H264 stream is not Annex B")); }
            self.start=Some((position,prefix));
            self.scan=position+prefix;
        }
        if let Some((start,prefix))=self.start {
            if start>0 { self.buffer.drain(..start); self.start=Some((0,prefix)); }
            self.scan=self.buffer.len().saturating_sub(3).max(prefix);
        } else { self.scan=self.buffer.len().saturating_sub(3); }
        Ok(output)
    }
    fn finish(&mut self)->io::Result<Vec<Nal>> {
        let result=if let Some((start,prefix))=self.start {
            if self.buffer.len()>start+prefix { vec![nal_for(self.buffer[start..].to_vec(),prefix,self.flavor)?] } else { Vec::new() }
        } else if self.buffer.iter().any(|byte|*byte!=0) {return Err(invalid("missing Annex B start code"));}else{Vec::new()};
        self.buffer.clear();self.start=None;self.scan=0;Ok(result)
    }
}
fn find_start_code(data:&[u8],mut at:usize)->Option<(usize,usize)>{
    while at+3<=data.len(){
        if data[at..at+3]==[0,0,1]{return Some((at,3));}
        if at+4<=data.len() && data[at..at+4]==[0,0,0,1]{return Some((at,4));}
        at+=1;
    }None
}
#[cfg(test)]
fn nal(bytes:Vec<u8>,prefix:usize)->io::Result<Nal>{
    nal_for(bytes,prefix,NalFlavor::H264)
}
fn nal_for(bytes:Vec<u8>,prefix:usize,flavor:NalFlavor)->io::Result<Nal>{
    let first=*bytes.get(prefix).ok_or_else(||invalid("empty H264 NAL"))?;
    let kind=match flavor {
        NalFlavor::H264=>{if first&0x80!=0||first&0x1f==0{return Err(invalid("invalid H264 NAL header"));}first&0x1f},
        NalFlavor::Hevc=>{if first&0x80!=0||bytes.get(prefix+1).is_none_or(|b|b&7==0){return Err(invalid("invalid HEVC NAL header"));}(first>>1)&0x3f},
    };
    Ok(Nal {kind,bytes})
}

struct AccessUnit { bytes:Vec<u8>,keyframe:bool,config:Vec<u8> }
#[derive(Default)]
struct AccessUnitAssembler {current:Vec<u8>,has_vcl:bool,keyframe:bool,aud_seen:bool,vps:Vec<u8>,sps:Vec<u8>,pps:Vec<u8>,flavor:NalFlavor}
impl AccessUnitAssembler {
    fn push(&mut self,nal:Nal)->io::Result<Option<AccessUnit>>{
        let (aud,vcl,key,sps,pps,vps)=match self.flavor {
            NalFlavor::H264=>(nal.kind==9,(1..=5).contains(&nal.kind),nal.kind==5,nal.kind==7,nal.kind==8,false),
            NalFlavor::Hevc=>(nal.kind==35,nal.kind<=31,(16..=23).contains(&nal.kind),nal.kind==33,nal.kind==34,nal.kind==32),
        };
        let finished=if aud && self.has_vcl {self.take()}else{None};
        if aud {self.aud_seen=true;}
        if vcl {
            if !self.aud_seen{return Err(invalid("H264 encoder omitted access-unit delimiters"));}
            self.has_vcl=true;
        }
        if key{self.keyframe=true;}
        if sps||pps||vps{if nal.bytes.len()>64*1024{return Err(invalid("parameter set exceeds bounds"));}}
        if sps{self.sps=nal.bytes.clone();}if pps{self.pps=nal.bytes.clone();}if vps{self.vps=nal.bytes.clone();}
        if self.current.len()+nal.bytes.len()>MAX_PAYLOAD{return Err(invalid("H264 access unit exceeds protocol bounds"));}
        self.current.extend_from_slice(&nal.bytes);
        Ok(finished)
    }
    fn take(&mut self)->Option<AccessUnit>{
        if !self.has_vcl{return None;}
        let mut config=Vec::new();
        if !self.sps.is_empty()&&!self.pps.is_empty() && (matches!(self.flavor,NalFlavor::H264)||!self.vps.is_empty()){
            config.extend_from_slice(&self.vps);config.extend_from_slice(&self.sps);config.extend_from_slice(&self.pps);
        }
        let unit=AccessUnit {bytes:std::mem::take(&mut self.current),keyframe:self.keyframe,config};
        self.has_vcl=false;self.keyframe=false;Some(unit)
    }
    fn finish(&mut self)->io::Result<Option<AccessUnit>>{Ok(self.take())}
}
fn invalid(message:&'static str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,message)}

fn produce_av1(source:impl Read,state:&VideoState)->io::Result<()>{
    let mut demux=matroska::Av1Demuxer::new(source);
    let mut sequence=0_u64;
    while !state.stopping(){
        let Some(packet)=demux.next_packet()? else{break};
        if packet.width!=state.width||packet.height!=state.height{return Err(invalid("Matroska video dimensions differ from native monitor dimensions"));}
        publish(AccessUnit{bytes:packet.bytes,keyframe:packet.keyframe,config:packet.config},&mut sequence,state)?;
    }
    if !state.stopping(){return Err(io::Error::other("AV1 GPU encoder stream ended unexpectedly; no software fallback is used"));}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openstreamxr_protocol::write_video_auth;

    fn video_state()->VideoState {
        VideoState {
            control:Arc::new(Shared { latest:Mutex::new(None), changed:Condvar::new(), stop:AtomicBool::new(false),
                deadline:None, error:Mutex::new(None), captured:AtomicU64::new(0), sent:AtomicU64::new(0), skipped:AtomicU64::new(0) }),
            capture_stopped:AtomicBool::new(false),
            ring:Mutex::new(VecDeque::new()), changed:Condvar::new(), stderr:Mutex::new(VecDeque::new()),
            width:3440, height:1440, fps:60, codec:VideoCodec::Av1,
        }
    }
    fn video_connection()->(TcpStream,TcpStream) {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let client=TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server,_)=listener.accept().unwrap();
        server.set_nonblocking(true).unwrap();
        server.set_nodelay(true).unwrap();
        // Make a genuine full send buffer deterministic without enormous data.
        unsafe extern "system" { fn setsockopt(socket:usize,level:i32,option:i32,value:*const u8,len:i32)->i32; }
        let bytes=8192_i32.to_ne_bytes();
        // SAFETY: SOL_SOCKET/SO_SNDBUF expects a live pointer to a four-byte int.
        assert_eq!(unsafe { setsockopt(server.as_raw_socket() as usize,0xffff,0x1001,bytes.as_ptr(),4) },0);
        (server,client)
    }
    #[test]
    fn only_authenticated_video_receiver_opens_capture() {
        let state = video_state();
        let mut captures = 0;
        for (credential, expected) in [([8; 32], 0), ([7; 32], 1)] {
            let (mut server, mut client) = video_connection();
            write_video_auth(&mut client, &credential).unwrap();
            with_video_receiver(&mut server, &[7; 32], &state.control, |_| {
                captures += 1;
                Ok(())
            }).unwrap();
            assert_eq!(captures, expected);
        }
    }
    #[test]
    fn receiver_disconnect_without_a_frame_ends_capture_only() {
        let state = video_state();
        let (mut server, client) = video_connection();
        client.shutdown(Shutdown::Both).unwrap();
        let start = Instant::now();
        serve_client(&mut server, &state, start).unwrap();
        assert!(start.elapsed() < Duration::from_millis(600));
        assert!(!state.control.stopping());
    }
    #[test]
    fn temporary_tcp_backpressure_preserves_every_byte() {
        let (mut server,mut client)=video_connection();
        let reader=thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut received=vec![0;MAX_PAYLOAD];
            client.read_exact(&mut received).unwrap();
            assert!(received.iter().all(|byte|*byte==0x5a));
        });
        let state=video_state();
        let start=Instant::now();
        FrameWriter { stream:&mut server,state:&state,deadline:start+Duration::from_secs(2) }
            .write_all(&vec![0x5a;MAX_PAYLOAD]).unwrap();
        assert!(start.elapsed()>=Duration::from_millis(100),"test must encounter a real receiver stall");
        reader.join().unwrap();
    }
    #[test]
    fn stalled_tcp_receiver_hits_the_absolute_frame_deadline() {
        let (mut server,_client)=video_connection();
        let state=video_state();
        let start=Instant::now();
        let error=FrameWriter { stream:&mut server,state:&state,deadline:start+WRITE_DEADLINE }
            .write_all(&vec![0x5a;MAX_PAYLOAD]).unwrap_err();
        assert_eq!(error.kind(),io::ErrorKind::TimedOut);
        assert!(start.elapsed()>=WRITE_DEADLINE,"WouldBlock must not disconnect prematurely");
        assert!(start.elapsed()<Duration::from_secs(1),"backpressure exceeded the packet deadline");
    }
    #[test]
    fn host_stop_interrupts_a_backpressured_video_write() {
        let (mut server,_client)=video_connection();
        let state=Arc::new(video_state());
        let writer_state=Arc::clone(&state);
        let writer=thread::spawn(move || FrameWriter { stream:&mut server,state:&writer_state,
            deadline:Instant::now()+Duration::from_secs(5) }.write_all(&vec![0x5a;MAX_PAYLOAD]));
        thread::sleep(Duration::from_millis(75));
        let stopped_at=Instant::now();
        state.control.stop.store(true,Ordering::Relaxed);
        assert_eq!(writer.join().unwrap().unwrap_err().kind(),io::ErrorKind::ConnectionAborted);
        assert!(stopped_at.elapsed()<Duration::from_millis(500),"video send ignored host shutdown");
    }
    fn stream()->Vec<u8>{vec![0,0,0,1,0x09,0xf0,0,0,1,0x67,0x11,0,0,0,1,0x68,0x22,
        0,0,1,0x65,0x33,0,0,0,1,0x09,0xf0,0,0,1,0x41,0x44]}
    #[test]
    fn split_start_codes_and_access_units_are_preserved(){
        let bytes=stream();
        for chunk_size in 1..=9{
            let mut parser=AnnexBParser::default();let mut assembler=AccessUnitAssembler::default();let mut frames=Vec::new();
            for chunk in bytes.chunks(chunk_size){for n in parser.push(chunk).unwrap(){if let Some(f)=assembler.push(n).unwrap(){frames.push(f);}}}
            for n in parser.finish().unwrap(){if let Some(f)=assembler.push(n).unwrap(){frames.push(f);}}
            frames.extend(assembler.finish().unwrap());
            assert_eq!(frames.len(),2,"chunk size {chunk_size}");
            assert!(frames[0].keyframe);assert!(!frames[1].keyframe);
            assert!(!frames[0].config.is_empty());
            assert_eq!([frames[0].bytes.as_slice(),frames[1].bytes.as_slice()].concat(),bytes);
        }
    }
    #[test]
    fn missing_delimiter_and_oversized_access_units_are_rejected(){
        let mut assembler=AccessUnitAssembler::default();
        assert!(assembler.push(nal(vec![0,0,1,0x65,42],3).unwrap()).is_err());
        let mut parser=AnnexBParser::default();
        assert!(parser.push(&vec![0;MAX_PAYLOAD+64*1024+1]).is_err());
    }
    fn frame(sequence:u64,keyframe:bool)->Arc<EncodedFrame>{Arc::new(EncodedFrame{sequence,pts_us:sequence*16666,bytes:vec![1],keyframe,config:vec![2]})}
    #[test]
    fn new_clients_and_ring_gaps_wait_for_idr_then_preserve_p_chain(){
        let mut ring=VecDeque::from([frame(10,false),frame(11,false)]);let mut cursor=ClientCursor::default();
        assert!(cursor.next(&ring).is_none());
        ring.push_back(frame(12,true));let (first,reset)=cursor.next(&ring).unwrap();
        assert_eq!(first.sequence,12);assert!(reset);cursor.last=12;cursor.need_keyframe=false;
        ring.push_back(frame(13,false));let (next,reset)=cursor.next(&ring).unwrap();assert_eq!(next.sequence,13);assert!(!reset);
        cursor.last=13;ring=VecDeque::from([frame(20,false),frame(21,false)]);
        assert!(cursor.next(&ring).is_none());assert!(cursor.need_keyframe);
        ring.push_back(frame(22,true));assert_eq!(cursor.next(&ring).unwrap().0.sequence,22);
    }
}
