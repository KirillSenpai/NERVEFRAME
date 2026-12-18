// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg(target_os = "android")]
#![deny(unsafe_op_in_unsafe_fn)]

use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent};
use anyhow::{Context, Result, bail, ensure};
use openstreamxr_pcvr_client::{
    AdapterError, Capabilities, Event, FrameStamp, PcvrClient, StreamInfo, ViewParams,
};
use openstreamxr_protocol::games::Request;
use openxr as xr;
use std::{
    ffi::{CString, c_char},
    io,
    sync::Arc,
    time::{Duration, Instant},
};

mod cadence;
#[path = "../../../src/game_link.rs"]
mod game_link;
mod input;
#[path = "../../../src/passthrough.rs"]
mod passthrough;
#[path = "../../../src/pcvr_passthrough.rs"]
mod pcvr_passthrough;
#[path = "../../../src/pcvr_video.rs"]
mod pcvr_video;
mod recenter;
mod recovery;
mod renderer;
use game_link::{Delivery, GameLink};
use input::{InputProducer, monotonic_time};
use pcvr_video::{PcvrVideo, PcvrVideoEvent};
use recenter::{Rebase, StageChange, StageChanges};
use recovery::DecoderRecovery;
use renderer::{ChromaKey, Egl, Renderer, VideoColor};

const STEREO: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;
const OPAQUE: xr::EnvironmentBlendMode = xr::EnvironmentBlendMode::OPAQUE;
// Match the floor-level reference space used by the ALVR baseline.
const TRACKING_SPACE: xr::ReferenceSpaceType = xr::ReferenceSpaceType::STAGE;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32;
}

pub(crate) fn log_message(priority: i32, message: &str) {
    if let Ok(message) = CString::new(message) {
        // SAFETY: Both C strings stay alive during the call.
        unsafe {
            __android_log_write(priority, c"OpenStreamXRPCVR".as_ptr(), message.as_ptr());
        }
    }
}

macro_rules! info {
    ($($arg:tt)*) => { log_message(4, &format!($($arg)*)) };
}

#[derive(Default)]
pub struct Activity {
    pub resumed: bool,
    pub window: bool,
    pub destroyed: bool,
}

