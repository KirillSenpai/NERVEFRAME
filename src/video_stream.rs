// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hardware AV1/HEVC/AVC -> Android SurfaceTexture -> external GLES texture.
//! Network and codec work stay off the XR thread; decoded pixels never enter Rust memory.

use android_activity::AndroidApp;
use anyhow::{Context, Result, bail, ensure};
use glam::Mat4;
use glow::HasContext;
use jni::{JavaVM, objects::{GlobalRef, JFloatArray, JObjectArray, JString, JValue}};
use openstreamxr_protocol::{VideoCodec, VideoHeader, VIDEO_HEADER_LEN, VIDEO_FLAG_CONFIG,
    VIDEO_FLAG_DISCONTINUITY, VIDEO_FLAG_KEYFRAME, StreamConfig, parse_token_hex, write_video_auth};
use std::{ffi::{CStr, CString, c_char, c_void}, fs, io::{self, Read}, net::{Shutdown, SocketAddr, TcpStream},
    path::{Path, PathBuf}, ptr, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}},
    thread::{self, JoinHandle}, time::{Duration, Instant}};

const EXTERNAL_OES: u32 = 0x8D65;
const RETRY: Duration = Duration::from_millis(2);
const MAX_CONFIG: u64 = 4096;
const LIVE_AGE: Duration = Duration::from_secs(2);

fn log(message: &str) { super::log_message(4, message); }

pub fn configured_video(path: &Path) -> Option<VideoCodec> {
    let result = (|| -> Result<Option<VideoCodec>> {
        let file = fs::File::open(path)?;
        ensure!(file.metadata()?.len() <= MAX_CONFIG, "configuration too large");
        let mut bytes = Vec::new();
        file.take(MAX_CONFIG + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_CONFIG, "configuration too large");
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        Ok(match value.get("codec").and_then(|v| v.as_str()) {
            Some("av1") => Some(VideoCodec::Av1),
            Some("hevc") => Some(VideoCodec::Hevc),
            Some("h264") => Some(VideoCodec::H264),
            _ => None,
        })
    })();
    result.unwrap_or(None)
}

fn codec_mime(codec: VideoCodec) -> &'static CStr {
    match codec { VideoCodec::Av1 => c"video/av01", VideoCodec::Hevc => c"video/hevc", VideoCodec::H264 => c"video/avc" }
}

struct Shared {
    stop: AtomicBool,
    released: AtomicU64,
    generation: AtomicU64,
    dimensions: AtomicU64,
    socket: Mutex<Option<TcpStream>>,
}

struct NativeWindow(*mut c_void);
// SAFETY: ANativeWindow is a reference-counted Android object whose producer API
// is documented for codec use across threads. Only the codec worker writes it.
unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}
impl Drop for NativeWindow {
    fn drop(&mut self) { unsafe { ANativeWindow_release(self.0); } }
}

