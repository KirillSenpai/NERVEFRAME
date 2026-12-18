// SPDX-License-Identifier: MIT OR Apache-2.0
//! ALVR transport adapter. No decoder, compressed-video queue, OpenXR session,
//! graphics context, app launcher or server configuration writer is included.
//!
//! Lifecycle requests and event consumption are suitable for the XR owner.
//! Forwarding/report methods can lock or write synchronously inside ALVR: call
//! them from a dedicated input/control producer, not a latency-critical render
//! callback. Shutdown/Drop joins the worker before Android context destruction.

pub mod types;
mod lifecycle;
pub use types::{Fov, Hand, HandSkeleton, Motion, Pose, TrackingSample, ValidationError, ViewParams};
use lifecycle::{Action, Reconciler, Requests, PAUSED, RESUMED, SHUTDOWN};

use alvr_client_core::{ClientCapabilities, ClientCoreContext, ClientCoreEvent};
use alvr_common::{glam, DeviceMotion, HAND_LEFT_ID, HAND_RIGHT_ID, HEAD_ID};
use alvr_packets::{ButtonEntry, ButtonValue, FaceData, StreamConfig};
use alvr_session::{CodecType, MediacodecPropType};
use std::{
    collections::VecDeque,
    error::Error,
    fmt,
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

const EVENT_LIMIT: usize = 128;
// Matches the head pose queue in the pinned ALVR client core.
const HEAD_HISTORY_LIMIT: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec { H264, Hevc, Av1 }

fn codec(value: CodecType) -> Codec {
    match value { CodecType::H264 => Codec::H264, CodecType::Hevc => Codec::Hevc, CodecType::AV1 => Codec::Av1 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamId(u64);

/// Exact ALVR target-frame timestamp in the caller's explicitly agreed clock
/// domain. No wall-clock, raw XrTime cast, or PTS conversion is performed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameStamp { pub stream: StreamId, target_timestamp: Duration }
impl FrameStamp { pub fn target_timestamp(self) -> Duration { self.target_timestamp } }

/// Borrowed only for the duration of the callback. Return immediately; false
/// means decoder saturation/failure and lets ALVR request an IDR. Do not retain
/// the slice, block, sleep, perform I/O, or call back into this adapter here.
pub struct CompressedFrame<'a> { pub stamp: FrameStamp, pub payload: &'a [u8] }
pub type CompressedSink = dyn for<'a> FnMut(CompressedFrame<'a>) -> bool + Send + 'static;

#[derive(Clone, Debug)]
pub struct Capabilities {
    pub default_view_resolution: [u32; 2],
    pub refresh_rates: Vec<f32>,
    /// The external sink must also support ALVR's baseline H.264/HEVC paths.
    pub av1: bool,
}

#[derive(Clone, Debug)]
pub struct DecoderOption { pub key: String, pub kind: DecoderOptionKind, pub value: String }
#[derive(Clone, Copy, Debug)]
pub enum DecoderOptionKind { Float, Int32, Int64, String }

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub id: StreamId,
    pub view_resolution: [u32; 2],
    pub refresh_rate_hint: f32,
    /// Configured preference; actual codec is delivered in DecoderConfig.
    pub configured_codec: Codec,
    pub use_full_range: bool,
    pub encoding_gamma: f32,
    pub decoder_options: Vec<DecoderOption>,
}