pub fn poll_android(app: &AndroidApp, life: &mut Activity, timeout: Duration) {
    let mut input_available = false;
    app.poll_events(Some(timeout), |event| {
        if let PollEvent::Main(event) = event {
            match event {
                MainEvent::Resume { .. } => life.resumed = true,
                MainEvent::Pause => life.resumed = false,
                MainEvent::InitWindow { .. } => life.window = true,
                MainEvent::TerminateWindow { .. } => life.window = false,
                MainEvent::Destroy => life.destroyed = true,
                MainEvent::InputAvailable => input_available = true,
                _ => (),
            }
        }
    });
    if input_available && let Ok(mut events) = app.input_events_iter() {
        while events.next(|_| InputStatus::Unhandled) {}
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModeExit {
    Closed,
    Switch,
}

#[cfg(feature = "standalone")]
#[unsafe(no_mangle)]
pub fn android_main(app: AndroidApp) {
    info!("NERVEFRAME PCVR {}", env!("CARGO_PKG_VERSION"));
    let mut life = Activity::default();
    while !life.destroyed && !(life.resumed && life.window) {
        poll_android(&app, &mut life, Duration::from_millis(50));
    }
    if !life.destroyed
        && let Err(error) = run(&app, &mut life, false)
    {
        log_message(6, &format!("Fatal: {error:#}"));
    }
    info!("NERVEFRAME PCVR main exiting");
}

pub fn run_in_app(app: &AndroidApp, life: &mut Activity) -> Result<ModeExit> {
    info!("NERVEFRAME PCVR: hold both thumbstick clicks for 1.25 s to return to Desktop");
    info!("NERVEFRAME PCVR: hold left X + Y for 0.75 s to toggle room passthrough");
    run(app, life, true)
}

fn run(app: &AndroidApp, life: &mut Activity, return_to_desktop: bool) -> Result<ModeExit> {
    // SAFETY: AndroidApp owns the JNI references until native main returns.
    let platform = unsafe { xr::AndroidPlatformInfo::new(app.vm_as_ptr(), app.activity_as_ptr()) };
    let entry = unsafe { xr::Entry::load(&platform) }.context("load OpenXR loader")?;
    let available = entry.enumerate_extensions()?;
    ensure!(
        available.khr_android_create_instance
            && available.khr_opengl_es_enable
            && available.khr_convert_timespec_time
            && available.fb_display_refresh_rate,
        "runtime lacks Android GLES, monotonic clock conversion or refresh enumeration"
    );
    let mut extensions = xr::ExtensionSet::default();
    extensions.khr_android_create_instance = true;
    extensions.khr_opengl_es_enable = true;
    extensions.khr_convert_timespec_time = true;
    extensions.fb_display_refresh_rate = true;
    extensions.fb_passthrough = return_to_desktop && available.fb_passthrough;
    extensions.fb_color_space = available.fb_color_space;
    extensions.ext_hand_tracking = available.ext_hand_tracking;
    extensions.fb_hand_tracking_aim = available.ext_hand_tracking && available.fb_hand_tracking_aim;
    let instance = entry.create_instance(
        &xr::ApplicationInfo {
            application_name: "NERVEFRAME PCVR",
            application_version: 12,
            engine_name: "OpenStreamXR",
            engine_version: 1,
            api_version: xr::Version::new(1, 0, 0),
        },
        &extensions,
        &[],
        &platform,
    )?;
    let runtime = instance.properties()?;
    info!(
        "OpenXR runtime: {} {}",
        runtime.runtime_name, runtime.runtime_version
    );
    let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY)?;
    let graphics_limits = instance.system_properties(system)?.graphics_properties;
    instance.graphics_requirements::<xr::OpenGlEs>(system)?;

    // EGL is declared first so it outlives the session and every GL object.
    let egl = Egl::new()?;
    let (session, mut waiter, mut frames) = unsafe {
        instance.create_session::<xr::OpenGlEs>(
            system,
            &xr::opengles::SessionCreateInfo::Android {
                display: egl.display,
                config: egl.config,
                context: egl.context,
            },
        )
    }?;
    if extensions.fb_color_space {
        match session.set_color_space(xr::ColorSpaceFB::REC709) {
            Ok(()) => info!("pcvr_color_space=REC709"),
            Err(error) => info!("pcvr_color_space=runtime_default error={error:?}"),
        }
    }
    let mut passthrough = passthrough::Passthrough::new(
        &session, system, graphics_limits.max_layer_count, 2,
    );
    let key_path = app.internal_data_path().map(|path| path.join("pcvr-passthrough.json"));
    let key = pcvr_passthrough::load(key_path.as_deref());
    info!("pcvr_passthrough=profile rgb=[{:.0},{:.0},{:.0}] threshold={} softness={}",
        key.color[0] * 255.0, key.color[1] * 255.0, key.color[2] * 255.0, key.threshold, key.softness);
    let mut requested_room = false;
    let world = Arc::new(
        session
            .create_reference_space(TRACKING_SPACE, xr::Posef::IDENTITY)
            .context("create floor-level tracking space")?,
    );
    let recommended = instance.enumerate_view_configuration_views(system, STEREO)?;
    ensure!(
        recommended.len() == 2,
        "runtime did not return two stereo views"
    );
    let default_size = [
        recommended[0]
            .recommended_image_rect_width
            .max(recommended[1].recommended_image_rect_width),
        recommended[0]
            .recommended_image_rect_height
            .max(recommended[1].recommended_image_rect_height),
    ];
    let max_size = [
        graphics_limits.max_swapchain_image_width,
        graphics_limits.max_swapchain_image_height,
    ];
    let formats = session.enumerate_swapchain_formats()?;
    let format = [glow::SRGB8_ALPHA8, glow::RGBA8]
        .into_iter()
        .find(|format| formats.contains(format))
        .context("runtime exposes no RGBA8 swapchain")?;
    let renderer = Renderer::new(format == glow::SRGB8_ALPHA8)?;
    let video = VideoOwner {
        video: PcvrVideo::new(&renderer.gl, app)?,
        gl: &renderer.gl,
    };
    let refresh_rates = session.enumerate_display_refresh_rates()?;
    info!(
        "PCVR default_eye={}x{} refresh_rates={refresh_rates:?}",
        default_size[0], default_size[1]
    );
    let peer = Arc::new(PcvrClient::new(
        Capabilities {
            default_view_resolution: default_size,
            refresh_rates,
            // Supported Quest 3/3S hardware. The decoder checks the negotiated
            // codec, dimensions and rate before accepting compressed input.
            av1: true,
        },
        video.video.sink(),
    )?);
    let input = InputProducer::new(
        instance.clone(),
        session.clone(),
        world.clone(),
        peer.clone(),
        return_to_desktop,
    )?;
    let mut preview = Preview {
        input,
        peer,
        video,
        eyes: Eyes::new(&session, format, default_size)?,
        stream: None,
        presentation: None,
        stage_changes: StageChanges::default(),
        fault: false,
        recovery: DecoderRecovery::default(),
        decoded_count: 0,
        drawn_count: 0,
        unmatched_count: 0,
        submit_drops: 0,
    };
    let game_link = app.internal_data_path().and_then(|directory| {
        let lan_selected = std::fs::read(directory.join("lan-peers.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|peers| peers["selected"].is_u64());
        let path = if lan_selected { "lan-game.json" } else { "game-launch.json" };
        match GameLink::from_config(&directory.join(path)) {
            Ok(link) => link,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                info!("pcvr_game_ready=config_error kind={:?}", error.kind());
                None
            }
        }
    });
    let mut ready_stream = None;

    let mut events = xr::EventDataBuffer::new();
    let mut state = xr::SessionState::IDLE;
    let mut running = false;
    let mut switch_requested = false;
    let mut rendered = 0_u64;
    let mut cadence = cadence::Cadence::new();
    let mut last_log = Instant::now();
    while !life.destroyed {
        let was_foreground = life.resumed && life.window;
        poll_android(
            app,
            life,
            if running {
                Duration::ZERO
            } else {
                Duration::from_millis(30)
            },
        );
        if life.destroyed {
            break;
        }
        let foreground = life.resumed && life.window;
        let mut lost_focus = !foreground;
        if was_foreground != foreground {
            preview
                .input
                .set_focused(foreground && state == xr::SessionState::FOCUSED);
        }
        while let Some(event) = instance.poll_event(&mut events)? {
            match event {
                xr::Event::SessionStateChanged(event) => {
                    state = event.state();
                    lost_focus |= state != xr::SessionState::FOCUSED;
                    info!("OpenXR session state: {state:?}");
                    preview
                        .input
                        .set_focused(foreground && state == xr::SessionState::FOCUSED);
                    match state {
                        xr::SessionState::READY if !running => {
                            session.begin(STEREO)?;
                            running = true;
                            preview.recovery = DecoderRecovery::default();
                            preview.fault = false;
                            preview.input.set_running(true);
                            preview.peer.request_resume();
                        }
                        xr::SessionState::STOPPING if running => {
                            preview.recovery.cancel();
                            preview.input.set_running(false);
                            preview.peer.request_pause();
                            preview.stop_stream();
                            session.end()?;
                            running = false;
                        }
                        xr::SessionState::EXITING if switch_requested => {
                            return Ok(ModeExit::Switch);
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => {
                            return Ok(ModeExit::Closed);
                        }
                        _ => (),
                    }
                }
                xr::Event::ReferenceSpaceChangePending(event)
                    if event.reference_space_type() == TRACKING_SPACE =>
                {
                    let change_time = event.change_time();
                    let tracking_time = monotonic_time(&instance, change_time).ok();
                    let rebase = if event.pose_valid() && tracking_time.is_some() {
                        let pose = event.pose_in_previous_space();
                        Rebase::from_change(
                            [
                                pose.orientation.x,
                                pose.orientation.y,
                                pose.orientation.z,
                                pose.orientation.w,
                            ],
                            [pose.position.x, pose.position.y, pose.position.z],
                        )
                    } else {
                        None
                    };
                    info!(
                        "PCVR STAGE recenter scheduled: change_xr_ns={} tracking_time_known={} transform_usable={}",
                        change_time.as_nanos(),
                        tracking_time.is_some(),
                        rebase.is_some()
                    );
                    preview.stage_changes.schedule(StageChange {
                        display_time: change_time.as_nanos(),
                        tracking_time,
                        rebase,
                    });
                }
                xr::Event::InstanceLossPending(_) => bail!("OpenXR instance loss pending"),
                xr::Event::PassthroughStateChangedFB(event) => passthrough.state_changed(event.flags()),
                _ => (),
            }
        }
        if !switch_requested
            && running
            && foreground
            && state == xr::SessionState::FOCUSED
            && preview.input.return_to_desktop()
        {
            session
                .request_exit()
                .context("request PCVR session exit")?;
            switch_requested = true;
            preview.recovery.cancel();
            if let Some(link) = game_link.as_ref() {
                link.cancel_pending();
            }
            info!("quest_mode_switch=pcvr_to_desktop phase=requested");
        }
        let requested = preview.input.passthrough_requested();
        if requested_room != requested {
            requested_room = requested;
            passthrough.toggle();
            info!("pcvr_passthrough=requested enabled={requested}");
        }
        passthrough.set_foreground(
            running && foreground && state == xr::SessionState::FOCUSED && !switch_requested,
        );
        let active_key = passthrough.active().then_some(key);
        preview.poll_peer(&session, format, max_size, running)?;
        if !switch_requested
            && preview.recovery.take_ready(
                Instant::now(),
                running && foreground && state == xr::SessionState::FOCUSED,
            )
        {
            // The adapter latches the preceding pause, even if it has not
            // completed the blocking disconnect yet.
            preview.peer.request_resume();
            info!("PCVR decoder recovery: reconnect requested");
        }
        if let Some(link) = game_link.as_ref() {
            if ready_stream.is_some()
                && (lost_focus || preview.stream.as_ref().map(|stream| stream.id) != ready_stream)
            {
                link.cancel_pending();
                ready_stream = None;
            }
            if let Some(delivery) = link.poll() {
                match delivery {
                    Delivery::Reply(reply) => info!("pcvr_game_ready=reply result={reply:?}"),
                    Delivery::Unavailable => info!("pcvr_game_ready=unavailable"),
                    Delivery::Unknown => info!("pcvr_game_ready=unknown"),
                }
            }
        }
        if lost_focus || !running || switch_requested || state != xr::SessionState::FOCUSED {
            cadence.reset();
        }
        if !running {
            preview.poll_video();
            continue;
        }

        let frame = waiter.wait()?;
        frames.begin()?;
        // Drain output and latch after xrWaitFrame so a frame that arrived
        // during the wait can make this display cycle.
        preview.poll_video();
        let presentation = if frame.should_render {
            preview.prepare_frame(
                &renderer,
                &instance,
                &session,
                &world,
                frame.predicted_display_time,
                active_key,
            )
        } else {
            Ok(None)
        };
        let presentation = match presentation {
            Ok(value) => value,
            Err(error) => {
                let _ = frames.end(frame.predicted_display_time, OPAQUE, &[]);
                return Err(error);
            }
        };
        let sample = cadence::Event::classify(
            frame.should_render,
            presentation.is_some(),
            presentation.as_ref().is_some_and(|(_, stamp)| stamp.is_some()),
            preview.presentation.is_some(),
        );
        let submitted_at;
        if let Some((views, newly_drawn)) = presentation {
            let projection_views = preview.eyes.projection(views);
            let projection = xr::CompositionLayerProjection::new()
                .space(&world)
                .views(&projection_views)
                .layer_flags(if active_key.is_some() {
                    xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA
                } else {
                    xr::CompositionLayerFlags::EMPTY
                });
            if let Some(room) = passthrough.layer() {
                frames.end(frame.predicted_display_time, OPAQUE, &[room, &projection])?;
            } else {
                frames.end(frame.predicted_display_time, OPAQUE, &[&projection])?;
            }
            submitted_at = Instant::now();
            rendered += 1;
            if let Some(stamp) = newly_drawn {
                let target = monotonic_time(&instance, frame.predicted_display_time)?;
                let now = monotonic_time(&instance, instance.now()?)?;
                if !preview.input.submit(stamp, target.saturating_sub(now)) {
                    preview.submit_drops += 1;
                }
                // A freshly submitted stereo frame proves the HMD stream is
                // ready. A standby frame or a repeated image cannot launch.
                if let Some(link) = game_link.as_ref()
                    && !switch_requested
                    && foreground
                    && state == xr::SessionState::FOCUSED
                    && ready_stream != Some(stamp.stream)
                {
                    ready_stream = Some(stamp.stream);
                    if link.send(Request::PcvrReady) {
                        info!("pcvr_game_ready=queued stream={:?}", stamp.stream);
                    } else {
                        info!("pcvr_game_ready=queue_unavailable");
                    }
                }
            }
        } else {
            frames.end(frame.predicted_display_time, OPAQUE, &[])?;
            submitted_at = Instant::now();
        }
        if let Some(stream) = preview.stream.as_ref()
            && !switch_requested
            && foreground
            && state == xr::SessionState::FOCUSED
        {
            let room = active_key.is_some();
            if let Some(line) = cadence.record(
                (stream.id, room),
                submitted_at,
                frame.predicted_display_time.as_nanos(),
                frame.predicted_display_period.as_nanos(),
                sample,
            ) {
                let [width, height] = stream.view_resolution;
                info!("{line} room={room} eye={width}x{height} configured_codec={:?}", stream.configured_codec);
            }
        } else {
            cadence.reset();
        }
        if last_log.elapsed() >= Duration::from_secs(2) {
            info!(
                "PCVR state={state:?} rendered={rendered} decoded={} unique_stereo={} unmatched_pose={} submit_drops={} should_render={}",
                preview.decoded_count,
                preview.drawn_count,
                preview.unmatched_count,
                preview.submit_drops,
                frame.should_render
            );
            last_log = Instant::now();
        }
    }
    Ok(ModeExit::Closed)
}

struct VideoOwner<'a> {
    video: PcvrVideo,
    gl: &'a glow::Context,
}
impl Drop for VideoOwner<'_> {
    fn drop(&mut self) {
        self.video.destroy(self.gl);
    }
}

struct Preview<'a> {
    // Fields drop in order: producer and network core join before JNI/GL
    // consumer, and before android-activity releases its context.
    input: InputProducer,
    peer: Arc<PcvrClient>,
    video: VideoOwner<'a>,
    eyes: Eyes,
    stream: Option<StreamInfo>,
    presentation: Option<Presentation>,
    stage_changes: StageChanges,
    fault: bool,
    recovery: DecoderRecovery,
    decoded_count: u64,
    drawn_count: u64,
    unmatched_count: u64,
    submit_drops: u64,
}