struct Receiver {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}
impl Receiver {
    fn start(config: PathBuf, window: Arc<NativeWindow>, vm: Arc<JavaVM>) -> io::Result<Self> {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), released: AtomicU64::new(0),
            generation: AtomicU64::new(0), dimensions: AtomicU64::new(0), socket: Mutex::new(None) });
        let state = shared.clone();
        let worker = thread::Builder::new().name("hardware-video".into()).spawn(move || {
            if let Err(error) = receive_worker(config, &window, &vm, &state) {
                log(&format!("video_receiver=failed error={error:#}"));
            }
            log("video_receiver=stopped");
        })?;
        Ok(Self { shared, worker: Some(worker) })
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(mut socket) = self.shared.socket.lock() {
            if let Some(stream) = socket.take() { let _ = stream.shutdown(Shutdown::Both); }
        }
        // Resource teardown, not presentation: finish the bounded background
        // connect/read loop before abandoning Java Surface/SurfaceTexture.
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn receive_worker(path: PathBuf, window: &NativeWindow, vm: &JavaVM, shared: &Shared) -> Result<()> {
    let file = fs::File::open(path).context("hardware video configuration")?;
    ensure!(file.metadata()?.len() <= MAX_CONFIG, "video configuration too large");
    let mut bytes = Vec::new(); file.take(MAX_CONFIG + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_CONFIG, "video configuration too large");
    let config: StreamConfig = serde_json::from_slice(&bytes)?;
    let codec = configured_video_value(&bytes).context("missing hardware video codec selection")?;
    let token = parse_token_hex(&config.token_hex)?;
    let endpoint: SocketAddr = config.endpoint.parse().context("numeric video endpoint")?;
    ensure!(endpoint.port() != 0 && !endpoint.ip().is_unspecified(), "invalid video endpoint");
    log(&format!("video_config=loaded codec={codec:?} output=surface hardware_required=true"));
    while !shared.stop.load(Ordering::Relaxed) {
        let outcome = (|| -> Result<()> {
            let mut socket = TcpStream::connect_timeout(&endpoint, Duration::from_secs(1))?;
            socket.set_nodelay(true)?;
            socket.set_write_timeout(Some(Duration::from_millis(250)))?;
            write_video_auth(&mut socket, &token)?;
            socket.set_nonblocking(true)?;
            *shared.socket.lock().unwrap() = Some(socket.try_clone()?);
            shared.generation.fetch_add(1, Ordering::Release);
            log("video_connected protocol=2");
            receive_connection(&mut socket, window, vm, shared, codec)
        })();
        *shared.socket.lock().unwrap() = None;
        // Immediately stop displaying an old image after a failed connection.
        shared.generation.fetch_add(1, Ordering::Release);
        if !shared.stop.load(Ordering::Relaxed) {
            if let Err(error) = outcome { log(&format!("video_disconnected error={error:#}")); }
            for _ in 0..20 {
                if shared.stop.load(Ordering::Relaxed) { break; }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    Ok(())
}

fn configured_video_value(bytes: &[u8]) -> Option<VideoCodec> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    match value.get("codec")?.as_str()? { "av1" => Some(VideoCodec::Av1), "hevc" => Some(VideoCodec::Hevc), "h264" => Some(VideoCodec::H264), _ => None }
}

/// Stateful nonblocking packet assembly permits draining decoder output while
/// waiting for network data. Only one bounded compressed AU is retained here.
struct PacketReader {
    bytes: [u8; VIDEO_HEADER_LEN], header_bytes: usize,
    header: Option<VideoHeader>, payload: Vec<u8>, payload_bytes: usize,
    last_progress: Instant,
}
impl PacketReader {
    fn new() -> Self { Self { bytes: [0; VIDEO_HEADER_LEN], header_bytes: 0, header: None,
        payload: Vec::new(), payload_bytes: 0, last_progress: Instant::now() } }

    fn poll(&mut self, stream: &mut TcpStream) -> io::Result<Option<(VideoHeader, Vec<u8>)>> {
        loop {
            if self.last_progress.elapsed() > Duration::from_secs(5) {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "video input inactive for 5s"));
            }
            if self.header.is_none() && self.header_bytes == VIDEO_HEADER_LEN {
                let header = VideoHeader::from_bytes(&self.bytes)?;
                // from_bytes validates dimensions, codec, flags and max 8MiB
                // before this first variable-size allocation.
                self.payload = vec![0; header.payload_len as usize];
                self.payload_bytes = 0;
                self.header = Some(header);
            }
            if let Some(header) = self.header {
                if self.payload_bytes == self.payload.len() {
                    let payload = std::mem::take(&mut self.payload);
                    self.header = None; self.header_bytes = 0; self.payload_bytes = 0;
                    return Ok(Some((header, payload)));
                }
            }
            let target = if self.header.is_none() { &mut self.bytes[self.header_bytes..] }
                else { &mut self.payload[self.payload_bytes..] };
            match stream.read(target) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "video peer closed")),
                Ok(count) => {
                    if self.header.is_none() { self.header_bytes += count; } else { self.payload_bytes += count; }
                    self.last_progress = Instant::now();
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

fn receive_connection(socket: &mut TcpStream, window: &NativeWindow, vm: &JavaVM, shared: &Shared, selected_codec: VideoCodec) -> Result<()> {
    let mut packets = PacketReader::new();
    let mut decoder: Option<Codec> = None;
    let mut previous = None;
    let mut waiting_idr = true;
    let mut codec_config = Vec::new();
    let mut stream_dimensions = None;
    while !shared.stop.load(Ordering::Relaxed) {
        if let Some(codec) = decoder.as_mut() { codec.drain(shared)?; }
        match packets.poll(socket)? {
            Some((header, payload)) => {
                ensure!(header.codec == selected_codec, "video codec differs from selected profile");
                if let Some(last) = previous { ensure!(header.sequence > last, "non-increasing video sequence"); }
                previous = Some(header.sequence);
                let discontinuity = header.flags & VIDEO_FLAG_DISCONTINUITY != 0;
                let keyframe = header.flags & VIDEO_FLAG_KEYFRAME != 0;
                let config = header.flags & VIDEO_FLAG_CONFIG != 0;
                let size_changed = decoder.as_ref().is_some_and(|d| d.width != header.width || d.height != header.height);
                if stream_dimensions != Some((header.width, header.height)) {
                    codec_config.clear();
                    stream_dimensions = Some((header.width, header.height));
                }
                if discontinuity || size_changed {
                    decoder.take(); waiting_idr = true;
                    shared.generation.fetch_add(1, Ordering::Release);
                    log("video_decoder=reset reason=discontinuity_or_dimensions");
                }
                if waiting_idr && !keyframe && !config { continue; }
                if config {
                    // Keep codec-specific initialization until an independent
                    // frame arrives. MediaCodec consumes csd-0/csd-1 on start.
                    codec_config = payload;
                    log(&format!("video_config_received codec={selected_codec:?} bytes={}", codec_config.len()));
                    continue;
                }
                if decoder.is_none() {
                    let csd = if codec_config.is_empty() { &payload } else { &codec_config };
                    decoder = Some(Codec::new(window, vm, selected_codec, header.width, header.height, header.duration_us, csd)?);
                    shared.dimensions.store((u64::from(header.width) << 32) | u64::from(header.height), Ordering::Release);
                }
                let codec = decoder.as_mut().unwrap();
                codec.queue(&payload, header.pts_us, if keyframe { 1 } else { 0 }, shared)?;
                if keyframe { waiting_idr = false; }
                if header.sequence <= 3 || header.sequence % 60 == 0 {
                    log(&format!("video_received seq={} bytes={} size={}x{} keyframe={} pts_us={}",
                        header.sequence, payload.len(), header.width, header.height, keyframe, header.pts_us));
                }
            }
            None => thread::sleep(RETRY),
        }
    }
    Ok(())
}

#[repr(C)]
#[derive(Default)]
struct BufferInfo { offset: i32, size: i32, presentation_time_us: i64, flags: u32 }

#[link(name = "mediandk")]
unsafe extern "C" {
    fn AMediaFormat_new() -> *mut c_void;
    fn AMediaFormat_delete(format: *mut c_void) -> i32;
    fn AMediaFormat_setString(format: *mut c_void, key: *const c_char, value: *const c_char);
    fn AMediaFormat_setInt32(format: *mut c_void, key: *const c_char, value: i32);
    fn AMediaFormat_setFloat(format: *mut c_void, key: *const c_char, value: f32);
    fn AMediaFormat_setBuffer(format: *mut c_void, key: *const c_char, data: *const c_void, size: usize);
    fn AMediaFormat_toString(format: *mut c_void) -> *const c_char;
    fn AMediaCodec_createCodecByName(name: *const c_char) -> *mut c_void;
    fn AMediaCodec_delete(codec: *mut c_void) -> i32;
    fn AMediaCodec_getName(codec: *mut c_void, name: *mut *mut c_char) -> i32;
    fn AMediaCodec_releaseName(codec: *mut c_void, name: *mut c_char);
    fn AMediaCodec_configure(codec: *mut c_void, format: *const c_void, window: *mut c_void, crypto: *mut c_void, flags: u32) -> i32;
    fn AMediaCodec_start(codec: *mut c_void) -> i32;
    fn AMediaCodec_stop(codec: *mut c_void) -> i32;
    fn AMediaCodec_dequeueInputBuffer(codec: *mut c_void, timeout_us: i64) -> isize;
    fn AMediaCodec_getInputBuffer(codec: *mut c_void, index: usize, capacity: *mut usize) -> *mut u8;
    fn AMediaCodec_queueInputBuffer(codec: *mut c_void, index: usize, offset: i64, size: usize, pts: u64, flags: u32) -> i32;
    fn AMediaCodec_dequeueOutputBuffer(codec: *mut c_void, info: *mut BufferInfo, timeout_us: i64) -> isize;
    fn AMediaCodec_releaseOutputBuffer(codec: *mut c_void, index: usize, render: bool) -> i32;
    fn AMediaCodec_getOutputFormat(codec: *mut c_void) -> *mut c_void;
}
#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut jni::sys::JNIEnv, surface: jni::sys::jobject) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
}

struct Format(*mut c_void);
impl Drop for Format { fn drop(&mut self) { if !self.0.is_null() { unsafe { AMediaFormat_delete(self.0); } } } }
struct Codec { pointer: *mut c_void, started: bool, width: u32, height: u32 }
impl Codec {
    fn new(window: &NativeWindow, vm: &JavaVM, selected: VideoCodec, width: u32, height: u32, duration_us: u32, initialization: &[u8]) -> Result<Self> {
        // SAFETY: Decoder/format are exclusively owned on this worker; window
        // remains acquired and Java Surface alive until the worker is joined.
        unsafe {
            let mime = codec_mime(selected);
            let frame_rate = (1_000_000.0 / duration_us.max(1) as f64).round().clamp(1.0, 120.0);
            let (component, capability) = select_decoder(vm, mime.to_str()?, width, height, frame_rate)?;
            let component_c = CString::new(component.as_str())?;
            let pointer = AMediaCodec_createCodecByName(component_c.as_ptr());
            ensure!(!pointer.is_null(), "no {selected:?} decoder");
            let mut codec = Self { pointer, started: false, width, height };
            let mut name = ptr::null_mut();
            check(AMediaCodec_getName(pointer, &mut name), "get decoder name")?;
            ensure!(!name.is_null(), "decoder has no component name");
            let name_string = CStr::from_ptr(name).to_string_lossy().into_owned();
            AMediaCodec_releaseName(pointer, name);
            log(&format!("video_decoder name={name_string} codec={selected:?} hardware={} low_latency_feature={} size_rate_supported={} size={width}x{height} fps={frame_rate} output=SurfaceTexture", capability.hardware, capability.low_latency, capability.size_rate));
            ensure!(name_string == component, "decoder component differs from verified hardware selection");
            ensure!(capability.hardware, "selected {selected:?} decoder is not hardware accelerated");
            ensure!(capability.size_rate, "selected {selected:?} decoder does not declare requested size/frame rate");
            let format = Format(AMediaFormat_new());
            ensure!(!format.0.is_null(), "cannot allocate decoder format");
            AMediaFormat_setString(format.0, c"mime".as_ptr(), mime.as_ptr());
            for (key, value) in [(c"width", width as i32), (c"height", height as i32),
                (c"max-input-size", 8 * 1024 * 1024), (c"priority", 0), (c"allow-frame-drop", 1),
                (c"frame-rate", frame_rate as i32)] {
                AMediaFormat_setInt32(format.0, key.as_ptr(), value);
            }
            AMediaFormat_setFloat(format.0, c"operating-rate".as_ptr(), frame_rate as f32);
            if capability.low_latency { AMediaFormat_setInt32(format.0, c"low-latency".as_ptr(), 1); }
            let csd = codec_specific_data(selected, initialization);
            ensure!(!csd.is_empty(), "missing codec-specific sequence/parameter-set initialization");
            for (key, data) in &csd { AMediaFormat_setBuffer(format.0, key.as_ptr(), data.as_ptr().cast(), data.len()); }
            check(AMediaCodec_configure(pointer, format.0, window.0, ptr::null_mut(), 0), "configure video surface decoder")?;
            check(AMediaCodec_start(pointer), "start video surface decoder")?;
            codec.started = true;
            Ok(codec)
        }
    }

    fn queue(&mut self, payload: &[u8], pts: u64, flags: u32, shared: &Shared) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            ensure!(!shared.stop.load(Ordering::Relaxed), "video stopped");
            self.drain(shared)?;
            // SAFETY: Synchronous codec mode, only this worker owns its indices.
            let index = unsafe { AMediaCodec_dequeueInputBuffer(self.pointer, 2_000) };
            if index >= 0 {
                unsafe {
                    let mut capacity = 0;
                    let destination = AMediaCodec_getInputBuffer(self.pointer, index as usize, &mut capacity);
                    ensure!(!destination.is_null() && payload.len() <= capacity, "AVC input exceeds codec buffer capacity {capacity}");
                    ptr::copy_nonoverlapping(payload.as_ptr(), destination, payload.len());
                    check(AMediaCodec_queueInputBuffer(self.pointer, index as usize, 0, payload.len(), pts, flags), "queue AVC access unit")?;
                }
                return Ok(());
            }
            ensure!(index == -1, "dequeue AVC input failed: {index}");
            ensure!(Instant::now() < deadline, "AVC input stalled; reconnect at next IDR");
        }
    }

    fn drain(&mut self, shared: &Shared) -> Result<()> {
        // Drop older *decoded* outputs, never arbitrary compressed P frames.
        // Rendering only the newest available output bounds SurfaceTexture lag.
        let mut newest: Option<(usize, BufferInfo)> = None;
        loop {
            let mut info = BufferInfo::default();
            let index = unsafe { AMediaCodec_dequeueOutputBuffer(self.pointer, &mut info, 0) };
            if index >= 0 {
                if let Some((previous, _)) = newest.take() {
                    check(unsafe { AMediaCodec_releaseOutputBuffer(self.pointer, previous, false) }, "discard older decoded output")?;
                }
                newest = Some((index as usize, info));
            } else if index == -2 {
                unsafe {
                    let format = Format(AMediaCodec_getOutputFormat(self.pointer));
                    if !format.0.is_null() {
                        let text = AMediaFormat_toString(format.0);
                        if !text.is_null() { log(&format!("video_output_format {}", CStr::from_ptr(text).to_string_lossy())); }
                    }
                }
            } else if index == -3 { continue; }
            else if index == -1 { break; }
            else { bail!("dequeue AVC output failed: {index}"); }
        }
        if let Some((index, info)) = newest {
            let render = info.flags & 2 == 0;
            check(unsafe { AMediaCodec_releaseOutputBuffer(self.pointer, index, render) }, "release AVC output to Surface")?;
            if render {
                let count = shared.released.fetch_add(1, Ordering::Release) + 1;
                if count <= 3 || count % 60 == 0 {
                    log(&format!("video_output count={count} pts_us={} surface_render=true", info.presentation_time_us));
                }
            }
        }
        Ok(())
    }
}
impl Drop for Codec {
    fn drop(&mut self) { unsafe {
        if self.started { AMediaCodec_stop(self.pointer); }
        AMediaCodec_delete(self.pointer);
    } }
}
fn check(status: i32, operation: &str) -> Result<()> {
    ensure!(status == 0, "{operation}: MediaCodec status {status}"); Ok(())
}

