// SPDX-License-Identifier: MIT OR Apache-2.0
//! Experimental ALVR hardware video backend. EGL objects stay on their owner
//! thread; one codec worker owns every MediaCodec index. No decoded CPU pixels.
//!
//! Use a local image identity in MediaCodec's microsecond-labelled PTS field,
//! following the ALVR pin's numeric nanosecond convention. Keep the source
//! pose stamp separate and release to the Surface with the image identity.
//! https://developer.android.com/ndk/reference/group/media#amediacodec_releaseoutputbufferattime
//! https://developer.android.com/reference/android/graphics/SurfaceTexture#getTimestamp()

use android_activity::AndroidApp;
use anyhow::{Context, Result, bail, ensure};
use glow::HasContext;
use jni::{JavaVM, objects::{GlobalRef, JFloatArray, JObjectArray, JString, JValue}};
use openstreamxr_pcvr_client::{Codec, CompressedFrame, CompressedSink, DecoderOptionKind,
    FrameStamp, StreamId, StreamInfo};
use std::{collections::VecDeque, ffi::{CStr, CString, c_char, c_void}, ptr,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}}, thread::{self, JoinHandle},
    time::{Duration, Instant}};

#[path = "pcvr_timestamp.rs"]
mod pcvr_timestamp;
use pcvr_timestamp::{ImageTimestamps, retire_completed};

const EXTERNAL_OES: u32 = 0x8D65;
const MAX_AU: usize = 8 * 1024 * 1024;
const MAX_COMPRESSED: usize = 3;
const MAX_STAMPS: usize = 32;
const MAX_EVENTS: usize = 128;
const RETRY: Duration = Duration::from_millis(2);

#[derive(Clone, Debug)]
pub enum PcvrVideoEvent {
    DecoderReady { stream: StreamId, component: String, size: [u32; 2] },
    /// Actual dequeued decoder output; report_frame_decoded may be forwarded
    /// by the dedicated control producer. This does not mean an EGL latch.
    DecodedReady(FrameStamp),
    OutputFormat { stream: StreamId, size: [u32; 2], crop: [i32; 4], color_format: Option<i32> },
    Stopped,
    Stalled,
    Fault(String),
}

/// Valid only while this backend's matching stream remains active. The OES
/// texture must be sampled on the same EGL context, before the next poll_latch.
/// SurfaceTexture handles acquire/release fences and producer reuse; no raw AHB
/// is exposed. Crop the logical SBS UV for the eye FIRST, then apply the
/// SurfaceTexture transform once: M * vec4((u + eye) / 2, v, 0, 1).
#[derive(Clone, Copy, Debug)]
pub struct LatchedFrame {
    pub stamp: FrameStamp,
    pub image_timestamp_ns: i64,
    pub texture: glow::Texture,
    pub transform: [f32; 16],
    pub size: [u32; 2],
    revision: u64,
}

#[derive(Clone, Copy)]
struct ImageStamp { source: FrameStamp, timestamp_ns: i64 }
struct Packet { image: ImageStamp, bytes: Vec<u8> }
struct Configuration { stream: StreamInfo, codec: Codec, initialization: Vec<u8> }
struct Control {
    revision: u64,
    command: Option<Option<Configuration>>,
    active: Option<StreamId>,
    packets: VecDeque<Packet>,
    events: VecDeque<PcvrVideoEvent>,
    image_timestamps: ImageTimestamps,
}
#[derive(Clone, Copy)]
struct ReleasedFrame { image: ImageStamp, revision: u64, size: [u32; 2], released_at: Instant }

#[derive(Default)]
struct PipelineCounters {
    au_accepted: AtomicU64,
    au_inactive: AtomicU64,
    au_invalid: AtomicU64,
    au_queue_full: AtomicU64,
    au_non_monotonic_accepted: AtomicU64,
    decoded_raw: AtomicU64,
    decoded_replaced: AtomicU64,
    decoded_reordered: AtomicU64,
    codec_skipped_inputs: AtomicU64,
    surface_released: AtomicU64,
    surface_latched: AtomicU64,
    surface_waits: AtomicU64,
    surface_busy: AtomicU64,
}

struct Shared {
    stop: AtomicBool,
    // Zero while the decoder is closed. A revision uniquely identifies the
    // codec configuration, including a replacement within the same stream.
    active_revision: AtomicU64,
    control: Mutex<Control>,
    // Only one SurfaceTexture frame may be released but not yet latched. Do
    // not clear this on configure: the EGL owner must first drain the old image.
    surface_pending: Mutex<Option<ReleasedFrame>>,
    counters: PipelineCounters,
}
impl Shared {
    fn retire_surface_pending(&self, image_ns: i64) {
        if let Ok(mut slot) = self.surface_pending.try_lock() {
            if slot.as_ref().is_some_and(|frame| frame.image.timestamp_ns == image_ns) {
                slot.take();
            }
        }
    }