#[derive(Clone, Copy)]
struct Presentation {
    stamp: FrameStamp,
    image_timestamp_ns: i64,
    views: [xr::View; 2],
    key: Option<ChromaKey>,
}

impl Preview<'_> {
    fn stop_stream(&mut self) {
        self.input.end_stream();
        self.video.video.stop();
        self.stream = None;
        self.presentation = None;
    }

    fn fail_stream(&mut self, reason: &str) {
        log_message(6, reason);
        self.recovery.cancel();
        self.fault = true;
        self.stop_stream();
        self.peer.request_pause();
    }

    fn decoder_stalled(&mut self) {
        if self.stream.is_none() { return; }
        if self.recovery.schedule(Instant::now()) {
            info!("PCVR decoder stalled: one automatic reconnect scheduled");
            self.stop_stream();
            self.peer.request_pause();
        } else {
            self.fail_stream("PCVR decoder stalled again; reconnect budget exhausted");
        }
    }

    fn poll_peer(
        &mut self,
        session: &xr::Session<xr::OpenGlEs>,
        format: u32,
        max_size: [u32; 2],
        allow_stream: bool,
    ) -> Result<()> {
        while let Some(event) = self.peer.poll_event() {
            match event {
                Event::Ready => info!("PCVR ALVR core ready"),
                Event::HudMessage(message) => {
                    info!("PCVR connection: {}", message.replace('\n', " "))
                }
                Event::StreamingStarted(stream) if allow_stream && !self.fault && !self.recovery.waiting() => {
                    self.stop_stream();
                    self.fault = false;
                    let [width, height] = stream.view_resolution;
                    if width > max_size[0] || height > max_size[1] {
                        self.fail_stream(
                            "PCVR negotiated resolution exceeds the OpenXR swapchain limits",
                        );
                        continue;
                    }
                    if let Err(error) =
                        session.request_display_refresh_rate(stream.refresh_rate_hint)
                    {
                        self.fail_stream(&format!("PCVR refresh request rejected: {error}"));
                        continue;
                    }
                    if self.eyes.size != stream.view_resolution {
                        self.eyes = Eyes::new(session, format, stream.view_resolution)?;
                    }
                    info!(
                        "PCVR stream {:?}: eye={width}x{height} refresh_requested={} configured_codec={:?} full_range={} gamma={}",
                        stream.id,
                        stream.refresh_rate_hint,
                        stream.configured_codec,
                        stream.use_full_range,
                        stream.encoding_gamma
                    );
                    self.stream = Some(stream);
                    self.input.new_stream();
                }
                Event::DecoderConfig {
                    stream,
                    codec,
                    initialization,
                } => {
                    if let Some(info) = self.stream.as_ref().filter(|info| info.id == stream) {
                        info!(
                            "PCVR decoder config: stream={stream:?} codec={codec:?} csd_bytes={}",
                            initialization.len()
                        );
                        self.presentation = None;
                        if let Err(error) =
                            self.video
                                .video
                                .configure(info.clone(), codec, initialization)
                        {
                            self.fail_stream(&format!("PCVR decoder config rejected: {error:#}"));
                        }
                    }
                }
                Event::StreamingStopped => {
                    self.stop_stream();
                    info!("PCVR stream stopped");
                }
                Event::Haptics {
                    hand,
                    duration,
                    frequency_hz,
                    amplitude,
                } if self.stream.is_some() => {
                    self.input.haptic(hand, duration, frequency_hz, amplitude);
                }
                Event::UnsupportedStream(reasons) => {
                    self.fail_stream(&format!("PCVR unsupported stream: {}", reasons.join(", ")))
                }
                Event::Fault(reason) => self.fail_stream(&format!("PCVR adapter fault: {reason}")),
                _ => (),
            }
        }
        Ok(())
    }

    fn poll_video(&mut self) {
        while let Some(event) = self.video.video.poll_event() {
            match event {
                PcvrVideoEvent::DecoderReady {
                    stream,
                    component,
                    size,
                } => {
                    if self.peer.acknowledge_decoder_ready(stream).is_ok() {
                        info!(
                            "PCVR hardware decoder: {component} SBS={}x{}",
                            size[0], size[1]
                        );
                    }
                }
                PcvrVideoEvent::DecodedReady(stamp) => {
                    if self.peer.report_frame_decoded(stamp).is_ok() {
                        self.decoded_count += 1;
                    }
                }
                PcvrVideoEvent::OutputFormat {
                    stream,
                    size,
                    crop,
                    color_format,
                } => {
                    info!(
                        "PCVR output format stream={stream:?} size={size:?} crop={crop:?} color={color_format:?}"
                    );
                }
                PcvrVideoEvent::Fault(reason) => self.fail_stream(&reason),
                PcvrVideoEvent::Stalled => self.decoder_stalled(),
                PcvrVideoEvent::Stopped => (),
            }
        }
        if let Err(error) = self.video.video.poll_latch() {
            self.fail_stream(&format!("PCVR surface latch error: {error:#}"));
        }
    }

    fn prepare_frame(
        &mut self,
        renderer: &Renderer,
        instance: &xr::Instance,
        session: &xr::Session<xr::OpenGlEs>,
        world: &xr::Space,
        display_time: xr::Time,
        key: Option<ChromaKey>,
    ) -> Result<Option<([xr::View; 2], Option<FrameStamp>)>> {
        while let Some(change) = self.stage_changes.take_effective(display_time.as_nanos()) {
            // The ALVR frame stamp matches the clock of the tracking sample
            // (xrLocateSpace at poll time), not the display prediction time.
            // If the event time could not be converted, accept frames only
            // after this display time and drop the ambiguous cached poses.
            let cutoff = match change.tracking_time {
                Some(cutoff) => cutoff,
                None => monotonic_time(instance, display_time)?,
            };
            let in_order = self.stage_changes.commit(cutoff);
            self.presentation = self.presentation.take().and_then(|mut cached| {
                if !in_order || change.tracking_time.is_none() {
                    return None;
                }
                if cached.stamp.target_timestamp() < cutoff {
                    let rebase = change.rebase?;
                    let [left, right] = cached.views;
                    cached.views = [rebase_view(rebase, left)?, rebase_view(rebase, right)?];
                }
                Some(cached)
            });
            info!(
                "PCVR STAGE recenter applied: change_xr_ns={} cached_stereo={} stream={:?}",
                change.display_time,
                self.presentation.is_some(),
                self.stream.as_ref().map(|stream| stream.id),
            );
        }
        if let Some(frame) = self.video.video.frame()
            && self.stage_changes.admits(frame.stamp.target_timestamp())
            && let Some(stream) = self
                .stream
                .as_ref()
                .filter(|stream| stream.id == frame.stamp.stream)
            && self.presentation.is_none_or(|presented| {
                (frame.image_timestamp_ns > presented.image_timestamp_ns || key != presented.key)
                    && frame.stamp.target_timestamp() >= presented.stamp.target_timestamp()
            })
        {
            match self.peer.compositor_views(frame.stamp) {
                Ok(source) => {
                    let source_views = source.views.map(|view| ViewParams {
                        pose: view.pose_in_tracking_space,
                        fov: view.fov,
                    });
                    if source.stamp == frame.stamp
                        && openstreamxr_pcvr_client::types::validate_views(&source_views).is_ok()
                    {
                        let views = source_views.map(to_xr_view);
                        let color = VideoColor {
                            full_range: stream.use_full_range,
                            gamma: stream.encoding_gamma,
                        };
                        ensure!(
                            frame.size == [self.eyes.size[0] * 2, self.eyes.size[1]],
                            "PCVR SBS dimensions changed"
                        );
                        let new_image = self.presentation.is_none_or(|presented| {
                            frame.image_timestamp_ns > presented.image_timestamp_ns
                        });
                        self.eyes.draw(renderer, Some((frame, color)), [0.0; 3], key)?;
                        self.presentation = Some(Presentation {
                            stamp: frame.stamp,
                            image_timestamp_ns: frame.image_timestamp_ns,
                            views,
                            key,
                        });
                        if new_image {
                            self.drawn_count += 1;
                        }
                        return Ok(Some((views, new_image.then_some(frame.stamp))));
                    }
                    self.unmatched_count += 1;
                }
                Err(AdapterError::NotReady | AdapterError::StaleFrame) => (),
                Err(_) => self.unmatched_count += 1,
            }
        }
        if let Some(previous) = self.presentation {
            // Each eye swapchain still contains the image released with these
            // exact source views. The runtime reprojects it for this display.
            return Ok(Some((previous.views, None)));
        }
        let (flags, views) = session.locate_views(STEREO, display_time, world)?;
        if !flags
            .contains(xr::ViewStateFlags::ORIENTATION_VALID | xr::ViewStateFlags::POSITION_VALID)
        {
            return Ok(None);
        }
        let views: [xr::View; 2] = views
            .try_into()
            .ok()
            .context("invalid standby view count")?;
        let color = if self.fault {
            [0.075, 0.018, 0.005]
        } else {
            [0.006, 0.014, 0.045]
        };
        self.eyes.draw(renderer, None, color, key)?;
        Ok(Some((views, None)))
    }
}