struct DecoderCapabilities { hardware: bool, low_latency: bool, size_rate: bool }
fn select_decoder(vm: &JavaVM, mime: &str, width: u32, height: u32, fps: f64) -> Result<(String, DecoderCapabilities)> {
    let mut env = vm.attach_current_thread()?;
    let result = env.with_local_frame(16, |env| -> jni::errors::Result<Vec<(String, DecoderCapabilities)>> {
        let list = env.new_object("android/media/MediaCodecList", "(I)V", &[JValue::Int(1)])?;
        let codecs = JObjectArray::from(env.call_method(list, "getCodecInfos", "()[Landroid/media/MediaCodecInfo;", &[])?.l()?);
        let mut candidates = Vec::new();
        for index in 0..env.get_array_length(&codecs)? {
            let candidate = env.with_local_frame(24, |env| -> jni::errors::Result<Option<(String, DecoderCapabilities)>> {
                let info = env.get_object_array_element(&codecs, index)?;
                if env.call_method(&info, "isEncoder", "()Z", &[])?.z()?
                    || !env.call_method(&info, "isHardwareAccelerated", "()Z", &[])?.z()? { return Ok(None); }
                let component = JString::from(env.call_method(&info, "getName", "()Ljava/lang/String;", &[])?.l()?);
                let name: String = env.get_string(&component)?.into();
                if name.contains(".secure") { return Ok(None); }
                let types = JObjectArray::from(env.call_method(&info, "getSupportedTypes", "()[Ljava/lang/String;", &[])?.l()?);
                let mut supported = false;
                for type_index in 0..env.get_array_length(&types)? {
                    let value = JString::from(env.get_object_array_element(&types, type_index)?);
                    let value_string: String = env.get_string(&value)?.into();
                    supported |= value_string == mime;
                    env.delete_local_ref(value)?;
                }
                if !supported { return Ok(None); }
                let mime = env.new_string(mime)?;
                let caps = env.call_method(&info, "getCapabilitiesForType", "(Ljava/lang/String;)Landroid/media/MediaCodecInfo$CodecCapabilities;", &[JValue::Object(mime.as_ref())])?.l()?;
                let feature = env.new_string("low-latency")?;
                let low_latency = env.call_method(&caps, "isFeatureSupported", "(Ljava/lang/String;)Z", &[JValue::Object(feature.as_ref())])?.z()?;
                let video_caps = env.call_method(&caps, "getVideoCapabilities", "()Landroid/media/MediaCodecInfo$VideoCapabilities;", &[])?.l()?;
                let size_rate = env.call_method(video_caps, "areSizeAndRateSupported", "(IID)Z", &[JValue::Int(width as i32), JValue::Int(height as i32), JValue::Double(fps)])?.z()?;
                if !size_rate { return Ok(None); }
                Ok(Some((name, DecoderCapabilities { hardware: true, low_latency, size_rate })))
            })?;
            if let Some(candidate) = candidate { candidates.push(candidate); }
        }
        Ok(candidates)
    });
    if result.is_err() && env.exception_check().unwrap_or(false) { let _ = env.exception_describe(); let _ = env.exception_clear(); }
    let mut candidates = result?;
    candidates.sort_by_key(|(name, caps)| (!caps.low_latency, !name.contains("low_latency"), name.clone()));
    candidates.into_iter().next().context("no non-secure hardware decoder supports requested codec/size/frame rate")
}