    fn emit(&self, revision: u64, event: PcvrVideoEvent) -> Result<()> {
        let mut control = self.control.lock().unwrap();
        if control.revision != revision { return Ok(()); }
        if control.events.len() >= MAX_EVENTS {
            self.active_revision.store(0, Ordering::Release);
            control.active = None;
            control.packets.clear();
            control.command = Some(None);
            control.events.clear();
            control.events.push_back(PcvrVideoEvent::Fault("PCVR video event consumer overflow; decoder stopped".into()));
            bail!("PCVR video event consumer overflow");
        }
        control.events.push_back(event);
        Ok(())
    }
    fn fail(&self, error: String) {
        self.fail_revision(None, PcvrVideoEvent::Fault(error));
    }
    fn fail_revision(&self, revision: Option<u64>, event: PcvrVideoEvent) {
        let mut control = self.control.lock().unwrap();
        // Hardware discovery/start can overlap a newer configure command.
        // Failure of the obsolete attempt must not erase that newer request.
        if revision.is_some_and(|revision| revision != control.revision) { return; }
        self.active_revision.store(0, Ordering::Release);
        control.active = None;
        control.packets.clear();
        control.command = Some(None);
        if control.events.len() >= MAX_EVENTS { control.events.clear(); }
        control.events.push_back(event);
    }
    fn push(&self, frame: CompressedFrame<'_>) -> bool {
        let revision = self.active_revision.load(Ordering::Acquire);
        if revision == 0 || self.stop.load(Ordering::Acquire) {
            self.counters.au_inactive.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let Ok(ns) = exact_timestamp_ns(frame.stamp.target_timestamp()) else {
            self.counters.au_invalid.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        if frame.payload.is_empty() || frame.payload.len() > MAX_AU {
            self.counters.au_invalid.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        // ALVR invokes this on its video receiver. A brief bookkeeping lock
        // collision is not a full decoder queue and must not trigger IDR.
        // Copy before the lock so the EGL and codec threads never wait for it.
        let bytes = frame.payload.to_vec();
        let mut control = self.control.lock().unwrap();
        if self.active_revision.load(Ordering::Acquire) != revision || control.active != Some(frame.stamp.stream) {
            self.counters.au_inactive.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        if control.packets.len() >= MAX_COMPRESSED {
            self.counters.au_queue_full.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let Some((timestamp_ns, non_monotonic_source)) = control.image_timestamps.accept(ns) else {
            self.counters.au_invalid.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        // Preserve access-unit order. A reused pose stamp does not imply a
        // repeated bitstream frame or make its prediction dependencies optional.
        control.packets.push_back(Packet { image: ImageStamp { source: frame.stamp, timestamp_ns }, bytes });
        if non_monotonic_source {
            self.counters.au_non_monotonic_accepted.fetch_add(1, Ordering::Relaxed);
        }
        self.counters.au_accepted.fetch_add(1, Ordering::Relaxed);
        true
    }
}

struct NativeWindow(*mut c_void);
// ANativeWindow is acquired once and producer access belongs to one codec
// worker. Java Surface/SurfaceTexture outlive that worker's join.
unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}
impl Drop for NativeWindow { fn drop(&mut self) { unsafe { ANativeWindow_release(self.0); } } }

/// Construction/latching/destruction require the root renderer's current EGL
/// context. configure/stop only publish commands; codec teardown is on worker.
pub struct PcvrVideo {
    vm: Arc<JavaVM>,
    surface_texture: GlobalRef,
    surface: GlobalRef,
    transform_array: GlobalRef,
    _window: Arc<NativeWindow>,
    texture: glow::Texture,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    latched: Option<LatchedFrame>,
    last_pipeline_log: Instant,
    destroyed: bool,
}
impl PcvrVideo {
    pub fn new(gl: &glow::Context, app: &AndroidApp) -> Result<Self> {
        // AndroidApp owns the VM; this wrapper never calls DestroyJavaVM.
        let vm = Arc::new(unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?);
        let mut env = vm.get_env()?;
        let texture = unsafe { gl.create_texture().map_err(anyhow::Error::msg)? };
        let setup = (|| -> Result<_> {
            unsafe {
                gl.bind_texture(EXTERNAL_OES, Some(texture));
                for (key, value) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                    (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                    gl.tex_parameter_i32(EXTERNAL_OES, key, value as i32);
                }
                gl.bind_texture(EXTERNAL_OES, None);
            }
            env.with_local_frame(8, |env| -> jni::errors::Result<_> {
                let st = env.new_object("android/graphics/SurfaceTexture", "(I)V", &[JValue::Int(texture.0.get() as i32)])?;
                let surface = env.new_object("android/view/Surface", "(Landroid/graphics/SurfaceTexture;)V", &[JValue::Object(&st)])?;
                let transform = env.new_float_array(16)?;
                Ok((env.new_global_ref(st)?, env.new_global_ref(surface)?, env.new_global_ref(transform)?))
            }).map_err(Into::into)
        })();
        let (surface_texture, surface, transform_array) = match setup {
            Ok(value) => value,
            Err(error) => { unsafe { gl.delete_texture(texture); } clear_exception(&mut env); return Err(error); }
        };
        let native = unsafe { ANativeWindow_fromSurface(env.get_native_interface(), surface.as_obj().as_raw()) };
        if native.is_null() {
            let _ = env.call_method(surface.as_obj(), "release", "()V", &[]);
            let _ = env.call_method(surface_texture.as_obj(), "release", "()V", &[]);
            unsafe { gl.delete_texture(texture); }
            bail!("PCVR ANativeWindow_fromSurface returned null");
        }
        let window = Arc::new(NativeWindow(native));
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), active_revision: AtomicU64::new(0),
            control: Mutex::new(Control { revision: 0, command: None, active: None, packets: VecDeque::new(),
                events: VecDeque::new(), image_timestamps: ImageTimestamps::default() }), surface_pending: Mutex::new(None),
            counters: PipelineCounters::default() });
        let worker_shared = Arc::clone(&shared);
        let worker_vm = Arc::clone(&vm);
        let worker_window = Arc::clone(&window);
        let worker = thread::Builder::new().name("pcvr-codec".into()).spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                codec_worker(&worker_shared, &worker_vm, &worker_window);
            }));
            if outcome.is_err() { worker_shared.fail("PCVR codec worker panicked".into()); }
        });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                let _ = env.call_method(surface.as_obj(), "release", "()V", &[]);
                let _ = env.call_method(surface_texture.as_obj(), "release", "()V", &[]);
                unsafe { gl.delete_texture(texture); }
                return Err(error.into());
            }
        };
        drop(env);
        Ok(Self { vm, surface_texture, surface, transform_array, _window: window, texture, shared,
            worker: Some(worker), latched: None, last_pipeline_log: Instant::now(), destroyed: false })
    }

    /// The receiver copies one bounded access unit and briefly locks queue
    /// bookkeeping. It never calls MediaCodec/JNI or waits for codec output.
    pub fn sink(&self) -> Box<CompressedSink> {
        let shared = Arc::clone(&self.shared);
        Box::new(move |frame| shared.push(frame))
    }

    /// Publish a decoder configuration. Call acknowledge_decoder_ready only
    /// upon the matching DecoderReady event, never merely after this returns.
    pub fn configure(&self, stream: StreamInfo, codec: Codec, initialization: Vec<u8>) -> Result<()> {
        ensure!(initialization.len() <= 64 * 1024, "PCVR CSD exceeds 64 KiB");
        encoded_size(&stream)?;
        let mut control = self.shared.control.lock().unwrap();
        self.shared.active_revision.store(0, Ordering::Release);
        control.revision = control.revision.checked_add(1).context("PCVR revision exhausted")?;
        control.active = None; control.packets.clear(); control.events.clear();
        control.image_timestamps.reset_source_history();
        control.command = Some(Some(Configuration { stream, codec, initialization }));
        Ok(())
    }

    pub fn stop(&self) {
        let mut control = self.shared.control.lock().unwrap();
        self.shared.active_revision.store(0, Ordering::Release);
        control.revision = control.revision.saturating_add(1);
        control.active = None; control.packets.clear(); control.events.clear(); control.command = Some(None);
    }
    pub fn poll_event(&self) -> Option<PcvrVideoEvent> {
        self.shared.control.try_lock().ok()?.events.pop_front()
    }

    /// EGL owner only, once per frame even when not drawing PCVR. A successful
    /// MediaCodec release does NOT prove SurfaceTexture availability: retry
    /// updateTexImage on later frames until getTimestamp matches exactly.
    pub fn poll_latch(&mut self) -> Result<Option<LatchedFrame>> {
        self.log_pipeline();
        let pending = match self.shared.surface_pending.try_lock() {
            Ok(slot) => *slot,
            Err(_) => {
                self.shared.counters.surface_busy.fetch_add(1, Ordering::Relaxed);
                return Ok(None);
            }
        };
        let Some(pending) = pending else { return Ok(None); };
        let mut env = self.vm.get_env()?;
        let result = (|| -> Result<Option<LatchedFrame>> {
            env.call_method(self.surface_texture.as_obj(), "updateTexImage", "()V", &[])?;
            let ns = env.call_method(self.surface_texture.as_obj(), "getTimestamp", "()J", &[])?.j()?;
            // updateTexImage may already have changed the texture. Never keep
            // an old pose attached to new pixels, including on mutex contention.
            if self.latched.is_some_and(|frame| frame.image_timestamp_ns != ns) {
                self.latched = None;
            }
            if ns != pending.image.timestamp_ns {
                // A stopped/replaced producer may cancel its queued image.
                // It has no pose worth recovering: the owner has attempted
                // the drain, so retire this obsolete barrier without waiting
                // for a timestamp that can no longer be delivered. New-stream
                // images still require an exact timestamp match below.
                if self.shared.active_revision.load(Ordering::Acquire) != pending.revision {
                        self.shared.retire_surface_pending(pending.image.timestamp_ns);
                    self.latched = None;
                    return Ok(None);
                }
                self.shared.counters.surface_waits.fetch_add(1, Ordering::Relaxed);
                ensure!(pending.released_at.elapsed() < Duration::from_secs(2), "PCVR SurfaceTexture failed to latch pending timestamp");
                return Ok(None);
            }
            let array: &JFloatArray = self.transform_array.as_obj().into();
            env.call_method(self.surface_texture.as_obj(), "getTransformMatrix", "([F)V", &[JValue::Object(array.as_ref())])?;
            let mut transform = [0.0; 16];
            env.get_float_array_region(array, 0, &mut transform)?;
            ensure!(transform.iter().all(|v| v.is_finite()), "PCVR SurfaceTexture transform is nonfinite");
            let active = self.shared.active_revision.load(Ordering::Acquire) == pending.revision;
            // Acknowledge only after an actual matching latch, valid or stale.
            // Native consumer fences protect reuse; no glFinish is involved.
            self.shared.retire_surface_pending(pending.image.timestamp_ns);
            if !active { self.latched = None; return Ok(None); }
            let frame = LatchedFrame { stamp: pending.image.source, image_timestamp_ns: ns,
                texture: self.texture, transform, size: pending.size, revision: pending.revision };
            let already_latched = self.latched.is_some_and(|previous| previous.image_timestamp_ns == ns);
            self.latched = Some(frame);
            if !already_latched { self.shared.counters.surface_latched.fetch_add(1, Ordering::Relaxed); }
            Ok((!already_latched).then_some(frame))
        })();
        if result.is_err() { clear_exception(&mut env); self.shared.fail("PCVR SurfaceTexture latch failed".into()); self.latched = None; }
        result
    }

    pub fn frame(&self) -> Option<LatchedFrame> {
        let frame = self.latched?;
        (self.shared.active_revision.load(Ordering::Acquire) == frame.revision).then_some(frame)
    }

    fn log_pipeline(&mut self) {
        let revision = self.shared.active_revision.load(Ordering::Acquire);
        if revision == 0 || self.last_pipeline_log.elapsed() < Duration::from_secs(2) { return; }
        self.last_pipeline_log = Instant::now();
        let c = &self.shared.counters;
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        crate::log_message(4, &format!(
            "PCVR pipeline rev={revision} au_accepted={} au_inactive={} au_invalid={} au_queue_full={} au_non_monotonic_accepted={} decoded_raw={} decoded_replaced={} decoded_reordered={} codec_skipped_inputs={} surface_released={} surface_latched={} surface_waits={} surface_busy={}",
            read(&c.au_accepted), read(&c.au_inactive), read(&c.au_invalid), read(&c.au_queue_full),
            read(&c.au_non_monotonic_accepted), read(&c.decoded_raw), read(&c.decoded_replaced), read(&c.decoded_reordered),
            read(&c.codec_skipped_inputs),
            read(&c.surface_released), read(&c.surface_latched), read(&c.surface_waits), read(&c.surface_busy),
        ));
    }

    /// Blocking finalization outside the XR frame loop, before EGL/JNI owner
    /// destruction. Join producer first, then abandon SurfaceTexture consumer.
    pub fn destroy(&mut self, gl: &glow::Context) {
        if self.destroyed { return; }
        self.join_worker();
        if let Ok(mut env) = self.vm.get_env() {
            let _ = env.call_method(self.surface.as_obj(), "release", "()V", &[]);
            let _ = env.call_method(self.surface_texture.as_obj(), "release", "()V", &[]);
            clear_exception(&mut env);
        }
        self.shared.surface_pending.lock().unwrap().take();
        unsafe { gl.delete_texture(self.texture); }
        self.destroyed = true; self.latched = None;
    }
    fn join_worker(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.active_revision.store(0, Ordering::Release);
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}
impl Drop for PcvrVideo {
    fn drop(&mut self) {
        // Prevent use-after-free even if the owner forgot destroy. GL deletion
        // still requires explicit destroy on the current owner context.
        self.join_worker();
        if !self.destroyed {
            if let Ok(mut env) = self.vm.get_env() {
                let _ = env.call_method(self.surface.as_obj(), "release", "()V", &[]);
                let _ = env.call_method(self.surface_texture.as_obj(), "release", "()V", &[]);
                clear_exception(&mut env);
            }
        }
    }
}