fn rebase_view(rebase: Rebase, mut view: xr::View) -> Option<xr::View> {
    let p = view.pose.position;
    let q = view.pose.orientation;
    let ([x, y, z, w], [px, py, pz]) = rebase.eye([q.x, q.y, q.z, q.w], [p.x, p.y, p.z])?;
    view.pose = xr::Posef {
        orientation: xr::Quaternionf { x, y, z, w },
        position: xr::Vector3f {
            x: px,
            y: py,
            z: pz,
        },
    };
    Some(view)
}

struct Eye {
    swapchain: xr::Swapchain<xr::OpenGlEs>,
    images: Vec<u32>,
}
struct Eyes {
    left: Eye,
    right: Eye,
    size: [u32; 2],
}
impl Eyes {
    fn new(session: &xr::Session<xr::OpenGlEs>, format: u32, size: [u32; 2]) -> Result<Self> {
        let create = || -> Result<Eye> {
            let swapchain = session.create_swapchain(&xr::SwapchainCreateInfo {
                create_flags: xr::SwapchainCreateFlags::EMPTY,
                usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT
                    | xr::SwapchainUsageFlags::SAMPLED,
                format,
                sample_count: 1,
                width: size[0],
                height: size[1],
                face_count: 1,
                array_size: 1,
                mip_count: 1,
            })?;
            let images = swapchain.enumerate_images()?;
            Ok(Eye { swapchain, images })
        };
        Ok(Self {
            left: create()?,
            right: create()?,
            size,
        })
    }