fn codec_specific_data(codec: VideoCodec, data: &[u8]) -> Vec<(&'static CStr, Vec<u8>)> {
    if codec == VideoCodec::Av1 {
        // Android's public MediaCodec contract uses AV1CodecConfigurationRecord
        // for csd-0, not a naked sequence-header OBU. Keep the four-byte av1C
        // record header and validate its embedded, bounded sequence OBU.
        if data.len() < 4 || data[0] != 0x81 || data[3] & 0xe0 != 0
            || av1_sequence_header(&data[4..]).is_none() { return Vec::new(); }
        return vec![(c"csd-0", data.to_vec())];
    }
    let mut zero = Vec::new();
    let mut one = Vec::new();
    for nal in annex_b_units(data) {
        if nal.is_empty() { continue; }
        let kind = if codec == VideoCodec::H264 { nal[0] & 31 } else { (nal[0] >> 1) & 63 };
        let target = match (codec, kind) {
            (VideoCodec::H264, 7) => Some(&mut zero),
            (VideoCodec::H264, 8) => Some(&mut one),
            (VideoCodec::Hevc, 32..=34) => Some(&mut zero),
            _ => None,
        };
        if let Some(target) = target { target.extend_from_slice(&[0, 0, 0, 1]); target.extend_from_slice(nal); }
    }
    if codec == VideoCodec::H264 {
        if zero.is_empty() || one.is_empty() { Vec::new() } else { vec![(c"csd-0", zero), (c"csd-1", one)] }
    } else if zero.is_empty() { Vec::new() } else { vec![(c"csd-0", zero)] }
}