fn clear_exception(env: &mut jni::JNIEnv<'_>) {
    if env.exception_check().unwrap_or(false) { let _ = env.exception_describe(); let _ = env.exception_clear(); }
}

fn exact_timestamp_ns(timestamp: Duration) -> Result<i64> {
    let ns = timestamp.as_nanos();
    ensure!(ns > 0 && ns <= i64::MAX as u128, "invalid ALVR nanosecond timestamp");
    Ok(ns as i64)
}

fn encoded_size(stream: &StreamInfo) -> Result<[u32; 2]> {
    let width = stream.view_resolution[0].checked_mul(2).context("PCVR stereo width overflow")?;
    let height = stream.view_resolution[1];
    ensure!(width > 0 && height > 0 && width <= 8192 && height <= 8192, "invalid PCVR SBS dimensions");
    ensure!(stream.refresh_rate_hint.is_finite() && (1.0..=120.0).contains(&stream.refresh_rate_hint), "invalid PCVR refresh rate");
    Ok([width, height])
}

fn codec_worker(shared: &Shared, vm: &JavaVM, window: &NativeWindow) {
    let mut decoder: Option<Decoder> = None;
    let mut packet: Option<Packet> = None;
    let mut revision = 0;
    while !shared.stop.load(Ordering::Acquire) {
        let command = { let mut control = shared.control.lock().unwrap();
            control.command.take().map(|command| (control.revision, command)) };
        if let Some((next_revision, command)) = command {
            decoder.take(); packet.take(); revision = next_revision;
            if let Some(configuration) = command {
                let stream = configuration.stream.id;
                match Decoder::new(window, vm, configuration) {
                    Ok(created) => {
                        let mut control = shared.control.lock().unwrap();
                        if control.revision == revision && !shared.stop.load(Ordering::Acquire) {
                            control.active = Some(stream);
                            shared.active_revision.store(revision, Ordering::Release);
                            let ready = PcvrVideoEvent::DecoderReady { stream, component: created.component.clone(), size: created.size };
                            drop(control);
                            if let Err(error) = shared.emit(revision, ready) { shared.fail_revision(Some(revision), PcvrVideoEvent::Fault(format!("{error:#}"))); }
                            else { decoder = Some(created); }
                        }
                    }
                    Err(error) => shared.fail_revision(Some(revision), PcvrVideoEvent::Fault(format!("PCVR decoder configure: {error:#}"))),
                }
            } else { let _ = shared.emit(revision, PcvrVideoEvent::Stopped); }
        }
        if let Some(codec) = decoder.as_mut() {
            let result = (|| -> Result<()> {
                codec.drain(shared, revision)?;
                if codec.stamps.is_empty() && packet.is_none() {
                    codec.last_progress = Instant::now();
                }
                if packet.is_none() {
                    let mut control = shared.control.lock().unwrap();
                    if control.revision == revision { packet = control.packets.pop_front(); }
                }
                if let Some(pending) = packet.as_ref() {
                    if codec.queue(pending)? { packet.take(); }
                }
                Ok(())
            })();
            let failure = match result {
                Err(error) => Some(PcvrVideoEvent::Fault(format!("PCVR decoder: {error:#}"))),
                Ok(()) if codec.last_progress.elapsed() > Duration::from_secs(2)
                    && (!codec.stamps.is_empty() || packet.is_some()) => Some(PcvrVideoEvent::Stalled),
                Ok(()) => None,
            };
            if let Some(event) = failure {
                decoder.take(); packet.take(); shared.fail_revision(Some(revision), event);
            }
        }
        thread::sleep(RETRY);
    }
    decoder.take();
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
    fn AMediaFormat_setInt64(format: *mut c_void, key: *const c_char, value: i64);
    fn AMediaFormat_setFloat(format: *mut c_void, key: *const c_char, value: f32);
    fn AMediaFormat_setBuffer(format: *mut c_void, key: *const c_char, data: *const c_void, size: usize);
    fn AMediaFormat_getInt32(format: *mut c_void, key: *const c_char, value: *mut i32) -> bool;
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
    fn AMediaCodec_releaseOutputBufferAtTime(codec: *mut c_void, index: usize, timestamp_ns: i64) -> i32;
    fn AMediaCodec_getOutputFormat(codec: *mut c_void) -> *mut c_void;
}
#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut jni::sys::JNIEnv, surface: jni::sys::jobject) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
}