    fn draw(
        &mut self,
        renderer: &Renderer,
        frame: Option<(pcvr_video::LatchedFrame, VideoColor)>,
        standby: [f32; 3],
        key: Option<ChromaKey>,
    ) -> Result<()> {
        for (side, eye) in [&mut self.left, &mut self.right].into_iter().enumerate() {
            let index = eye.swapchain.acquire_image()? as usize;
            eye.swapchain.wait_image(xr::Duration::INFINITE)?;
            let result = eye
                .images
                .get(index)
                .context("bad swapchain image index")
                .and_then(|&image| renderer.draw(image, self.size, side, frame, standby, key));
            eye.swapchain.release_image()?;
            result?;
        }
        Ok(())
    }

    fn projection(
        &self,
        views: [xr::View; 2],
    ) -> [xr::CompositionLayerProjectionView<'_, xr::OpenGlEs>; 2] {
        let rect = xr::Rect2Di {
            offset: xr::Offset2Di { x: 0, y: 0 },
            extent: xr::Extent2Di {
                width: self.size[0] as i32,
                height: self.size[1] as i32,
            },
        };
        std::array::from_fn(|index| {
            let eye = if index == 0 { &self.left } else { &self.right };
            xr::CompositionLayerProjectionView::new()
                .pose(views[index].pose)
                .fov(views[index].fov)
                .sub_image(
                    xr::SwapchainSubImage::new()
                        .swapchain(&eye.swapchain)
                        .image_array_index(0)
                        .image_rect(rect),
                )
        })
    }
}

fn to_xr_view(view: ViewParams) -> xr::View {
    let [x, y, z, w] = view.pose.orientation_xyzw;
    let [px, py, pz] = view.pose.position_m;
    xr::View {
        pose: xr::Posef {
            orientation: xr::Quaternionf { x, y, z, w },
            position: xr::Vector3f {
                x: px,
                y: py,
                z: pz,
            },
        },
        fov: xr::Fovf {
            angle_left: view.fov.left,
            angle_right: view.fov.right,
            angle_up: view.fov.up,
            angle_down: view.fov.down,
        },
    }
}