fn annex_b_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        let prefix = if data[index..].starts_with(&[0,0,0,1]) { 4 }
            else if data[index..].starts_with(&[0,0,1]) { 3 } else { index += 1; continue; };
        starts.push((index, index + prefix)); index += prefix;
    }
    starts.iter().enumerate().map(|(index, &(_, content))| {
        let end = starts.get(index+1).map_or(data.len(), |&(prefix,_)| prefix);
        &data[content..end]
    }).collect()
}

/// Validate the sequence-header OBU inside the av1C record. Low-overhead OBUs
/// carry their own payload length; frame packets retain this form unchanged.
fn av1_sequence_header(data: &[u8]) -> Option<&[u8]> {
    let mut cursor = 0;
    while cursor < data.len() {
        let start = cursor;
        let header = data[cursor]; cursor += 1;
        if header & 0x81 != 0 || header & 2 == 0 { return None; }
        if header & 4 != 0 { cursor = cursor.checked_add(1)?; }
        let mut size = 0_usize;
        let mut complete = false;
        for shift in (0..56).step_by(7) {
            let byte = *data.get(cursor)?; cursor += 1;
            size |= ((byte & 127) as usize).checked_shl(shift)?;
            if byte & 128 == 0 { complete = true; break; }
        }
        if !complete { return None; }
        let end = cursor.checked_add(size)?;
        if end > data.len() { return None; }
        if (header >> 3) & 15 == 1 { return Some(&data[start..end]); }
        cursor = end;
    }
    None
}