#[derive(Clone, Debug)]
pub enum Event {
    Ready,
    HudMessage(String),
    StreamingStarted(StreamInfo),
    StreamingStopped,
    DecoderConfig { stream: StreamId, codec: Codec, initialization: Vec<u8> },
    Haptics { hand: Hand, duration: Duration, frequency_hz: f32, amplitude: f32 },
    UnsupportedStream(Vec<&'static str>),
    Fault(&'static str),
}

/// Output view poses are in the tracking reference space, unlike head-local
/// input ViewParams. Render the decoded image using these source poses/FOVs.
#[derive(Clone, Copy, Debug)]
pub struct CompositorView { pub pose_in_tracking_space: Pose, pub fov: Fov }
#[derive(Clone, Copy, Debug)]
pub struct CompositorViews { pub stamp: FrameStamp, pub views: [CompositorView; 2] }

#[derive(Clone, Copy, Debug)]
pub enum TouchInput {
    PrimaryClick(bool), SecondaryClick(bool), PrimaryTouch(bool), SecondaryTouch(bool),
    MenuClick(bool), Trigger(f32), TriggerTouch(bool), Grip(f32),
    Thumbstick([f32; 2]), ThumbstickClick(bool), ThumbstickTouch(bool), ThumbrestTouch(bool),
}

#[derive(Debug)]
pub enum AdapterError {
    Validation(ValidationError), InvalidCapabilities, NotReady, NotStreaming,
    StaleFrame, NonIncreasingTrackingTime, InvalidTouchInput, UnknownInteractionProfile,
    MissingSourcePose,
    WorkerPanicked,
}
impl From<ValidationError> for AdapterError { fn from(value: ValidationError) -> Self { Self::Validation(value) } }
impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self { Self::Validation(e) => e.fmt(f), other => write!(f, "{other:?}") }
    }
}
impl Error for AdapterError {}

struct Gate { stream: AtomicU64, supported: AtomicBool, decoder_ready: AtomicBool, invalid_time: AtomicBool }
impl Gate {
    fn close(&self) { self.decoder_ready.store(false, Ordering::Release); self.supported.store(false, Ordering::Release); }
}
#[derive(Default)]
struct TrackingHistory {
    stream: Option<StreamId>,
    timestamps: VecDeque<u64>,
}
struct Shared {
    lifecycle: Arc<Requests>, stopped: AtomicBool, core: Mutex<Option<Arc<ClientCoreContext>>>,
    events: Mutex<VecDeque<Event>>, wait: Mutex<()>, wake: Condvar,
    gate: Arc<Gate>, tracking: Mutex<TrackingHistory>,
}
impl Shared {
    fn force_pause(&self) {
        self.lifecycle.request(PAUSED);
        self.wake.notify_one();
    }
    fn emit(&self, event: Event) {
        let mut events = self.events.lock().unwrap();
        if matches!(event, Event::Haptics { .. }) && events.len() >= EVENT_LIMIT / 2 {
            // Leave room for stream control. Stale vibration pulses are
            // expendable when the XR owner cannot drain the queue in time.
            return;
        }
        if events.len() >= EVENT_LIMIT {
            self.force_pause();
            events.clear();
            events.push_back(Event::Fault("event consumer overflow; stream paused"));
        } else { events.push_back(event); }
    }
}