struct Format(*mut c_void);
impl Drop for Format { fn drop(&mut self) { if !self.0.is_null() { unsafe { AMediaFormat_delete(self.0); } } } }
impl Format {
    fn int(&self, key: &CStr) -> Option<i32> {
        let mut value = 0;
        unsafe { AMediaFormat_getInt32(self.0, key.as_ptr(), &mut value) }.then_some(value)
    }
}
struct Decoder {
    pointer: *mut c_void, started: bool, stream: StreamId, component: String,
    size: [u32; 2], stamps: VecDeque<ImageStamp>, newest: Option<(usize, ImageStamp)>,
    latest_output_ns: i64, last_progress: Instant,
    format_validated: bool,
}
impl Decoder {
    fn new(window: &NativeWindow, vm: &JavaVM, configuration: Configuration) -> Result<Self> {
        let Configuration { stream, codec, initialization } = configuration;
        let size = encoded_size(&stream)?;
        let mime = match codec { Codec::Av1 => c"video/av01", Codec::Hevc => c"video/hevc", Codec::H264 => c"video/avc" };
        let (component, low_latency) = select_decoder(vm, mime.to_str()?, size, stream.refresh_rate_hint)?;
        let component_c = CString::new(component.as_str())?;
        let pointer = unsafe { AMediaCodec_createCodecByName(component_c.as_ptr()) };
        ensure!(!pointer.is_null(), "cannot create verified hardware decoder {component}");
        let mut decoder = Self { pointer, started: false, stream: stream.id, component,
            size, stamps: VecDeque::new(), newest: None, latest_output_ns: 0,
            last_progress: Instant::now(), format_validated: false };
        unsafe {
            let mut name = ptr::null_mut();
            check(AMediaCodec_getName(pointer, &mut name), "get hardware decoder name")?;
            ensure!(!name.is_null(), "hardware decoder has no name");
            let actual = CStr::from_ptr(name).to_string_lossy().into_owned();
            AMediaCodec_releaseName(pointer, name);
            ensure!(actual == decoder.component, "created codec differs from verified hardware component");
            let format = Format(AMediaFormat_new());
            ensure!(!format.0.is_null(), "cannot allocate PCVR MediaFormat");
            AMediaFormat_setString(format.0, c"mime".as_ptr(), mime.as_ptr());
            for (key, value) in [(c"width", size[0] as i32), (c"height", size[1] as i32),
                (c"max-input-size", MAX_AU as i32), (c"priority", 0), (c"allow-frame-drop", 0),
                (c"frame-rate", stream.refresh_rate_hint.round() as i32)] {
                AMediaFormat_setInt32(format.0, key.as_ptr(), value);
            }
            AMediaFormat_setFloat(format.0, c"operating-rate".as_ptr(), stream.refresh_rate_hint);
            if low_latency { AMediaFormat_setInt32(format.0, c"low-latency".as_ptr(), 1); }
            for option in &stream.decoder_options {
                // These keys are invariants of our exact-stamp/surface path.
                ensure!(!["mime", "width", "height", "max-input-size", "allow-frame-drop", "color-format"].contains(&option.key.as_str())
                    && !option.key.starts_with("csd-"), "reserved PCVR MediaCodec option {}", option.key);
                let key = CString::new(option.key.as_str())?;
                match option.kind {
                    DecoderOptionKind::Int32 => AMediaFormat_setInt32(format.0, key.as_ptr(), option.value.parse()?),
                    DecoderOptionKind::Int64 => AMediaFormat_setInt64(format.0, key.as_ptr(), option.value.parse()?),
                    DecoderOptionKind::Float => {
                        let value: f32 = option.value.parse()?; ensure!(value.is_finite(), "nonfinite MediaCodec option");
                        AMediaFormat_setFloat(format.0, key.as_ptr(), value);
                    }
                    DecoderOptionKind::String => {
                        let value = CString::new(option.value.as_str())?;
                        AMediaFormat_setString(format.0, key.as_ptr(), value.as_ptr());
                    }
                }
            }
            // Unlike desktop av1C, ALVR commonly negotiates empty AV1 CSD.
            // Omitting csd-0 lets the first in-band sequence header initialize it.
            for (key, data) in codec_data(codec, &initialization)? {
                AMediaFormat_setBuffer(format.0, key.as_ptr(), data.as_ptr().cast(), data.len());
            }
            check(AMediaCodec_configure(pointer, format.0, window.0, ptr::null_mut(), 0), "configure PCVR SurfaceTexture decoder")?;
            check(AMediaCodec_start(pointer), "start PCVR hardware decoder")?;
            decoder.started = true;
        }
        Ok(decoder)
    }