/// All Java/GL operations here run on the EGL-owning XR thread.
pub struct VideoScreen {
    vm: Arc<JavaVM>, surface_texture: GlobalRef, surface: GlobalRef, transform_array: GlobalRef,
    _window: Arc<NativeWindow>, receiver: Option<Receiver>,
    program: glow::Program, vao: glow::VertexArray, vertices: glow::Buffer, texture: glow::Texture,
    mvp: glow::UniformLocation, sampler: glow::UniformLocation, tex_transform: glow::UniformLocation,
    transform: [f32; 16], size: (u32, u32), seen_output: u64, seen_generation: u64,
    timestamp: Option<i64>, latched_at: Option<Instant>, latched_count: u64,
    quad: Option<VideoQuad>, quad_failed_size: Option<(u32, u32)>,
}

/// The runtime samples the source-resolution desktop directly during final
/// composition. Only a newly latched video frame needs an OES-to-2D GPU pass.
struct VideoQuad {
    swapchain: openxr::Swapchain<openxr::OpenGlEs>, images: Vec<u32>,
    framebuffer: glow::Framebuffer, size: (u32, u32), copied_count: u64,
}

pub fn clear_java_exception(app: &AndroidApp) {
    if let Ok(vm) = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) } {
        if let Ok(env) = vm.get_env() {
            if env.exception_check().unwrap_or(false) { let _ = env.exception_describe(); let _ = env.exception_clear(); }
        }
    }
}

impl VideoScreen {
    pub fn latched_count(&self) -> u64 { self.latched_count }