pub struct PcvrClient { shared: Arc<Shared>, worker: Option<JoinHandle<()>> }
impl PcvrClient {
    /// Android: call only after android-activity has initialized ndk-context.
    /// Does not connect until request_resume(). The sink is mandatory and is
    /// invoked only after a supported stream and acknowledge_decoder_ready().
    pub fn new(capabilities: Capabilities, mut sink: Box<CompressedSink>) -> Result<Self, AdapterError> {
        if capabilities.default_view_resolution.contains(&0) || capabilities.refresh_rates.is_empty()
            || capabilities.refresh_rates.iter().any(|f| !f.is_finite() || *f <= 0.0 || *f > 240.0) {
            return Err(AdapterError::InvalidCapabilities);
        }
        let gate = Arc::new(Gate { stream: AtomicU64::new(0), supported: AtomicBool::new(false),
            decoder_ready: AtomicBool::new(false), invalid_time: AtomicBool::new(false) });
        let lifecycle = Arc::new(Requests::new());
        let shared = Arc::new(Shared { lifecycle: Arc::clone(&lifecycle), stopped: AtomicBool::new(false),
            core: Mutex::new(None), events: Mutex::new(VecDeque::new()), wait: Mutex::new(()),
            wake: Condvar::new(), gate: Arc::clone(&gate), tracking: Mutex::new(TrackingHistory::default()) });
        let worker_shared = Arc::clone(&shared);
        let worker = thread::spawn(move || {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let core = Arc::new(ClientCoreContext::new(ClientCapabilities {
                    default_view_resolution: glam::UVec2::from_array(capabilities.default_view_resolution),
                    refresh_rates: capabilities.refresh_rates, foveated_encoding: false,
                    encoder_high_profile: true, encoder_10_bits: false, encoder_av1: capabilities.av1,
                    prefer_10bit: false, prefer_full_range: true, preferred_encoding_gamma: 1.0, prefer_hdr: false,
                }));
                // The callback captures only Gate, Requests and the caller's sink, never
                // Shared/Core: the adapter itself introduces no Arc cycle.
                core.set_decoder_input_callback(Box::new(move |timestamp, payload| {
                    if !lifecycle.permits_stream() || !gate.supported.load(Ordering::Acquire)
                        || !gate.decoder_ready.load(Ordering::Acquire) { return false; }
                    if types::validate_timestamp(timestamp).is_err() {
                        lifecycle.request(PAUSED);
                        gate.invalid_time.store(true, Ordering::Release); return false;
                    }
                    sink(CompressedFrame { stamp: FrameStamp { stream: StreamId(gate.stream.load(Ordering::Acquire)), target_timestamp: timestamp }, payload })
                }));
                *worker_shared.core.lock().unwrap() = Some(Arc::clone(&core));
                worker_shared.emit(Event::Ready);
                let mut reconciler = Reconciler::new();
                let mut decoder_config = None;
                loop {
                    match reconciler.next(worker_shared.lifecycle.snapshot()) {
                        Action::Stop => break,
                        action @ Action::Pause { epoch } => {
                            worker_shared.gate.close();
                            decoder_config = None;
                            core.pause();
                            reconciler.completed(action);
                            worker_shared.lifecycle.pause_completed(epoch);
                            // Re-read intent before resuming: a newer pause or
                            // terminal shutdown may have arrived while blocked.
                            continue;
                        }
                        Action::Resume => { core.resume(); reconciler.completed(Action::Resume); }
                        Action::Idle => (),
                    }
                    for _ in 0..EVENT_LIMIT {
                        let Some(event) = core.poll_event() else { break; };
                        handle_event(&worker_shared, event, capabilities.av1, &mut decoder_config);
                    }
                    if worker_shared.gate.invalid_time.swap(false, Ordering::AcqRel) {
                        worker_shared.emit(Event::Fault("invalid ALVR frame timestamp"));
                    }
                    let guard = worker_shared.wait.lock().unwrap();
                    let _ = worker_shared.wake.wait_timeout(guard, Duration::from_millis(10)).unwrap();
                }
                worker_shared.gate.close();
                // Blocking ALVR pause and Core Drop stay on this worker.
                core.pause();
                worker_shared.core.lock().unwrap().take();
                drop(core);
            }));
            worker_shared.gate.close();
            worker_shared.core.lock().unwrap().take();
            if run.is_err() { worker_shared.emit(Event::Fault("ALVR control worker panicked")); }
            worker_shared.stopped.store(true, Ordering::Release);
        });
        Ok(Self { shared, worker: Some(worker) })
    }

    fn request(&self, desired: u8) {
        // Packed intent also latches every required disconnect. Avoid a late
        // gate.close() here racing a worker that already completed reconnect.
        self.shared.lifecycle.request(desired);
        self.shared.wake.notify_one();
    }
    pub fn request_resume(&self) { self.request(RESUMED); }
    pub fn request_pause(&self) { self.request(PAUSED); }
    pub fn request_shutdown(&self) { self.request(SHUTDOWN); }
    pub fn is_stopped(&self) -> bool { self.shared.stopped.load(Ordering::Acquire) }
    /// Nonblocking consumption: None may also mean the event mutex is busy.
    pub fn poll_event(&self) -> Option<Event> { self.shared.events.try_lock().ok()?.pop_front() }

    fn core(&self) -> Result<Arc<ClientCoreContext>, AdapterError> {
        self.shared.core.try_lock().map_err(|_| AdapterError::NotReady)?
            .as_ref().cloned().ok_or(AdapterError::NotReady)
    }
    fn streaming_core(&self) -> Result<Arc<ClientCoreContext>, AdapterError> {
        if !self.shared.lifecycle.permits_stream() || !self.shared.gate.supported.load(Ordering::Acquire) { return Err(AdapterError::NotStreaming); }
        self.core()
    }
    fn check_stamp(&self, stamp: FrameStamp) -> Result<(), AdapterError> {
        if stamp.stream.0 != self.shared.gate.stream.load(Ordering::Acquire)
            || !self.shared.lifecycle.permits_stream()
            || !self.shared.gate.supported.load(Ordering::Acquire) { return Err(AdapterError::StaleFrame); }
        types::validate_timestamp(stamp.target_timestamp)?; Ok(())
    }
    /// Acknowledge only after the external decoder accepted this stream's CSD.
    pub fn acknowledge_decoder_ready(&self, stream: StreamId) -> Result<(), AdapterError> {
        if stream.0 != self.shared.gate.stream.load(Ordering::Acquire)
            || !self.shared.lifecycle.permits_stream()
            || !self.shared.gate.supported.load(Ordering::Acquire) { return Err(AdapterError::StaleFrame); }
        self.shared.gate.decoder_ready.store(true, Ordering::Release); Ok(())
    }
    /// Synchronous ALVR forwarding: dedicated input/control producer only.
    /// The first valid eye geometry is fixed for a stream, since ALVR stores
    /// one global view configuration instead of attaching it to frames.
    /// Repeated initialization for the same stream is idempotent.
    pub fn send_view_params(&self, views: [ViewParams; 2]) -> Result<(), AdapterError> {
        types::validate_views(&views)?;
        let mut history = self.shared.tracking.lock().unwrap();
        let stream = StreamId(self.shared.gate.stream.load(Ordering::Acquire));
        let core = self.streaming_core()?;
        if history.stream == Some(stream) { return Ok(()); }
        core.send_view_params(views.map(|v| alvr_common::ViewParams { pose: to_pose(v.pose), fov: to_fov(v.fov) }));
        history.stream = Some(stream);
        history.timestamps.clear();
        Ok(())
    }
    /// Motion must be sampled at poll_time, not already predicted to display
    /// time. ALVR applies its own prediction. All poses use one tracking space.
    pub fn send_tracking(&self, sample: TrackingSample) -> Result<(), AdapterError> {
        self.send_tracking_with_skeletons(sample, [None, None])
    }
    /// Forward optional left/right bare-hand joints at sample.poll_time.
    /// Joints use OpenXR's 26-joint order and the same tracking reference space
    /// as the head, not wrist-local poses. Controller motion is supplied only
    /// when that controller is active; the pinned core handles legacy hand-root
    /// motion when the peer does not support the multimodal protocol.
    pub fn send_tracking_with_skeletons(
        &self,
        sample: TrackingSample,
        hand_skeletons: [Option<HandSkeleton>; 2],
    ) -> Result<(), AdapterError> {
        types::validate_tracking(&sample)?;
        types::validate_hand_skeletons(&hand_skeletons)?;
        let mut history = self.shared.tracking.lock().unwrap();
        let stream = StreamId(self.shared.gate.stream.load(Ordering::Acquire));
        let core = self.streaming_core()?;
        if history.stream != Some(stream) { return Err(AdapterError::NotReady); }
        let ns = sample.poll_time.as_nanos() as u64;
        if history.timestamps.back().is_some_and(|&old| ns <= old) {
            return Err(AdapterError::NonIncreasingTrackingTime);
        }
        let mut motions = vec![(*HEAD_ID, to_motion(sample.head))];
        if let Some(m) = sample.left { motions.push((*HAND_LEFT_ID, to_motion(m))); }
        if let Some(m) = sample.right { motions.push((*HAND_RIGHT_ID, to_motion(m))); }
        let skeletons = hand_skeletons.map(|hand| hand.map(|joints| joints.map(to_pose)));
        core.send_tracking(sample.poll_time, motions, skeletons, FaceData::default());
        if history.timestamps.len() == HEAD_HISTORY_LIMIT { history.timestamps.pop_front(); }
        history.timestamps.push_back(ns);
        Ok(())
    }
    pub fn send_touch_profiles(&self) -> Result<(), AdapterError> {
        let core = self.streaming_core()?;
        for id in [*HAND_LEFT_ID, *HAND_RIGHT_ID] { core.send_active_interaction_profile(id, *alvr_common::QUEST_CONTROLLER_PROFILE_ID); }
        Ok(())
    }
    pub fn send_interaction_profile(&self, hand: Hand, path: &str) -> Result<(), AdapterError> {
        let id = alvr_common::hash_string(path);
        if !alvr_common::CONTROLLER_PROFILE_INFO.contains_key(&id) { return Err(AdapterError::UnknownInteractionProfile); }
        self.streaming_core()?.send_active_interaction_profile(hand_id(hand), id); Ok(())
    }
    pub fn send_touch_inputs(&self, inputs: &[(Hand, TouchInput)]) -> Result<(), AdapterError> {
        let mut entries = Vec::with_capacity(inputs.len() * 2);
        for &(hand, input) in inputs { touch_entries(hand, input, &mut entries)?; }
        self.streaming_core()?.send_buttons(entries); Ok(())
    }
    pub fn report_frame_decoded(&self, stamp: FrameStamp) -> Result<(), AdapterError> {
        self.check_stamp(stamp)?; self.core()?.report_frame_decoded(stamp.target_timestamp); Ok(())
    }
    pub fn compositor_views(&self, stamp: FrameStamp) -> Result<CompositorViews, AdapterError> {
        // ALVR silently substitutes a fallback pose on a head history miss.
        // Track the same bounded sequence and serialize the short lookup
        // against its writer. The render owner never waits for tracking I/O.
        let history = self.shared.tracking.try_lock().map_err(|_| AdapterError::NotReady)?;
        self.check_stamp(stamp)?;
        if history.stream != Some(stamp.stream)
            || history.timestamps.binary_search(&(stamp.target_timestamp.as_nanos() as u64)).is_err() {
            return Err(AdapterError::MissingSourcePose);
        }
        let views = self.core()?.report_compositor_start(stamp.target_timestamp);
        self.check_stamp(stamp)?;
        Ok(CompositorViews { stamp, views: views.map(|v| CompositorView { pose_in_tracking_space: from_pose(v.pose), fov: from_fov(v.fov) }) })
    }
    pub fn report_submit(&self, stamp: FrameStamp, vsync_queue: Duration) -> Result<(), AdapterError> {
        self.check_stamp(stamp)?; self.core()?.report_submit(stamp.target_timestamp, vsync_queue); Ok(())
    }
    pub fn report_decoder_error(&self, error: &str) -> Result<(), AdapterError> {
        self.shared.gate.decoder_ready.store(false, Ordering::Release);
        self.core()?.report_fatal_decoder_error(error); Ok(())
    }
    /// Blocking finalization. Call outside the XR frame loop, before the
    /// Android Activity/JNI context is released. Drop has the same requirement.
    pub fn shutdown(mut self) -> Result<(), AdapterError> {
        self.request_shutdown();
        self.worker.take().unwrap().join().map_err(|_| AdapterError::WorkerPanicked)
    }
}
impl Drop for PcvrClient {
    fn drop(&mut self) {
        self.request_shutdown();
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

fn handle_event(shared: &Shared, event: ClientCoreEvent, av1: bool, decoder_config: &mut Option<(Codec, Vec<u8>)>) {
    match event {
        ClientCoreEvent::UpdateHudMessage(message) => shared.emit(Event::HudMessage(message)),
        ClientCoreEvent::StreamingStarted(config) => {
            shared.gate.close();
            *decoder_config = None;
            let id = StreamId(shared.gate.stream.fetch_add(1, Ordering::AcqRel) + 1);
            if !shared.lifecycle.permits_stream() { return; }
            let reasons = unsupported(&config);
            if !reasons.is_empty() {
                shared.emit(Event::UnsupportedStream(reasons));
                shared.force_pause();
                return;
            }
            shared.gate.supported.store(true, Ordering::Release);
            shared.emit(Event::StreamingStarted(StreamInfo {
                id, view_resolution: config.negotiated_config.view_resolution.to_array(),
                refresh_rate_hint: config.negotiated_config.refresh_rate_hint,
                configured_codec: codec(config.settings.video.preferred_codec),
                use_full_range: config.negotiated_config.use_full_range,
                encoding_gamma: config.negotiated_config.encoding_gamma,
                decoder_options: config.settings.video.mediacodec_extra_options.iter().map(|(key, prop)| DecoderOption {
                    key: key.clone(), value: prop.value.clone(), kind: match prop.ty {
                        MediacodecPropType::Float => DecoderOptionKind::Float, MediacodecPropType::Int32 => DecoderOptionKind::Int32,
                        MediacodecPropType::Int64 => DecoderOptionKind::Int64, MediacodecPropType::String => DecoderOptionKind::String,
                    },
                }).collect(),
            }));
        }
        ClientCoreEvent::StreamingStopped => {
            shared.gate.close();
            *decoder_config = None;
            shared.emit(Event::StreamingStopped);
        }
        ClientCoreEvent::DecoderConfig { codec: selected, config_nal } => {
            if !shared.lifecycle.permits_stream() || !shared.gate.supported.load(Ordering::Acquire) { return; }
            let selected_codec = codec(selected);
            // ALVR re-sends its configuration on every IDR request. A repeat
            // while MediaCodec starts must not close admission or reset it.
            if let Some((previous_codec, previous_csd)) = decoder_config.as_ref() {
                if *previous_codec == selected_codec && *previous_csd == config_nal { return; }
                shared.gate.close();
                shared.force_pause();
                shared.emit(Event::Fault("decoder configuration changed within a stream; reconnect required"));
                return;
            }
            if selected == CodecType::AV1 && !av1 {
                shared.force_pause(); shared.emit(Event::UnsupportedStream(vec!["AV1 was not advertised"]));
            } else if config_nal.len() > 64 * 1024 {
                shared.force_pause(); shared.emit(Event::Fault("decoder configuration exceeds 64 KiB"));
            } else {
                *decoder_config = Some((selected_codec, config_nal.clone()));
                shared.emit(Event::DecoderConfig { stream: StreamId(shared.gate.stream.load(Ordering::Acquire)), codec: selected_codec, initialization: config_nal });
            }
        }
        ClientCoreEvent::Haptics { device_id, duration, frequency, amplitude } => {
            let hand = if device_id == *HAND_LEFT_ID { Some(Hand::Left) } else if device_id == *HAND_RIGHT_ID { Some(Hand::Right) } else { None };
            if let (Some(hand), Some((frequency_hz, amplitude))) = (hand, types::normalize_haptics(duration, frequency, amplitude)) {
                shared.emit(Event::Haptics { hand, duration, frequency_hz, amplitude });
            }
        }
        ClientCoreEvent::RealTimeConfig(config) => {
            if config.passthrough.is_some() || config.clientside_post_processing.is_some() {
                shared.force_pause(); shared.emit(Event::UnsupportedStream(vec!["real-time passthrough/post-processing"]));
            }
        }
    }
}

fn unsupported(config: &StreamConfig) -> Vec<&'static str> {
    let mut reasons = Vec::new(); let video = &config.settings.video; let n = &config.negotiated_config;
    if n.enable_foveated_encoding { reasons.push("foveated encoding"); }
    if n.enable_hdr { reasons.push("HDR"); }
    if video.encoder_config.server_overrides_use_10bit && video.encoder_config.use_10bit { reasons.push("forced 10-bit encoding"); }
    if video.upscaling.enabled() { reasons.push("upscaling"); }
    if video.clientside_foveation.enabled() { reasons.push("client-side foveation"); }
    if video.clientside_post_processing.enabled() { reasons.push("client-side post-processing"); }
    if video.passthrough.enabled() { reasons.push("passthrough"); }
    if video.force_software_decoder { reasons.push("forced software decoder"); }
    if n.view_resolution.x == 0 || n.view_resolution.y == 0 || !n.refresh_rate_hint.is_finite() || n.refresh_rate_hint <= 0.0
        || !n.encoding_gamma.is_finite() || n.encoding_gamma <= 0.0 { reasons.push("invalid negotiated dimensions/rate/gamma"); }
    reasons
}

fn hand_id(hand: Hand) -> u64 { match hand { Hand::Left => *HAND_LEFT_ID, Hand::Right => *HAND_RIGHT_ID } }
fn to_pose(p: Pose) -> alvr_common::Pose { alvr_common::Pose { orientation: glam::Quat::from_array(p.orientation_xyzw), position: glam::Vec3::from_array(p.position_m) } }
fn from_pose(p: alvr_common::Pose) -> Pose { Pose { orientation_xyzw: p.orientation.to_array(), position_m: p.position.to_array() } }
fn to_motion(m: Motion) -> DeviceMotion { DeviceMotion { pose: to_pose(m.pose), linear_velocity: glam::Vec3::from_array(m.linear_velocity_m_s), angular_velocity: glam::Vec3::from_array(m.angular_velocity_rad_s) } }
fn to_fov(f: Fov) -> alvr_common::Fov { alvr_common::Fov { left: f.left, right: f.right, up: f.up, down: f.down } }
fn from_fov(f: alvr_common::Fov) -> Fov { Fov { left: f.left, right: f.right, up: f.up, down: f.down } }

fn touch_entries(hand: Hand, input: TouchInput, out: &mut Vec<ButtonEntry>) -> Result<(), AdapterError> {
    let prefix = match hand { Hand::Left => "/user/hand/left/input", Hand::Right => "/user/hand/right/input" };
    let mut push = |suffix: &str, value| out.push(ButtonEntry { path_id: alvr_common::hash_string(&format!("{prefix}/{suffix}")), value });
    let primary = if hand == Hand::Left { "x" } else { "a" }; let secondary = if hand == Hand::Left { "y" } else { "b" };
    match input {
        TouchInput::PrimaryClick(v) => push(&format!("{primary}/click"), ButtonValue::Binary(v)),
        TouchInput::SecondaryClick(v) => push(&format!("{secondary}/click"), ButtonValue::Binary(v)),
        TouchInput::PrimaryTouch(v) => push(&format!("{primary}/touch"), ButtonValue::Binary(v)),
        TouchInput::SecondaryTouch(v) => push(&format!("{secondary}/touch"), ButtonValue::Binary(v)),
        TouchInput::MenuClick(v) if hand == Hand::Left => push("menu/click", ButtonValue::Binary(v)),
        TouchInput::Trigger(v) if v.is_finite() && (0.0..=1.0).contains(&v) => push("trigger/value", ButtonValue::Scalar(v)),
        TouchInput::Grip(v) if v.is_finite() && (0.0..=1.0).contains(&v) => push("squeeze/value", ButtonValue::Scalar(v)),
        TouchInput::TriggerTouch(v) => push("trigger/touch", ButtonValue::Binary(v)),
        TouchInput::Thumbstick([x,y]) if x.is_finite() && y.is_finite() && (-1.0..=1.0).contains(&x) && (-1.0..=1.0).contains(&y) => { push("thumbstick/x", ButtonValue::Scalar(x)); push("thumbstick/y", ButtonValue::Scalar(y)); }
        TouchInput::ThumbstickClick(v) => push("thumbstick/click", ButtonValue::Binary(v)),
        TouchInput::ThumbstickTouch(v) => push("thumbstick/touch", ButtonValue::Binary(v)),
        TouchInput::ThumbrestTouch(v) => push("thumbrest/touch", ButtonValue::Binary(v)),
        _ => return Err(AdapterError::InvalidTouchInput),
    }
    Ok(())
}