    fn queue(&mut self, packet: &Packet) -> Result<bool> {
        if self.stamps.len() >= MAX_STAMPS { return Ok(false); }
        let index = unsafe { AMediaCodec_dequeueInputBuffer(self.pointer, 0) };
        if index == -1 { return Ok(false); }
        ensure!(index >= 0, "dequeue PCVR input failed: {index}");
        ensure!(packet.image.source.stream == self.stream, "invalid PCVR input stream");
        unsafe {
            let mut capacity = 0;
            let destination = AMediaCodec_getInputBuffer(self.pointer, index as usize, &mut capacity);
            ensure!(!destination.is_null() && packet.bytes.len() <= capacity, "PCVR AU exceeds codec input capacity");
            ptr::copy_nonoverlapping(packet.bytes.as_ptr(), destination, packet.bytes.len());
            // Keep every bit of the local image identity in the codec PTS.
            check(AMediaCodec_queueInputBuffer(self.pointer, index as usize, 0, packet.bytes.len(), packet.image.timestamp_ns as u64, 0), "queue PCVR AU")?;
        }
        self.stamps.push_back(packet.image);
        Ok(true)
    }

    fn drain(&mut self, shared: &Shared, revision: u64) -> Result<()> {
        for _ in 0..16 {
            let mut info = BufferInfo::default();
            let index = unsafe { AMediaCodec_dequeueOutputBuffer(self.pointer, &mut info, 0) };
            if index >= 0 {
                if info.flags & 2 != 0 {
                    check(unsafe { AMediaCodec_releaseOutputBuffer(self.pointer, index as usize, false) }, "release PCVR codec config")?;
                    continue;
                }
                if !self.format_validated { self.output_format(shared, revision)?; }
                let output_ns = info.presentation_time_us;
                if (1..=self.latest_output_ns).contains(&output_ns) {
                    // A late output can correspond to a mapping retired when a
                    // newer image arrived. It can no longer be presented.
                    check(unsafe { AMediaCodec_releaseOutputBuffer(self.pointer, index as usize, false) }, "discard reordered PCVR image")?;
                    self.last_progress = Instant::now();
                    shared.counters.decoded_raw.fetch_add(1, Ordering::Relaxed);
                    shared.counters.decoded_reordered.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let Some((image, skipped)) = retire_completed(&mut self.stamps, output_ns, |image| image.timestamp_ns) else {
                    let _ = unsafe { AMediaCodec_releaseOutputBuffer(self.pointer, index as usize, false) };
                    bail!("PCVR decoder returned unknown timestamp {output_ns}");
                };
                if skipped > 0 {
                    shared.counters.codec_skipped_inputs.fetch_add(skipped as u64, Ordering::Relaxed);
                }
                shared.counters.decoded_raw.fetch_add(1, Ordering::Relaxed);
                self.last_progress = Instant::now();
                shared.emit(revision, PcvrVideoEvent::DecodedReady(image.source))?;
                self.latest_output_ns = output_ns;
                if let Some((older, _)) = self.newest.take() {
                    check(unsafe { AMediaCodec_releaseOutputBuffer(self.pointer, older, false) }, "discard older decoded PCVR image")?;
                    shared.counters.decoded_replaced.fetch_add(1, Ordering::Relaxed);
                }
                self.newest = Some((index as usize, image));
            } else if index == -2 {
                self.output_format(shared, revision)?;
            } else if index == -3 { continue; }
            else if index == -1 { break; }
            else { bail!("dequeue PCVR output failed: {index}"); }
        }
        if self.newest.is_some() {
            let mut pending = shared.surface_pending.lock().unwrap();
            if pending.is_none() {
                let (index, image) = self.newest.take().unwrap();
                *pending = Some(ReleasedFrame { image, revision, size: self.size, released_at: Instant::now() });
                let status = unsafe { AMediaCodec_releaseOutputBufferAtTime(self.pointer, index, image.timestamp_ns) };
                if status != 0 { pending.take(); }
                check(status, "release PCVR output with exact ns timestamp")?;
                shared.counters.surface_released.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    fn output_format(&mut self, shared: &Shared, revision: u64) -> Result<()> {
        let format = Format(unsafe { AMediaCodec_getOutputFormat(self.pointer) });
        ensure!(!format.0.is_null(), "missing PCVR output format");
        let width = format.int(c"width").context("PCVR output width absent")?;
        let height = format.int(c"height").context("PCVR output height absent")?;
        ensure!(width > 0 && height > 0 && width <= 8192 && height <= 8192, "invalid PCVR output bounds");
        let crop = [format.int(c"crop-left").unwrap_or(0), format.int(c"crop-top").unwrap_or(0),
            format.int(c"crop-right").unwrap_or(width - 1), format.int(c"crop-bottom").unwrap_or(height - 1)];
        ensure!(crop[0] >= 0 && crop[1] >= 0 && crop[2] >= crop[0] && crop[3] >= crop[1]
            && crop[2] < width && crop[3] < height, "invalid PCVR output crop");
        let visible = [(crop[2] - crop[0] + 1) as u32, (crop[3] - crop[1] + 1) as u32];
        ensure!(visible == self.size, "PCVR decoder visible dimensions {:?} differ from negotiated {:?}", visible, self.size);
        let color = format.int(c"color-format");
        ensure!(color != Some(54), "PCVR P010 output unsupported by this 8-bit prototype");
        self.format_validated = true;
        shared.emit(revision, PcvrVideoEvent::OutputFormat { stream: self.stream, size: visible, crop, color_format: color })
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            if let Some((index, _)) = self.newest.take() { let _ = AMediaCodec_releaseOutputBuffer(self.pointer, index, false); }
            if self.started { let _ = AMediaCodec_stop(self.pointer); }
            let _ = AMediaCodec_delete(self.pointer);
        }
    }
}

fn check(status: i32, operation: &str) -> Result<()> {
    ensure!(status == 0, "{operation}: MediaCodec status {status}"); Ok(())
}

fn select_decoder(vm: &JavaVM, mime: &str, size: [u32; 2], fps: f32) -> Result<(String, bool)> {
    let mut env = vm.attach_current_thread()?;
    let result = env.with_local_frame(16, |env| -> jni::errors::Result<Vec<(String, bool)>> {
        let list = env.new_object("android/media/MediaCodecList", "(I)V", &[JValue::Int(1)])?;
        let codecs = JObjectArray::from(env.call_method(list, "getCodecInfos", "()[Landroid/media/MediaCodecInfo;", &[])?.l()?);
        let mut candidates = Vec::new();
        for index in 0..env.get_array_length(&codecs)? {
            let candidate = env.with_local_frame(24, |env| -> jni::errors::Result<Option<(String, bool)>> {
                let info = env.get_object_array_element(&codecs, index)?;
                if env.call_method(&info, "isEncoder", "()Z", &[])?.z()?
                    || !env.call_method(&info, "isHardwareAccelerated", "()Z", &[])?.z()? { return Ok(None); }
                let name = JString::from(env.call_method(&info, "getName", "()Ljava/lang/String;", &[])?.l()?);
                let name: String = env.get_string(&name)?.into();
                if name.contains(".secure") { return Ok(None); }
                let types = JObjectArray::from(env.call_method(&info, "getSupportedTypes", "()[Ljava/lang/String;", &[])?.l()?);
                let mut supported = false;
                for type_index in 0..env.get_array_length(&types)? {
                    let value = JString::from(env.get_object_array_element(&types, type_index)?);
                    let value_string: String = env.get_string(&value)?.into();
                    supported |= value_string == mime; env.delete_local_ref(value)?;
                }
                if !supported { return Ok(None); }
                let mime = env.new_string(mime)?;
                let caps = env.call_method(&info, "getCapabilitiesForType", "(Ljava/lang/String;)Landroid/media/MediaCodecInfo$CodecCapabilities;", &[JValue::Object(mime.as_ref())])?.l()?;
                let feature = env.new_string("low-latency")?;
                let low_latency = env.call_method(&caps, "isFeatureSupported", "(Ljava/lang/String;)Z", &[JValue::Object(feature.as_ref())])?.z()?;
                let video = env.call_method(&caps, "getVideoCapabilities", "()Landroid/media/MediaCodecInfo$VideoCapabilities;", &[])?.l()?;
                if !env.call_method(video, "areSizeAndRateSupported", "(IID)Z", &[JValue::Int(size[0] as i32), JValue::Int(size[1] as i32), JValue::Double(f64::from(fps))])?.z()? { return Ok(None); }
                Ok(Some((name, low_latency)))
            })?;
            if let Some(candidate) = candidate { candidates.push(candidate); }
        }
        Ok(candidates)
    });
    if result.is_err() { clear_exception(&mut env); }
    let mut candidates = result?;
    candidates.sort_by_key(|(name, low_latency)| (!*low_latency, !name.contains("low_latency"), name.clone()));
    candidates.into_iter().next().context("no non-secure hardware decoder supports PCVR codec/size/rate")
}

fn codec_data(codec: Codec, initialization: &[u8]) -> Result<Vec<(&'static CStr, Vec<u8>)>> {
    if codec == Codec::Av1 {
        if initialization.is_empty() { return Ok(Vec::new()); }
        ensure!(initialization.len() >= 4 && initialization[0] == 0x81 && initialization[3] & 0xe0 == 0
            && av1_sequence_header(&initialization[4..]).is_some(), "nonempty AV1 initialization must contain av1C and a valid sequence header OBU");
        return Ok(vec![(c"csd-0", initialization.to_vec())]);
    }
    let mut parameter_sets = [Vec::new(), Vec::new(), Vec::new()];
    for unit in annex_b_units(initialization) {
        if unit.is_empty() { continue; }
        let kind = if codec == Codec::H264 { unit[0] & 31 } else { (unit[0] >> 1) & 63 };
        let slot = match (codec, kind) { (Codec::H264, 7) => Some(0), (Codec::H264, 8) => Some(1),
            (Codec::Hevc, 32) => Some(0), (Codec::Hevc, 33) => Some(1), (Codec::Hevc, 34) => Some(2), _ => None };
        if let Some(slot) = slot { parameter_sets[slot].extend_from_slice(&[0, 0, 0, 1]); parameter_sets[slot].extend_from_slice(unit); }
    }
    if codec == Codec::H264 {
        ensure!(!parameter_sets[0].is_empty() && !parameter_sets[1].is_empty(), "AVC CSD lacks SPS/PPS");
        Ok(vec![(c"csd-0", std::mem::take(&mut parameter_sets[0])), (c"csd-1", std::mem::take(&mut parameter_sets[1]))])
    } else {
        ensure!(parameter_sets.iter().all(|set| !set.is_empty()), "HEVC CSD lacks VPS/SPS/PPS");
        Ok(vec![(c"csd-0", parameter_sets.concat())])
    }
}

fn annex_b_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new(); let mut cursor = 0;
    while cursor + 3 <= data.len() {
        let prefix = if data[cursor..].starts_with(&[0, 0, 0, 1]) { 4 }
            else if data[cursor..].starts_with(&[0, 0, 1]) { 3 } else { cursor += 1; continue; };
        starts.push((cursor, cursor + prefix)); cursor += prefix;
    }
    starts.iter().enumerate().map(|(index, &(_, content))| {
        &data[content..starts.get(index + 1).map_or(data.len(), |&(prefix, _)| prefix)]
    }).collect()
}

fn av1_sequence_header(data: &[u8]) -> Option<&[u8]> {
    let mut cursor = 0;
    while cursor < data.len() {
        let start = cursor;
        let header = data[cursor]; cursor += 1;
        if header & 0x81 != 0 || header & 2 == 0 { return None; }
        if header & 4 != 0 { cursor = cursor.checked_add(1)?; }
        let mut size = 0_usize; let mut complete = false;
        for shift in (0..56).step_by(7) {
            let byte = *data.get(cursor)?; cursor += 1;
            size |= ((byte & 127) as usize).checked_shl(shift)?;
            if byte & 128 == 0 { complete = true; break; }
        }
        if !complete { return None; }
        let end = cursor.checked_add(size)?;
        if end > data.len() { return None; }
        if (header >> 3) & 15 == 1 && size > 0 { return Some(&data[start..end]); }
        cursor = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alvr_timestamp_preserves_every_nanosecond_and_checks_signed_range() {
        let ns = 8_765_432_109_876_543_u64;
        assert_eq!(exact_timestamp_ns(Duration::from_nanos(ns)).unwrap(), ns as i64);
        assert_eq!(exact_timestamp_ns(Duration::from_nanos(ns + 1)).unwrap(), ns as i64 + 1);
        assert!(exact_timestamp_ns(Duration::ZERO).is_err());
        assert_eq!(exact_timestamp_ns(Duration::from_nanos(i64::MAX as u64)).unwrap(), i64::MAX);
        assert!(exact_timestamp_ns(Duration::from_nanos(i64::MAX as u64 + 1)).is_err());
    }

    #[test]
    fn empty_av1_csd_is_in_band_initialization_not_a_configuration_failure() {
        assert!(codec_data(Codec::Av1, &[]).unwrap().is_empty());
        assert!(codec_data(Codec::Av1, &[0x0a, 1, 0]).is_err());
        assert!(codec_data(Codec::Av1, &[0x81, 0, 0, 0]).is_err());
        let av1c = [0x81, 0, 0, 0, 0x0a, 1, 0];
        let data = codec_data(Codec::Av1, &av1c).unwrap();
        assert_eq!(data[0].0, c"csd-0");
        assert_eq!(data[0].1, av1c);
        assert!(codec_data(Codec::Av1, &[0x81, 0, 0, 0, 0x0a, 0x80]).is_err());
    }

    #[test]
    fn avc_sps_and_pps_are_separate_csd_with_mixed_annex_b_prefixes() {
        let input = [0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0x11];
        let data = codec_data(Codec::H264, &input).unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0], (c"csd-0", vec![0, 0, 0, 1, 0x67, 0x42]));
        assert_eq!(data[1], (c"csd-1", vec![0, 0, 0, 1, 0x68, 0x11]));
        assert!(codec_data(Codec::H264, &[0, 0, 1, 0x67, 0x42]).is_err());
    }

    #[test]
    fn hevc_requires_all_parameter_sets_in_one_csd() {
        let input = [0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 1, 0, 0, 1, 0x44, 1];
        let data = codec_data(Codec::Hevc, &input).unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].1, [0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1, 0, 0, 0, 1, 0x44, 1]);
        assert!(codec_data(Codec::Hevc, &input[..10]).is_err());
    }
}