    pub fn new(gl: &glow::Context, app: &AndroidApp, config: PathBuf) -> Result<Self> {
        // SAFETY: AndroidApp provides a valid process JavaVM, not owned/destroyed
        // by this wrapper. The current android-activity thread is already attached.
        let vm = Arc::new(unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?);
        let mut env = vm.get_env()?;
        unsafe {
            let texture = gl.create_texture().map_err(anyhow::Error::msg)?;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(EXTERNAL_OES, Some(texture));
            gl.tex_parameter_i32(EXTERNAL_OES, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(EXTERNAL_OES, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(EXTERNAL_OES, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(EXTERNAL_OES, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            let surface_texture_local = env.new_object("android/graphics/SurfaceTexture", "(I)V", &[JValue::Int(texture.0.get() as i32)])?;
            let surface_local = env.new_object("android/view/Surface", "(Landroid/graphics/SurfaceTexture;)V", &[JValue::Object(&surface_texture_local)])?;
            let native = ANativeWindow_fromSurface(env.get_native_interface(), surface_local.as_raw());
            ensure!(!native.is_null(), "ANativeWindow_fromSurface returned null");
            let window = Arc::new(NativeWindow(native));
            let transform_array_local = env.new_float_array(16)?;
            let surface_texture = env.new_global_ref(&surface_texture_local)?;
            let surface = env.new_global_ref(&surface_local)?;
            let transform_array = env.new_global_ref(&transform_array_local)?;
            env.delete_local_ref(surface_local)?;
            env.delete_local_ref(surface_texture_local)?;
            env.delete_local_ref(transform_array_local)?;
            gl.bind_texture(EXTERNAL_OES, None);

            let program = gl.create_program().map_err(anyhow::Error::msg)?;
            for (kind, source) in [(glow::VERTEX_SHADER, VIDEO_VERTEX), (glow::FRAGMENT_SHADER, VIDEO_FRAGMENT)] {
                let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
                gl.shader_source(shader, source); gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let error = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader); gl.delete_program(program);
                    bail!("external video shader: {error}");
                }
                gl.attach_shader(program, shader); gl.delete_shader(shader);
            }
            gl.link_program(program);
            ensure!(gl.get_program_link_status(program), "external video program: {}", gl.get_program_info_log(program));
            let mvp = gl.get_uniform_location(program, "u_mvp").context("video MVP uniform")?;
            let sampler = gl.get_uniform_location(program, "u_video").context("video sampler uniform")?;
            let tex_transform = gl.get_uniform_location(program, "u_tex_transform").context("video texture transform uniform")?;
            let vao = gl.create_vertex_array().map_err(anyhow::Error::msg)?;
            let vertices = gl.create_buffer().map_err(anyhow::Error::msg)?;
            let bytes: Vec<u8> = VIDEO_VERTICES.iter().flat_map(|v| v.to_ne_bytes()).collect();
            gl.bind_vertex_array(Some(vao)); gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0); gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 20, 0);
            gl.enable_vertex_attrib_array(1); gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 20, 12);
            gl.bind_vertex_array(None); gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let error = gl.get_error();
            ensure!(error == glow::NO_ERROR, "video external GL setup error 0x{error:x}");
            let receiver = Receiver::start(config, window.clone(), vm.clone())?;
            log("video_screen=ready geometry=quad_vbo texture=external_oes pixels_on_cpu=false");
            drop(env);
            Ok(Self { vm, surface_texture, surface, transform_array, _window: window, receiver: Some(receiver),
                program, vao, vertices, texture, mvp, sampler, tex_transform, transform: Mat4::IDENTITY.to_cols_array(),
                size: (0, 0), seen_output: 0, seen_generation: 0, timestamp: None, latched_at: None, latched_count: 0,
                quad: None, quad_failed_size: None })
        }
    }

    pub fn update(&mut self) -> Result<()> {
        let Some(receiver) = &self.receiver else { return Ok(()); };
        let generation = receiver.shared.generation.load(Ordering::Acquire);
        if generation != self.seen_generation {
            self.seen_generation = generation; self.latched_at = None; self.timestamp = None;
        }
        let count = receiver.shared.released.load(Ordering::Acquire);
        if count == self.seen_output { return Ok(()); }
        let dimensions = receiver.shared.dimensions.load(Ordering::Acquire);
        let mut env = self.vm.get_env()?;
        let result = (|| -> Result<()> {
            env.call_method(self.surface_texture.as_obj(), "updateTexImage", "()V", &[])?;
            let stamp = env.call_method(self.surface_texture.as_obj(), "getTimestamp", "()J", &[])?.j()?;
            let array: &JFloatArray = self.transform_array.as_obj().into();
            env.call_method(self.surface_texture.as_obj(), "getTransformMatrix", "([F)V", &[JValue::Object(array.as_ref())])?;
            env.get_float_array_region(array, 0, &mut self.transform)?;
            self.seen_output = count;
            if self.timestamp != Some(stamp) {
                self.timestamp = Some(stamp); self.latched_at = Some(Instant::now());
                self.size = ((dimensions >> 32) as u32, dimensions as u32);
                self.latched_count += 1;
                if self.latched_count <= 3 || self.latched_count % 60 == 0 {
                    log(&format!("video_latched count={} decoder_outputs={} size={}x{} pts_ns={} generation={generation}",
                        self.latched_count, count, self.size.0, self.size.1, stamp));
                }
            }
            Ok(())
        })();
        if result.is_err() && env.exception_check().unwrap_or(false) { let _ = env.exception_describe(); let _ = env.exception_clear(); }
        result
    }

    pub fn is_live(&self) -> bool {
        self.size.0 > 0 && self.size.1 > 0 && self.latched_at.is_some_and(|time| time.elapsed() <= LIVE_AGE)
    }

    pub fn size(&self) -> (u32, u32) { self.size }

    /// Called only inside a rendering frame, after the EGL thread has latched
    /// the latest decoder surface. Swapchain images never escape this thread.
    pub fn prepare_quad(&mut self, gl: &glow::Context, session: &openxr::Session<openxr::OpenGlEs>, format: u32) -> Result<()> {
        if !self.is_live() || self.quad_failed_size == Some(self.size) { return Ok(()); }
        if self.quad.as_ref().is_some_and(|quad| quad.size != self.size) {
            if let Some(quad) = self.quad.take() { unsafe { gl.delete_framebuffer(quad.framebuffer); } }
        }
        let result = (|| -> Result<()> {
            if self.quad.is_none() {
                let swapchain = session.create_swapchain(&openxr::SwapchainCreateInfo {
                    create_flags: openxr::SwapchainCreateFlags::EMPTY,
                    usage_flags: openxr::SwapchainUsageFlags::COLOR_ATTACHMENT | openxr::SwapchainUsageFlags::SAMPLED,
                    format, sample_count: 1, width: self.size.0, height: self.size.1,
                    face_count: 1, array_size: 1, mip_count: 1,
                })?;
                let images = swapchain.enumerate_images()?;
                let framebuffer = unsafe { gl.create_framebuffer().map_err(anyhow::Error::msg)? };
                log(&format!("video_quad=created source={}x{} images={} format=0x{format:x} copy=new_frames_only cpu_pixels=false",
                    self.size.0, self.size.1, images.len()));
                self.quad = Some(VideoQuad { swapchain, images, framebuffer, size: self.size, copied_count: 0 });
            }
            if self.quad.as_ref().is_some_and(|quad| quad.copied_count == self.latched_count) { return Ok(()); }
            let quad = self.quad.as_mut().unwrap();
            let index = quad.swapchain.acquire_image()?;
            quad.swapchain.wait_image(openxr::Duration::INFINITE)?;
            let texture = quad.images[index as usize];
            let framebuffer = quad.framebuffer;
            // Always release a successfully waited image, including GL errors.
            let copied = (|| -> Result<()> {
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D,
                        Some(glow::NativeTexture(std::num::NonZeroU32::new(texture).context("quad image texture is zero")?)), 0);
                    ensure!(gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE, "incomplete video quad framebuffer");
                    gl.viewport(0, 0, self.size.0 as i32, self.size.1 as i32);
                    gl.disable(glow::DEPTH_TEST); gl.disable(glow::CULL_FACE); gl.disable(glow::BLEND);
                }
                // GLES swapchain images use a bottom-left origin. Reuse the
                // proven bottom-left UVs and apply SurfaceTexture's crop/flip
                // exactly once, just as in the projection fallback.
                self.draw_texture(gl, Mat4::IDENTITY);
                let error = unsafe { gl.get_error() };
                ensure!(error == glow::NO_ERROR, "video quad copy GL error 0x{error:x}");
                Ok(())
            })();
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None); gl.bind_vertex_array(None); gl.flush(); }
            let released = self.quad.as_mut().unwrap().swapchain.release_image();
            copied?;
            released?;
            self.quad.as_mut().unwrap().copied_count = self.latched_count;
            if self.latched_count <= 3 || self.latched_count % 120 == 0 {
                log(&format!("video_quad=copied count={} source={}x{}", self.latched_count, self.size.0, self.size.1));
            }
            Ok(())
        })();
        if result.is_err() {
            self.quad_failed_size = Some(self.size);
            if let Some(quad) = self.quad.take() { unsafe { gl.delete_framebuffer(quad.framebuffer); } }
        }
        result
    }

    pub fn quad_layer<'a>(&'a self, space: &'a openxr::Space, pose: openxr::Posef, size: openxr::Extent2Df) -> Option<openxr::CompositionLayerQuad<'a, openxr::OpenGlEs>> {
        let quad = self.quad.as_ref().filter(|quad| self.is_live() && quad.copied_count > 0 && quad.size == self.size)?;
        Some(openxr::CompositionLayerQuad::new().space(space).eye_visibility(openxr::EyeVisibility::BOTH)
            .pose(pose).size(size).sub_image(openxr::SwapchainSubImage::new().swapchain(&quad.swapchain)
                .image_array_index(0).image_rect(openxr::Rect2Di { offset: openxr::Offset2Di { x: 0, y: 0 },
                    extent: openxr::Extent2Di { width: self.size.0 as i32, height: self.size.1 as i32 } })))
    }

    pub fn draw(&self, gl: &glow::Context, mvp: Mat4) { self.draw_texture(gl, mvp); }

    fn draw_texture(&self, gl: &glow::Context, mvp: Mat4) {
        unsafe {
            gl.use_program(Some(self.program)); gl.bind_vertex_array(Some(self.vao));
            gl.active_texture(glow::TEXTURE0); gl.bind_texture(EXTERNAL_OES, Some(self.texture));
            gl.uniform_1_i32(Some(&self.sampler), 0);
            gl.uniform_matrix_4_f32_slice(Some(&self.mvp), false, &mvp.to_cols_array());
            gl.uniform_matrix_4_f32_slice(Some(&self.tex_transform), false, &self.transform);
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.bind_texture(EXTERNAL_OES, None);
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.receiver.take(); // stop codec producer before abandoning the consumer
        if let Some(quad) = self.quad.take() { unsafe { gl.delete_framebuffer(quad.framebuffer); } }
        if let Ok(mut env) = self.vm.get_env() {
            let _ = env.call_method(self.surface.as_obj(), "release", "()V", &[]);
            let _ = env.call_method(self.surface_texture.as_obj(), "release", "()V", &[]);
            if env.exception_check().unwrap_or(false) { let _ = env.exception_clear(); }
        }
        unsafe {
            gl.delete_texture(self.texture); gl.delete_buffer(self.vertices);
            gl.delete_vertex_array(self.vao); gl.delete_program(self.program);
        }
    }
}

const VIDEO_VERTICES: [f32; 30] = [
    -1.0,-1.0,0.0,0.0,0.0, 1.0,-1.0,0.0,1.0,0.0, 1.0,1.0,0.0,1.0,1.0,
    -1.0,-1.0,0.0,0.0,0.0, 1.0,1.0,0.0,1.0,1.0, -1.0,1.0,0.0,0.0,1.0,
];
const VIDEO_VERTEX: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_position;
layout(location=1) in vec2 a_uv;
uniform mat4 u_mvp;
uniform mat4 u_tex_transform;
out vec2 v_uv;
void main(){gl_Position=u_mvp*vec4(a_position,1.0);v_uv=(u_tex_transform*vec4(a_uv,0.0,1.0)).xy;}
"#;
const VIDEO_FRAGMENT: &str = r#"#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES u_video;
in vec2 v_uv;
out vec4 out_color;
vec3 srgb_to_linear(vec3 c){return mix(c/12.92,pow((c+0.055)/1.055,vec3(2.4)),step(vec3(0.04045),c));}
void main(){out_color=vec4(srgb_to_linear(texture(u_video,v_uv).rgb),1.0);}
"#;
