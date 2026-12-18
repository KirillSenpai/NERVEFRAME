// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg(target_os = "android")]
#![deny(unsafe_op_in_unsafe_fn)]

use android_activity::AndroidApp;
use anyhow::{Context, Result, bail, ensure};
use glam::{Mat4, Quat, Vec2, Vec3};
use glow::HasContext;
use openxr as xr;
use std::{ffi::{CString, c_char, c_void}, num::NonZeroU32, ptr, time::{Duration, Instant}};

mod desktop_stream;
use desktop_stream::{DecodedFrame, DesktopReceiver, DesktopScreen};
mod video_stream;
use video_stream::VideoScreen;
mod control_link;
mod desktop_ui;
mod game_link;
mod game_menu;
mod desktop_meter;
mod deck;
mod interface_sound;
mod lan;
mod keyboard;
mod keyboard_render;
mod passthrough;
mod workspace_anchor;
mod workspace_store;
mod hand_tracking;
mod touch_model;
use control_link::ControlLink;
use desktop_ui::{DesktopActions, DesktopUi, PointerTarget, ScreenGeometry};
use game_link::{Delivery, GameLink};
use game_menu::{DisplayState, GameAction, GameMenu, GameState, Page};
use keyboard::Keyboard;
use keyboard_render::KeyboardRenderer;
use openstreamxr_desktop_interaction::RayHit;
use openstreamxr_desktop_interaction::PlacementMode;
use openstreamxr_protocol::games::{Reply as GameReply, Request as GameRequest};
use openstreamxr_pcvr::{Activity, ModeExit, poll_android, run_in_app};
use workspace_anchor::RoomAnchor;
use workspace_store::WorkspaceStore;

const VIEW_TYPE: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;
const BLEND: xr::EnvironmentBlendMode = xr::EnvironmentBlendMode::OPAQUE;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32;
}

fn log_message(priority: i32, message: &str) {
    if let Ok(message) = CString::new(message) {
        // SAFETY: Both C strings remain alive for the duration of this call.
        unsafe { __android_log_write(priority, c"OpenStreamXR".as_ptr(), message.as_ptr()); }
    }
}

macro_rules! info {
    ($($arg:tt)*) => { log_message(4, &format!($($arg)*)) };
}

enum Mode {
    Desktop,
    Pcvr,
}

enum DesktopExit { Close, Pcvr, Reload }

#[derive(Default)]
struct ToggleButton {
    armed: bool,
}

impl ToggleButton {
    fn update(&mut self, active: bool, down: bool) -> bool {
        if !active || !down {
            self.armed = active;
            return false;
        }
        std::mem::take(&mut self.armed)
    }
}

fn game_delivery_state(current: GameState, delivery: Delivery) -> GameState {
    match delivery {
        Delivery::Reply(GameReply::Ready) if current == GameState::Checking => GameState::Ready,
        Delivery::Reply(GameReply::SteamMissing) => GameState::SteamMissing,
        Delivery::Reply(GameReply::SteamVrMissing) => GameState::SteamVrMissing,
        Delivery::Reply(GameReply::TheLabMissing) => GameState::TheLabMissing,
        Delivery::Reply(GameReply::LaunchQueued) if current == GameState::Sending => GameState::Queued,
        Delivery::Reply(GameReply::LaunchFailed) => GameState::LaunchFailed,
        Delivery::Reply(GameReply::Busy) => GameState::Busy,
        Delivery::Unknown => GameState::Unknown,
        Delivery::Reply(_) if current == GameState::Sending => GameState::Unknown,
        _ => GameState::Unavailable,
    }
}

fn request_games(link: Option<&GameLink>) -> GameState {
    match link {
        Some(link) if link.send(GameRequest::Status) => GameState::Checking,
        Some(_) => GameState::Unavailable,
        None => GameState::NoLink,
    }
}

/// android-activity requires the Rust ABI for this exported entry point.
#[unsafe(no_mangle)]
pub fn android_main(app: AndroidApp) {
    info!("NERVEFRAME {} starting; native OpenXR + OpenGL ES", env!("CARGO_PKG_VERSION"));
    let mut life = Activity::default();
    let mut mode = Mode::Desktop;
    let lan = lan::Client::start(app.internal_data_path());
    let mut workspace = WorkspaceStore::new(
        app.internal_data_path().map(|path| path.join("desktop-workspace.json")),
    );
    loop {
        while !life.destroyed && !(life.resumed && life.window) {
            poll_android(&app, &mut life, Duration::from_millis(50));
        }
        if life.destroyed { break; }
        mode = match mode {
            Mode::Desktop => {
                info!("nerveframe_mode=desktop");
                match run_xr(&app, &mut life, &mut workspace, &lan) {
                    Ok(DesktopExit::Pcvr) => Mode::Pcvr,
                    Ok(DesktopExit::Reload) => Mode::Desktop,
                    Ok(DesktopExit::Close) => break,
                    Err(error) => {
                        log_message(6, &format!("Desktop failed: {error:#}"));
                        break;
                    }
                }
            }
            Mode::Pcvr => {
                info!("nerveframe_mode=pcvr");
                match run_in_app(&app, &mut life) {
                    Ok(ModeExit::Switch) => Mode::Desktop,
                    Ok(ModeExit::Closed) => break,
                    Err(error) => {
                        log_message(6, &format!("PCVR failed, returning to desktop: {error:#}"));
                        Mode::Desktop
                    }
                }
            }
        };
    }
    info!("NERVEFRAME native main exiting");
}

fn run_xr(app: &AndroidApp, life: &mut Activity, workspace: &mut WorkspaceStore, lan: &lan::Client) -> Result<DesktopExit> {
    // Read the generation first so a concurrent profile change is picked up
    // even if it happens during the initial OpenXR setup.
    let network = lan.snapshot();
    let initial_revision = network.revision;
    let config_path = lan.config_path();
    let control = config_path.as_deref().filter(|path| path.is_file()).and_then(|path| {
        match ControlLink::from_config(path) {
            Ok(link) => link,
            Err(error) => { info!("desktop_control=unavailable error={error}"); None }
        }
    });
    let game_link = config_path.as_deref().filter(|path| path.is_file()).and_then(|path| {
        match GameLink::from_config(path) {
            Ok(link) => link,
            Err(error) => { info!("game_link=unavailable error={error}"); None }
        }
    });
    let video_profile = config_path.as_deref().and_then(video_stream::configured_video);
    let desktop_receiver = if video_profile.is_none() { config_path.clone().filter(|path| path.is_file()).and_then(|path| {
        match DesktopReceiver::start(path) {
            Ok(receiver) => Some(receiver),
            Err(error) => {
                info!("desktop_receiver=unavailable error={error} fallback=connections");
                None
            }
        }
    }) } else { None };
    // SAFETY: android-activity owns these valid VM and global Activity JNI references
    // until Destroy is processed; all XR objects are destroyed before returning.
    let platform = unsafe { xr::AndroidPlatformInfo::new(app.vm_as_ptr(), app.activity_as_ptr()) };
    // Entry::load calls xrInitializeLoaderKHR with AndroidPlatformInfo before
    // enumerating extensions or creating an instance.
    let entry = unsafe { xr::Entry::load(&platform) }.context("loading libopenxr_loader.so")?;
    let available = entry.enumerate_extensions()?;
    ensure!(available.khr_android_create_instance, "runtime lacks XR_KHR_android_create_instance");
    ensure!(available.khr_opengl_es_enable, "runtime lacks XR_KHR_opengl_es_enable");
    let mut extensions = xr::ExtensionSet::default();
    extensions.khr_android_create_instance = true;
    extensions.khr_opengl_es_enable = true;
    extensions.fb_passthrough = available.fb_passthrough;
    extensions.ext_hand_tracking = available.ext_hand_tracking;
    extensions.fb_hand_tracking_aim = available.ext_hand_tracking && available.fb_hand_tracking_aim;
    RoomAnchor::enable(&mut extensions, &available);
    let instance = entry.create_instance(
        &xr::ApplicationInfo {
            application_name: "NERVEFRAME Desktop",
            application_version: 16,
            engine_name: "NERVEFRAME",
            engine_version: 1,
            api_version: xr::Version::new(1, 0, 0),
        },
        &extensions,
        &[],
        &platform,
    )?;
    let runtime = instance.properties()?;
    info!("OpenXR runtime: {} {}", runtime.runtime_name, runtime.runtime_version);
    let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY)?;
    let graphics = instance.system_properties(system)?.graphics_properties;
    info!("OpenXR composition limits: max_layers={} max_image={}x{} desktop_layer=core_quad",
        graphics.max_layer_count, graphics.max_swapchain_image_width, graphics.max_swapchain_image_height);
    let requirements = instance.graphics_requirements::<xr::OpenGlEs>(system)?;
    info!("GLES runtime range: {} .. {}", requirements.min_api_version_supported,
          requirements.max_api_version_supported);

    // EGL must outlive the session, swapchains and GL renderer, so it is declared
    // before them (locals are dropped in reverse declaration order).
    let egl = Egl::new()?;
    let (session, mut frame_waiter, mut frame_stream) = unsafe {
        instance.create_session::<xr::OpenGlEs>(system, &xr::opengles::SessionCreateInfo::Android {
            display: egl.display,
            config: egl.config,
            context: egl.context,
        })
    }?;
    let mut passthrough = passthrough::Passthrough::new(&session, system, graphics.max_layer_count, 3);
    let mut room_anchor = RoomAnchor::new(&session, workspace.state().anchor_id);
    if workspace.state().room_requested {
        passthrough.toggle();
    }
    let world = session.create_reference_space(xr::ReferenceSpaceType::LOCAL, xr::Posef::IDENTITY)?;
    let head_space = session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY)?;
    let input = ControllerInput::new(&instance, &session)?;
    let hand_tracking = hand_tracking::Hands::new(&session);
    let view_configs = instance.enumerate_view_configuration_views(system, VIEW_TYPE)?;
    ensure!(view_configs.len() == 2, "expected stereo views, got {}", view_configs.len());
    let formats = session.enumerate_swapchain_formats()?;
    let format = [glow::SRGB8_ALPHA8, glow::RGBA8].into_iter()
        .find(|format| formats.contains(format))
        .context("runtime exposes no supported RGBA8 GLES swapchain format")?;
    // The renderer's GL resources are destroyed while EGL is still current.
    let mut renderer = Renderer::new(&view_configs)?;
    renderer.keyboard = match KeyboardRenderer::new(&renderer.gl, app) {
        Ok(keyboard) => Some(keyboard),
        Err(error) => {
            video_stream::clear_java_exception(app);
            info!("keyboard_renderer=unavailable error={error:#}");
            None
        }
    };
    if let Some(codec) = video_profile {
        info!("hardware video profile selected: {codec:?}");
        match VideoScreen::new(&renderer.gl, app, config_path.unwrap()) {
            Ok(screen) => renderer.video = Some(screen),
            Err(error) => {
                video_stream::clear_java_exception(app);
                info!("video_screen=unavailable error={error:#} fallback=connections");
            }
        }
    }
    let mut eyes = Vec::new();
    for view in &view_configs {
        let swapchain = session.create_swapchain(&xr::SwapchainCreateInfo {
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
            format,
            sample_count: 1,
            width: view.recommended_image_rect_width,
            height: view.recommended_image_rect_height,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        })?;
        let images = swapchain.enumerate_images()?;
        info!("Eye {} swapchain {}x{}, images={}, format=0x{format:x}", eyes.len(),
              view.recommended_image_rect_width, view.recommended_image_rect_height, images.len());
        eyes.push(Eye { swapchain, images, width: view.recommended_image_rect_width,
                        height: view.recommended_image_rect_height });
    }

    let mut event_buffer = xr::EventDataBuffer::new();
    let mut session_running = false;
    let mut session_state = xr::SessionState::IDLE;
    let mut frames = 0_u64;
    let mut rendered = 0_u64;
    let mut last_log = Instant::now();
    let mut previous_button = [false; 2];
    let mut last_input = [(false, false, false); 2];
    let mut last_should_render = None;
    let mut desktop_ui = DesktopUi::default();
    let mut keyboard = Keyboard::default();
    let mut keyboard_plane = None;
    let mut keyboard_button = ToggleButton::default();
    let mut games = GameMenu::new(network);
    let mut meter = desktop_meter::DesktopMeter::default();
    let sound = interface_sound::InterfaceSound::start(app);
    let mut games_plane = None;
    let mut games_button = ToggleButton::default();
    let close_games = |plane: &mut Option<_>, menu: &mut GameMenu| {
        if plane.take().is_some() {
            if let Some(link) = game_link.as_ref() { link.cancel_pending(); }
            menu.dismiss();
        }
    };
    let mut ar_button = ToggleButton::default();
    let mut input_sources = [InputSource::None; 2];
    let mut input_armed = [false; 2];
    let mut hand_gestures = HandGestures::default();
    let mut previous_frame_time = Instant::now();
    let mut recenter_at = None;
    let mut restore_deadline = None;
    let mut bind_room_until = None;
    let mut switching = false;
    let mut exit = DesktopExit::Close;
    while !life.destroyed {
        poll_android(app, life, if session_running { Duration::ZERO } else { Duration::from_millis(50) });
        if life.destroyed { break; }
        if !life.resumed || !life.window {
            desktop_ui.idle(control.as_ref());
            close_games(&mut games_plane, &mut games);
            games_button.update(false, false);
            keyboard.reset_input();
            keyboard_button.update(false, false);
            ar_button.update(false, false);
            passthrough.set_foreground(false);
        }
        while let Some(event) = instance.poll_event(&mut event_buffer)? {
            room_anchor.on_event(&event);
            if let Some(id) = room_anchor.saved_uuid() {
                let mut saved = workspace.state();
                if saved.anchor_id.is_none() {
                    saved.anchor_id = Some(id);
                    workspace.update(saved);
                }
            }
            match event {
                xr::Event::SessionStateChanged(event) => {
                    session_state = event.state();
                    info!("OpenXR session state: {session_state:?}");
                    if session_state != xr::SessionState::FOCUSED {
                        meter.update(Instant::now(), None, false);
                        desktop_ui.idle(control.as_ref());
                        close_games(&mut games_plane, &mut games);
                        games_button.update(false, false);
                        keyboard.reset_input();
                        keyboard_button.update(false, false);
                        ar_button.update(false, false);
                        passthrough.set_foreground(false);
                    }
                    match session_state {
                        xr::SessionState::READY => {
                            session.begin(VIEW_TYPE)?;
                            session_running = true;
                            info!("OpenXR session begun");
                        }
                        xr::SessionState::STOPPING => {
                            session.end()?;
                            session_running = false;
                            info!("OpenXR session ended");
                        }
                        xr::SessionState::EXITING => {
                            return Ok(exit);
                        }
                        xr::SessionState::LOSS_PENDING => return Ok(DesktopExit::Close),
                        _ => {}
                    }
                }
                xr::Event::InstanceLossPending(_) => bail!("OpenXR instance loss pending"),
                xr::Event::InteractionProfileChanged(_) => {
                    for (hand, path) in input.hands.iter().enumerate() {
                        let profile = session.current_interaction_profile(*path)?;
                        if profile == xr::Path::NULL {
                            info!("Controller {hand}: no active interaction profile");
                        } else {
                            info!("Controller {hand} interaction profile: {:?}", instance.path_to_string(profile));
                        }
                    }
                }
                xr::Event::ReferenceSpaceChangePending(event) if event.reference_space_type() == xr::ReferenceSpaceType::LOCAL => {
                    recenter_at = Some(event.change_time().as_nanos());
                }
                xr::Event::PassthroughStateChangedFB(event) => passthrough.state_changed(event.flags()),
                _ => {}
            }
        }
        // Keep consuming decoder surfaces while unfocused/unworn. EGL uses a
        // pbuffer independent of Android's window and remains current here.
        renderer.update_video();
        if !session_running { desktop_ui.idle(control.as_ref()); continue; }

        let frame = frame_waiter.wait()?;
        frame_stream.begin()?;
        let now = Instant::now();
        let input_dt = now.duration_since(previous_frame_time).as_secs_f32().min(0.05);
        previous_frame_time = now;
        frames += 1;
        if last_should_render != Some(frame.should_render) {
            info!("OpenXR should_render={} state={session_state:?}", frame.should_render);
            last_should_render = Some(frame.should_render);
        }
        let (view_flags, views) = session.locate_views(VIEW_TYPE, frame.predicted_display_time, &world)?;
        let head_valid = view_flags.contains(xr::ViewStateFlags::ORIENTATION_VALID | xr::ViewStateFlags::POSITION_VALID);
        session.sync_actions(&[xr::ActiveActionSet::new(&input.set)])?;
        if recenter_at.is_some_and(|time| frame.predicted_display_time.as_nanos() >= time) {
            recenter_at = None;
            if desktop_ui.has_screen() {
                desktop_ui.clear(control.as_ref());
                let mut saved = workspace.state();
                saved.screen = None;
                workspace.update(saved);
                bind_room_until = None;
                restore_deadline = None;
                info!("desktop placement reset after OpenXR recenter");
            }
            close_games(&mut games_plane, &mut games);
            games_button.update(false, false);
            keyboard_plane = None;
            keyboard.reset_input();
        }

        let network = lan.snapshot();
        let reload_requested = network.revision != initial_revision;
        let focused = !switching && !reload_requested && frame.should_render && head_valid && views.len() == 2
            && session_state == xr::SessionState::FOCUSED && life.resumed && life.window;
        if !focused { close_games(&mut games_plane, &mut games); }
        let bare_hands = hand_tracking.as_ref()
            .map(|tracking| tracking.sample(&world, frame.predicted_display_time))
            .unwrap_or([None, None]);
        let mut hands = [HandState::default(); 2];
        let mut next_sources = [InputSource::None; 2];
        let mut buttons = [false; 2];
        let mut sticks = [Vec2::ZERO; 2];
        let mut controller_ar = false;
        let mut controller_games = false;
        let mut right_click = false;
        let mut reset_screen = false;
        for hand in 0..2 {
            let path = input.hands[hand];
            let active = input.grip.is_active(&session, path)?;
            let location = input.spaces[hand].locate(&world, frame.predicted_display_time)?;
            let valid = active && location.location_flags.contains(
                xr::SpaceLocationFlags::ORIENTATION_VALID | xr::SpaceLocationFlags::POSITION_VALID);
            let tracked = valid && location.location_flags.contains(
                xr::SpaceLocationFlags::ORIENTATION_TRACKED | xr::SpaceLocationFlags::POSITION_TRACKED);
            let trigger = input.trigger.state(&session, path)?;
            let button = input.button.state(&session, path)?;
            let selected = button.is_active && button.current_state;
            // An actually tracked physical grip wins independently for each
            // hand. Inactive/untracked controller actions cannot mask bare hands.
            if tracked && desktop_ui::rigid(location.pose).is_some() {
                next_sources[hand] = InputSource::Touch;
                let squeeze = analog(input.squeeze.state(&session, path)?);
                hands[hand] = HandState { pose: Some(location.pose),
                    trigger: analog(trigger), trigger_active: trigger.is_active && trigger.current_state.is_finite(),
                    squeeze: if hand == 1 { squeeze } else { 0.0 }, ..Default::default() };
                buttons[hand] = selected;
                sticks[hand] = stick(input.zoom.state(&session, path)?);
                if hand == 0 {
                    controller_ar = pressed(input.ar.state(&session, path)?);
                    controller_games = pressed(input.games.state(&session, path)?);
                } else {
                    right_click = pressed(input.right_click.state(&session, path)?);
                    reset_screen = pressed(input.zoom_reset.state(&session, path)?);
                }
                hands[hand].touch = TouchVisual {
                    analog: [hands[hand].trigger, squeeze, selected as u8 as f32,
                        (if hand==0 { controller_ar } else { right_click }) as u8 as f32],
                    stick: sticks[hand],
                    click: if hand==0 { controller_games } else { reset_screen },
                    side: if hand==0 { -1.0 } else { 1.0 },
                };
            } else if let Some(bare) = bare_hands[hand] {
                next_sources[hand] = InputSource::Bare;
                hands[hand] = HandState { pose: Some(bare.grip), trigger: bare.pinch,
                    trigger_active: true, squeeze: bare.squeeze, joints: Some(bare.joints), ..Default::default() };
            }
            let status = (active, valid, selected);
            if status != last_input[hand] {
                info!("Controller {hand}: active={active} pose_valid={valid} select={selected} trigger={:.2}", hands[hand].trigger);
                last_input[hand] = status;
            }
        }
        let source_changed = next_sources != input_sources;
        let pointer_changed = next_sources[1] != input_sources[1];
        if pointer_changed || !focused {
            desktop_ui.idle(control.as_ref());
            keyboard.reset_input();
            games.reset_input();
            keyboard_button.update(false, false);
        }
        if next_sources[0] != input_sources[0] || !focused {
            games_button.update(false, false);
            ar_button.update(false, false);
        }
        let changed = [next_sources[0]!=input_sources[0], pointer_changed];
        if source_changed || !focused {
            // A dropped left wrist must not cancel a drag by the right hand.
            // Re-arm both when a local two-handed gesture was in progress.
            for h in 0..2 {
                if !focused || changed[h] || hand_gestures.reserved {
                    input_armed[h] = false;
                    previous_button[h] = false;
                }
            }
            hand_gestures = HandGestures::default();
            if source_changed { info!("desktop_input_sources={next_sources:?}"); }
            input_sources = next_sources;
        }
        for hand in 0..2 {
            let extra_down = if hand == 0 { controller_ar || controller_games } else { right_click || reset_screen };
            if focused && !changed[hand] && !input_armed[hand] && hands[hand].pose.is_some()
                && hands[hand].trigger < 0.2 && hands[hand].squeeze < 0.2
                && !buttons[hand] && !extra_down
            {
                input_armed[hand] = true;
            }
            if !input_armed[hand] {
                hands[hand].trigger = 0.0;
                hands[hand].trigger_active = false;
                hands[hand].squeeze = 0.0;
                buttons[hand] = false;
                sticks[hand] = Vec2::ZERO;
                if hand == 0 { controller_ar = false; controller_games = false; }
                else { right_click = false; reset_screen = false; }
            }
            previous_button[hand] = buttons[hand];
        }
        let was_reserved = hand_gestures.reserved;
        let gestures = hand_gestures.update(now, focused, input_sources, input_armed, &hands);
        if gestures.suppress {
            if !was_reserved {
                desktop_ui.idle(control.as_ref());
                keyboard.reset_input();
                games.reset_input();
            }
            hands[1].trigger = 0.0;
            hands[1].trigger_active = false;
            hands[1].squeeze = 0.0;
        }
        let toggle_games = games_button.update(focused, controller_games) || gestures.games;
        let toggle_keyboard = keyboard_button.update(focused && games_plane.is_none(), buttons[1]) || gestures.keyboard;
        if ar_button.update(focused, controller_ar) || gestures.ar {
            passthrough.toggle();
            let mut saved = workspace.state();
            saved.room_requested = passthrough.requested();
            workspace.update(saved);
        }
        passthrough.set_foreground(focused);
        let room_active = passthrough.active();

        let mut open_pcvr = false;
        if frame.should_render && head_valid && views.len() == 2 {
            // Latch again after xrWaitFrame so a frame decoded during the wait
            // can be submitted now rather than waiting another display cycle.
            renderer.update_video();
            if let Some(decoded) = desktop_receiver.as_ref().and_then(DesktopReceiver::take_latest) {
                renderer.upload_desktop(&decoded);
            }
            let source = renderer.video.as_ref().filter(|video| video.is_live()).map(VideoScreen::size)
                .or_else(|| renderer.desktop.as_ref().filter(|screen| screen.is_live()).map(DesktopScreen::size));
            let head = head_space.locate(&world, frame.predicted_display_time)?;
            let head_tracked = head.location_flags.contains(
                xr::SpaceLocationFlags::ORIENTATION_TRACKED | xr::SpaceLocationFlags::POSITION_TRACKED);
            let aim = input.aim_space.locate(&world, frame.predicted_display_time)?;
            let right = input.hands[1];
            let aim_tracked = aim.location_flags.contains(xr::SpaceLocationFlags::ORIENTATION_TRACKED | xr::SpaceLocationFlags::POSITION_TRACKED);
            let aim_pose = match input_sources[1] {
                InputSource::Touch if aim_tracked && input.aim.is_active(&session, right)? => valid_pose(aim),
                InputSource::Bare => bare_hands[1].and_then(|hand| desktop_ui::rigid(hand.aim)),
                _ => None,
            };
            let head_pose = valid_pose(head);
            let video_count = renderer.video.as_ref().map(VideoScreen::latched_count);
            let stats = meter.update(now, video_count, focused && source.is_some());
            let codec = match video_profile {
                Some(openstreamxr_protocol::VideoCodec::Av1) => "AV1",
                Some(openstreamxr_protocol::VideoCodec::Hevc) => "HEVC",
                Some(openstreamxr_protocol::VideoCodec::H264) => "H.264",
                None => "JPEG",
            };
            let (follow, scale_percent) = desktop_ui.display_options();
            let prefs = workspace.state();
            games.sync(network, DisplayState {
                video: source, codec, stats,
                control: control.is_some(),
                room: room_active, follow, scale_percent,
                muted: prefs.muted, reduce_motion: prefs.reduce_motion, hud: prefs.hud,
            });
            let mut selected = false;
            if source.is_some() && games.automatic {
                close_games(&mut games_plane, &mut games);
                input_armed[1] = false;
            }
            let launch_panel = focused && source.is_none() && games_plane.is_none();
            if (launch_panel || toggle_games) && let Some(head) = head_pose.filter(|_| renderer.keyboard.is_some()) {
                let close = toggle_games && games_plane.is_some() && games.page == Page::Games;
                let pending = matches!(games.state(), GameState::Sending | GameState::Queued)
                    || games.network.state == lan::State::Pairing;
                if close || !pending {
                    desktop_ui.idle(control.as_ref());
                    keyboard_plane = None;
                    keyboard.reset_input();
                    close_games(&mut games_plane, &mut games);
                    selected = toggle_games;
                    if close && source.is_some() {
                        input_armed[1] = false;
                        info!("game_menu=closed");
                    } else {
                        let page = if toggle_games && !close { Page::Games } else { Page::Hosts };
                        games.show(page, page == Page::Hosts);
                        games.set_state(if page == Page::Games { request_games(game_link.as_ref()) } else { GameState::NoLink });
                        games_plane = Some(desktop_ui::game_plane(head)?);
                        info!("desktop_panel={page:?}");
                    }
                }
            }
            if toggle_keyboard && games_plane.is_none() && source.is_some() {
                selected = true;
                keyboard.reset_input();
                if keyboard_plane.take().is_some() {
                    info!("desktop keyboard closed");
                } else if renderer.keyboard.is_some() && control.is_some() {
                    if let Some(head) = head_pose {
                        keyboard_plane = Some(desktop_ui::keyboard_plane(head)?);
                        info!("desktop keyboard opened");
                    }
                } else {
                    info!("desktop keyboard unavailable: needs renderer and input control");
                }
            }
            if source.is_none() { keyboard_plane = None; }
            let keyboard_hit = match (&keyboard_plane, aim_pose) {
                (Some(plane), Some(aim)) => plane.controller_hit(aim)?,
                _ => None,
            };
            let can_save = focused && head_tracked;
            let mut saved = workspace.state();
            let needs_room = !desktop_ui.has_screen() && saved.screen.is_some_and(|screen| screen.in_room.is_some());
            let binding = bind_room_until.is_some_and(|until| now < until);
            let room = if can_save && (needs_room || binding || desktop_ui.has_pending_edit()) {
                room_anchor.update(&world, frame.predicted_display_time, binding)
                    .filter(|(id, _)| Some(*id) == saved.anchor_id)
                    .map(|(_, pose)| pose)
            } else {
                None
            };
            let mut target = None;
            if let (Some(size), Some(head)) = (source, head_pose) {
                let waiting_for_room = needs_room && room.is_none() && room_anchor.pending()
                    && now < *restore_deadline.get_or_insert(now + Duration::from_millis(350));
                if !desktop_ui.has_screen() && !waiting_for_room {
                    desktop_ui.initialize(size, head, saved.screen, room)?;
                }
                let adjust = sticks[1];
                if desktop_ui.has_screen() {
                    target = desktop_ui.tick(size, DesktopActions {
                        head, aim: aim_pose, grip: hands[1].pose.and_then(desktop_ui::rigid),
                        squeeze: hands[1].squeeze, trigger: hands[1].trigger,
                        right_click,
                        follow: previous_button[0], reset: reset_screen,
                        adjust,
                        scroll: sticks[0],
                        active: focused && games_plane.is_none() && input_armed[1] && !gestures.suppress,
                        dt: input_dt,
                    }, keyboard_hit, control.as_ref())?;
                    let edited = desktop_ui.ready_to_save(adjust);
                    if can_save && (edited || (binding && room.is_some() && !desktop_ui.has_pending_edit())) {
                        if let Some(screen) = desktop_ui.snapshot(head, room)? {
                            bind_room_until = (screen.mode == PlacementMode::WorldAnchored && screen.in_room.is_none())
                                .then_some(now + Duration::from_secs(3));
                            info!("desktop_workspace=saved mode={:?} anchored={} scale={:.3}",
                                screen.mode, screen.in_room.is_some(), screen.scale);
                            saved.screen = Some(screen);
                            workspace.update(saved);
                            desktop_ui.mark_saved();
                        }
                    } else if can_save && binding && !room_anchor.pending() && room.is_none() {
                        bind_room_until = None;
                    }
                }
            } else {
                desktop_ui.idle(control.as_ref());
            }
            let geometry = source.and_then(|_| desktop_ui.geometry());
            let keyboard_geometry = source.and_then(|_| keyboard_plane.as_ref().map(ScreenGeometry::from_placement));
            if focused && keyboard_geometry.is_some() {
                let uv = match target {
                    Some(PointerTarget::Keyboard(hit)) => Some([hit.uv.x, 1.0 - hit.uv.y]),
                    _ => None,
                };
                let epoch = control.as_ref().and_then(ControlLink::ready_epoch);
                let events = keyboard.update(uv, hands[1].trigger, epoch);
                selected |= keyboard.just_activated();
                if let (Some(link), Some(epoch)) = (control.as_ref(), epoch) {
                    link.send(epoch, events);
                }
            } else {
                keyboard.reset_input();
            }
            let games_hit = match (&games_plane, aim_pose) {
                (Some(plane), Some(aim)) => plane.controller_hit(aim)?,
                _ => None,
            };
            if games_plane.is_some() {
                if let Some(link) = game_link.as_ref() {
                    if let Some(delivery) = link.poll() {
                        let state = game_delivery_state(games.state(), delivery);
                        info!("game_menu_state={state:?}");
                        games.set_state(state);
                        open_pcvr = state == GameState::Queued;
                    }
                }
                let uv = games_hit.map(|hit| [hit.uv.x, 1.0 - hit.uv.y]);
                if let Some(action) = games.update(uv, hands[1].trigger, focused && aim_pose.is_some() && hands[1].trigger_active) {
                    selected = true;
                    match action {
                        GameAction::LaunchTheLab => {
                            if !game_link.as_ref().is_some_and(|link| link.send(GameRequest::LaunchTheLab)) {
                                games.set_state(GameState::Unavailable);
                            }
                        }
                        GameAction::EnterPcvr => open_pcvr = true,
                        GameAction::Refresh | GameAction::Show(Page::Games) => {
                            if let Some(link) = &game_link { link.cancel_pending(); }
                            games.set_state(request_games(game_link.as_ref()));
                        }
                        GameAction::Display(edit) => {
                            if let Some(head) = head_pose { desktop_ui.edit_screen(edit, head)?; }
                        }
                        GameAction::Close | GameAction::Keyboard => {
                            close_games(&mut games_plane, &mut games);
                            input_armed[1] = false;
                            if action == GameAction::Keyboard && let Some(head) = head_pose {
                                keyboard_plane = Some(desktop_ui::keyboard_plane(head)?);
                                keyboard.reset_input();
                            }
                        }
                        GameAction::Select(id) => {
                            lan.select(id);
                            games.show(Page::Hosts, source.is_none() || games.network.selected == Some(id));
                        }
                        GameAction::Submit(id) => {
                            let code = games.take_code();
                            lan.pair(id, &code);
                            games.show(Page::Hosts, source.is_none());
                        }
                        GameAction::Forget => {
                            lan.forget();
                            games.show(Page::Hosts, true);
                        }
                        GameAction::Room | GameAction::Motion | GameAction::Sound | GameAction::Hud => {
                            let mut prefs = workspace.state();
                            match action {
                                GameAction::Room => {
                                    passthrough.toggle();
                                    prefs.room_requested = passthrough.requested();
                                }
                                GameAction::Motion => prefs.reduce_motion = !prefs.reduce_motion,
                                GameAction::Sound => prefs.muted = !prefs.muted,
                                GameAction::Hud => prefs.hud = !prefs.hud,
                                _ => unreachable!(),
                            }
                            workspace.update(prefs);
                        }
                        GameAction::Show(_) | GameAction::Digit(_) | GameAction::Erase
                        | GameAction::NextHosts | GameAction::PreviousHosts => {}
                    }
                }
            }
            if selected && !workspace.state().muted && let Some(sound) = &sound {
                sound.select();
            }
            let games_geometry = games_plane.as_ref().map(ScreenGeometry::from_placement);
            let keyboard_panel = keyboard_geometry.as_ref().and_then(|plane| {
                let panel = renderer.keyboard.as_ref()?;
                panel.prepare(&renderer.gl, &keyboard);
                Some((plane, &keyboard))
            });
            let games_panel = games_geometry.as_ref().and_then(|plane| {
                let panel = renderer.keyboard.as_ref()?;
                panel.prepare_game_menu(&renderer.gl, &games);
                Some((plane, &games))
            });
            let hud = renderer.keyboard.as_mut().is_some_and(|panel| {
                panel.animate(&renderer.gl, now, games_panel.map(|(_, menu)| menu), keyboard_panel.is_some(),
                    (geometry.is_some() && focused).then_some(games.display), selected, workspace.state().reduce_motion)
            });
            let pointer = games_hit.or_else(|| target.map(PointerTarget::hit)).zip(aim_pose.map(|pose| pose.position_m));
            if graphics.max_layer_count >= 2 {
                if let Some(video) = renderer.video.as_mut() {
                    if let Err(error) = video.prepare_quad(&renderer.gl, &session, format) {
                        info!("video_quad=unavailable error={error:#} fallback=projection_video");
                    }
                }
            }
            let quad = geometry.as_ref().and_then(|screen| renderer.video.as_ref()?.quad_layer(&world, screen.pose, screen.size));
            let quad_active = quad.is_some();
            for eye in 0..2 {
                let index = eyes[eye].swapchain.acquire_image()?;
                eyes[eye].swapchain.wait_image(xr::Duration::INFINITE)?;
                let drawn = renderer.draw(eye, eyes[eye].images[index as usize], &views[eye], &hands, hud,
                    geometry.as_ref(), quad_active, room_active, pointer, keyboard_panel, games_panel);
                let released = eyes[eye].swapchain.release_image();
                drawn?;
                released?;
            }
            let projection_views: [_; 2] = std::array::from_fn(|index| {
                let (eye, view) = (&eyes[index], &views[index]);
                xr::CompositionLayerProjectionView::new().pose(view.pose).fov(view.fov).sub_image(
                    xr::SwapchainSubImage::new().swapchain(&eye.swapchain).image_array_index(0)
                        .image_rect(xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 },
                            extent: xr::Extent2Di { width: eye.width as i32, height: eye.height as i32 } }))
            });
            let projection_layer = xr::CompositionLayerProjection::new().space(&world).views(&projection_views)
                .layer_flags(if quad_active || room_active { xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA } else { xr::CompositionLayerFlags::EMPTY });
            let mut layers = [&*projection_layer; 3];
            let mut count = 0;
            if let Some(room) = passthrough.layer() {
                layers[count] = room;
                count += 1;
            }
            if let Some(quad) = quad.as_ref() {
                layers[count] = quad;
                count += 1;
            }
            // The runtime composites room, monitor and foreground in order.
            frame_stream.end(frame.predicted_display_time, BLEND, &layers[..=count])?;
            rendered += 1;
        } else {
            meter.update(now, None, false);
            desktop_ui.idle(control.as_ref());
            keyboard.reset_input();
            // A running session must complete the frame protocol even when the
            // user removes the headset and the runtime requests no rendering.
            frame_stream.end(frame.predicted_display_time, BLEND, &[])?;
        }
        if !switching && (open_pcvr || reload_requested) {
            desktop_ui.idle(control.as_ref());
            passthrough.set_foreground(false);
            session.request_exit().context("ending desktop OpenXR session")?;
            switching = true;
            exit = if reload_requested { DesktopExit::Reload } else { DesktopExit::Pcvr };
            info!("nerveframe_switch={}", if reload_requested { "desktop_reload" } else { "desktop_to_pcvr" });
        }
        if last_log.elapsed() >= Duration::from_secs(2) {
            info!("frames={frames} rendered={rendered} state={session_state:?} head_valid={head_valid} should_render={} controllers_valid=[{},{}] triggers=[{:.2},{:.2}] resumed={} control_ready={}",
                frame.should_render, hands[0].pose.is_some(), hands[1].pose.is_some(),
                hands[0].trigger, hands[1].trigger, life.resumed, control.as_ref().and_then(ControlLink::ready_epoch).is_some());
            last_log = Instant::now();
        }
    }
    info!("Destroy received; releasing XR resources after {frames} frames");
    Ok(DesktopExit::Close)
}

struct Eye {
    swapchain: xr::Swapchain<xr::OpenGlEs>,
    images: Vec<u32>,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, Default)]
struct HandState {
    pose: Option<xr::Posef>,
    trigger: f32,
    trigger_active: bool,
    squeeze: f32,
    joints: Option<[xr::Posef; hand_tracking::JOINT_COUNT]>,
    touch: TouchVisual,
}

#[derive(Clone, Copy, Default)]
struct TouchVisual {
    analog: [f32;4],
    stick: Vec2,
    click: bool,
    side: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum InputSource { #[default] None, Touch, Bare }

#[derive(Clone, Copy, Eq, PartialEq)]
enum HandGesture { Games, Room, Keyboard }

#[derive(Default)]
struct HandGestures {
    reserved: bool,
    candidate: Option<HandGesture>,
    since: Option<Instant>,
    fired: bool,
}

#[derive(Default)]
struct HandGestureEvents { games: bool, ar: bool, keyboard: bool, suppress: bool }

impl HandGestures {
    fn update(&mut self, now: Instant, focused: bool, sources: [InputSource; 2],
              armed: [bool; 2], hands: &[HandState; 2]) -> HandGestureEvents {
        let mut events = HandGestureEvents::default();
        let left_ready = sources[0] == InputSource::Bare && armed[0];
        let right_ready = sources[1] == InputSource::Bare && armed[1];
        let right_absent = sources[1] == InputSource::None;
        if !focused || !left_ready || (!right_ready && !right_absent) {
            *self = Self::default();
            return events;
        }
        let left = hands[0];
        let right = hands[1];
        let left_open = left.trigger < 0.25 && left.squeeze < 0.25;
        let right_open = right_absent || (right.trigger < 0.25 && right.squeeze < 0.25);
        if self.reserved && left_open && right_open {
            *self = Self::default();
        }
        // The left hand is a deliberate local-command prefix. The right hand
        // starts open, so an in-flight Windows click/grab cannot turn into a
        // local command. Keep reserving until both hands release the gesture.
        if !self.reserved && right_open && (left.trigger >= 0.75 || left.squeeze >= 0.75) {
            self.reserved = true;
        }
        events.suppress = self.reserved;
        if !self.reserved || self.fired { return events; }
        let candidate = if right_ready && left.squeeze >= 0.75 && right.squeeze >= 0.75
            && left.trigger < 0.5 && right.trigger < 0.5 {
            Some(HandGesture::Keyboard)
        } else if right_ready && left.trigger >= 0.75 && right.trigger >= 0.75
            && left.squeeze < 0.5 && right.squeeze < 0.5 {
            Some(HandGesture::Room)
        } else if left.trigger >= 0.75 && left.squeeze < 0.5 && right_open {
            Some(HandGesture::Games)
        } else { None };
        if self.candidate != candidate {
            self.candidate = candidate;
            self.since = candidate.map(|_| now);
        }
        let Some(candidate) = candidate else { return events; };
        let wait = match candidate {
            HandGesture::Games => Duration::from_secs(1),
            HandGesture::Room => Duration::from_millis(1500),
            HandGesture::Keyboard => Duration::from_secs(2),
        };
        if self.since.is_some_and(|since| now.duration_since(since) >= wait) {
            self.fired = true;
            match candidate {
                HandGesture::Games => events.games = true,
                HandGesture::Room => events.ar = true,
                HandGesture::Keyboard => events.keyboard = true,
            }
        }
        events
    }
}

struct ControllerInput {
    set: xr::ActionSet,
    grip: xr::Action<xr::Posef>,
    trigger: xr::Action<f32>,
    button: xr::Action<bool>,
    zoom: xr::Action<xr::Vector2f>,
    zoom_reset: xr::Action<bool>,
    aim: xr::Action<xr::Posef>,
    aim_space: xr::Space,
    squeeze: xr::Action<f32>,
    right_click: xr::Action<bool>,
    ar: xr::Action<bool>,
    games: xr::Action<bool>,
    hands: [xr::Path; 2],
    spaces: [xr::Space; 2],
}

impl ControllerInput {
    fn new(instance: &xr::Instance, session: &xr::Session<xr::OpenGlEs>) -> Result<Self> {
        let hands = [instance.string_to_path("/user/hand/left")?, instance.string_to_path("/user/hand/right")?];
        let set = instance.create_action_set("controllers", "Controllers", 0)?;
        let grip = set.create_action::<xr::Posef>("grip", "Grip pose", &hands)?;
        let trigger = set.create_action::<f32>("trigger", "Trigger", &hands)?;
        let button = set.create_action::<bool>("select", "A or X", &hands)?;
        let zoom = set.create_action::<xr::Vector2f>("desktop_sticks", "Screen adjustment and scrolling", &hands)?;
        let zoom_reset = set.create_action::<bool>("desktop_zoom_reset", "Reset desktop distance", &hands[1..])?;
        let aim = set.create_action::<xr::Posef>("desktop_aim", "Point at desktop", &hands[1..])?;
        let squeeze = set.create_action::<f32>("screen_grab", "Move virtual screen", &hands)?;
        let right_click = set.create_action::<bool>("mouse_right", "Windows right click", &hands[1..])?;
        let ar = set.create_action::<bool>("room_view", "Toggle view of the room", &hands[..1])?;
        let games = set.create_action::<bool>("games_menu", "Toggle games menu", &hands[..1])?;
        // The core Touch profile is supported by Quest Touch/Touch Plus via
        // runtime binding compatibility; no vendor-only input API is needed.
        instance.suggest_interaction_profile_bindings(
            instance.string_to_path("/interaction_profiles/oculus/touch_controller")?,
            &[
                xr::Binding::new(&grip, instance.string_to_path("/user/hand/left/input/grip/pose")?),
                xr::Binding::new(&grip, instance.string_to_path("/user/hand/right/input/grip/pose")?),
                xr::Binding::new(&trigger, instance.string_to_path("/user/hand/left/input/trigger/value")?),
                xr::Binding::new(&trigger, instance.string_to_path("/user/hand/right/input/trigger/value")?),
                xr::Binding::new(&button, instance.string_to_path("/user/hand/left/input/x/click")?),
                xr::Binding::new(&button, instance.string_to_path("/user/hand/right/input/a/click")?),
                xr::Binding::new(&zoom, instance.string_to_path("/user/hand/right/input/thumbstick")?),
                xr::Binding::new(&zoom, instance.string_to_path("/user/hand/left/input/thumbstick")?),
                xr::Binding::new(&zoom_reset, instance.string_to_path("/user/hand/right/input/thumbstick/click")?),
                xr::Binding::new(&aim, instance.string_to_path("/user/hand/right/input/aim/pose")?),
                xr::Binding::new(&squeeze, instance.string_to_path("/user/hand/right/input/squeeze/value")?),
                xr::Binding::new(&squeeze, instance.string_to_path("/user/hand/left/input/squeeze/value")?),
                xr::Binding::new(&right_click, instance.string_to_path("/user/hand/right/input/b/click")?),
                xr::Binding::new(&ar, instance.string_to_path("/user/hand/left/input/y/click")?),
                xr::Binding::new(&games, instance.string_to_path("/user/hand/left/input/thumbstick/click")?),
            ],
        )?;
        session.attach_action_sets(&[&set])?;
        let spaces = [grip.create_space(session, hands[0], xr::Posef::IDENTITY)?,
                      grip.create_space(session, hands[1], xr::Posef::IDENTITY)?];
        let aim_space = aim.create_space(session, hands[1], xr::Posef::IDENTITY)?;
        info!("Touch bindings: A=keyboard, Y=room view, X=head follow, right grip=screen grab, right stick=size/distance/reset, left stick click=games; ray+trigger/B/left stick=mouse");
        Ok(Self { set, grip, trigger, button, zoom, zoom_reset, aim, aim_space, squeeze, right_click, ar, games, hands, spaces })
    }
}

fn valid_pose(location: xr::SpaceLocation) -> Option<openstreamxr_desktop_interaction::RigidPose> {
    location.location_flags.contains(xr::SpaceLocationFlags::ORIENTATION_VALID | xr::SpaceLocationFlags::POSITION_VALID)
        .then(|| desktop_ui::rigid(location.pose)).flatten()
}

fn analog(state: xr::ActionState<f32>) -> f32 {
    if state.is_active && state.current_state.is_finite() { state.current_state.clamp(0.0, 1.0) } else { 0.0 }
}

fn pressed(state: xr::ActionState<bool>) -> bool { state.is_active && state.current_state }

fn stick(state: xr::ActionState<xr::Vector2f>) -> Vec2 {
    let value = Vec2::new(state.current_state.x, state.current_state.y);
    if state.is_active && value.is_finite() { value.clamp_length_max(1.) } else { Vec2::ZERO }
}

// Small direct EGL binding: the OpenXR session receives this same display,
// config and context. A pbuffer keeps the context current independently of the
// Android window; eye textures are owned and presented by the XR runtime.
type EglHandle = *mut c_void;
#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(native: EglHandle) -> EglHandle;
    fn eglInitialize(display: EglHandle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(display: EglHandle, attrs: *const i32, configs: *mut EglHandle, size: i32, count: *mut i32) -> u32;
    fn eglCreateContext(display: EglHandle, config: EglHandle, shared: EglHandle, attrs: *const i32) -> EglHandle;
    fn eglCreatePbufferSurface(display: EglHandle, config: EglHandle, attrs: *const i32) -> EglHandle;
    fn eglMakeCurrent(display: EglHandle, draw: EglHandle, read: EglHandle, context: EglHandle) -> u32;
    fn eglDestroySurface(display: EglHandle, surface: EglHandle) -> u32;
    fn eglDestroyContext(display: EglHandle, context: EglHandle) -> u32;
    fn eglTerminate(display: EglHandle) -> u32;
    fn eglGetError() -> i32;
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
}

struct Egl { display: EglHandle, config: EglHandle, context: EglHandle, surface: EglHandle }

impl Egl {
    fn new() -> Result<Self> {
        // SAFETY: These are EGL's documented sentinel values and terminated
        // attribute arrays. Every acquired EGL handle is kept on this thread.
        unsafe {
            let display = eglGetDisplay(ptr::null_mut());
            ensure!(!display.is_null(), "eglGetDisplay failed: {:x}", eglGetError());
            let mut egl = Self { display, config: ptr::null_mut(), context: ptr::null_mut(), surface: ptr::null_mut() };
            ensure!(eglInitialize(display, ptr::null_mut(), ptr::null_mut()) != 0, "eglInitialize failed: {:x}", eglGetError());
            ensure!(eglBindAPI(0x30A0) != 0, "eglBindAPI GLES failed: {:x}", eglGetError());
            let attributes = [0x3033, 0x0001, 0x3040, 0x0040, 0x3024, 8, 0x3023, 8,
                              0x3022, 8, 0x3021, 8, 0x3038];
            let mut count = 0;
            ensure!(eglChooseConfig(display, attributes.as_ptr(), &mut egl.config, 1, &mut count) != 0 && count > 0,
                    "no GLES3 pbuffer EGL config: {:x}", eglGetError());
            egl.context = eglCreateContext(display, egl.config, ptr::null_mut(), [0x3098, 3, 0x3038].as_ptr());
            ensure!(!egl.context.is_null(), "eglCreateContext failed: {:x}", eglGetError());
            egl.surface = eglCreatePbufferSurface(display, egl.config, [0x3057, 16, 0x3056, 16, 0x3038].as_ptr());
            ensure!(!egl.surface.is_null(), "eglCreatePbufferSurface failed: {:x}", eglGetError());
            ensure!(eglMakeCurrent(display, egl.surface, egl.surface, egl.context) != 0,
                    "eglMakeCurrent failed: {:x}", eglGetError());
            info!("EGL GLES3 pbuffer context current");
            Ok(egl)
        }
    }
}

impl Drop for Egl {
    fn drop(&mut self) {
        // SAFETY: Destruction runs on the creating thread after all XR and GL objects.
        unsafe {
            eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            if !self.surface.is_null() { eglDestroySurface(self.display, self.surface); }
            if !self.context.is_null() { eglDestroyContext(self.display, self.context); }
            eglTerminate(self.display);
        }
    }
}

struct RenderTarget { framebuffer: glow::Framebuffer, depth: glow::Renderbuffer, width: i32, height: i32 }
struct Renderer {
    gl: glow::Context,
    _gles: libloading::Library,
    program: glow::Program,
    vao: glow::VertexArray,
    vertices: glow::Buffer,
    mvp: glow::UniformLocation,
    color: glow::UniformLocation,
    elements: glow::Buffer,
    touch_ranges: [(i32,i32);2],
    press: glow::UniformLocation,
    axes: glow::UniformLocation,
    local_eye: glow::UniformLocation,
    targets: Vec<RenderTarget>,
    desktop: Option<DesktopScreen>,
    video: Option<VideoScreen>,
    keyboard: Option<KeyboardRenderer>,
}

impl Renderer {
    fn new(views: &[xr::ViewConfigurationView]) -> Result<Self> {
        // SAFETY: EGL has a GLES3 context current on this thread. The library is
        // retained for at least as long as glow's loaded function pointers.
        unsafe {
            let gles = libloading::Library::new("libGLESv3.so")?;
            let gl = glow::Context::from_loader_function(|name| {
                let name = CString::new(name).expect("GL symbol contains NUL");
                let address = eglGetProcAddress(name.as_ptr());
                if !address.is_null() { address }
                else { gles.get::<*const c_void>(name.as_bytes_with_nul()).map(|symbol| *symbol).unwrap_or(ptr::null()) }
            });
            info!("GL_VERSION={} GL_RENDERER={}", gl.get_parameter_string(glow::VERSION), gl.get_parameter_string(glow::RENDERER));
            let program = gl.create_program().map_err(anyhow::Error::msg)?;
            for (kind, source) in [(glow::VERTEX_SHADER, VERTEX_SHADER), (glow::FRAGMENT_SHADER, FRAGMENT_SHADER)] {
                let shader = gl.create_shader(kind).map_err(anyhow::Error::msg)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let message = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    gl.delete_program(program);
                    bail!("GL shader compile: {message}");
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                let message = gl.get_program_info_log(program);
                gl.delete_program(program);
                bail!("GL program link: {message}");
            }
            let vao = gl.create_vertex_array().map_err(anyhow::Error::msg)?;
            let vertices = gl.create_buffer().map_err(anyhow::Error::msg)?;
            // Upload ordinary interleaved vertices. Avoid gl_VertexID indexing
            // into GLSL constant arrays: some Adreno compilers reject that path.
            let mut vertex_data = Vec::new();
            for v in cube_vertices().chunks_exact(4) {
                vertex_data.extend_from_slice(v);
                vertex_data.extend_from_slice(&[0.0;7]);
            }
            let mut indices = Vec::<u16>::new();
            let touch_ranges = [true,false].map(|left| {
                let mesh=touch_model::build(left);
                let offset=(vertex_data.len()/11) as u16;
                let start=(indices.len()*2) as i32;
                let count=mesh.indices.len() as i32;
                indices.extend(mesh.indices.iter().map(|i|offset+*i));
                for v in mesh.vertices {
                    vertex_data.extend_from_slice(&v.position.to_array());
                    vertex_data.push(1.);
                    vertex_data.extend_from_slice(&v.normal.to_array());
                    vertex_data.extend_from_slice(&v.color.to_array());
                    vertex_data.push(v.part);
                }
                (start,count)
            });
            let vertex_bytes: Vec<u8> = vertex_data.iter().flat_map(|value| value.to_ne_bytes()).collect();
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &vertex_bytes, glow::STATIC_DRAW);
            for (slot,size,offset) in [(0,3,0),(1,1,12),(2,3,16),(3,3,28),(4,1,40)] {
                gl.enable_vertex_attrib_array(slot);
                gl.vertex_attrib_pointer_f32(slot,size,glow::FLOAT,false,44,offset);
            }
            let elements=gl.create_buffer().map_err(anyhow::Error::msg)?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER,Some(elements));
            let index_bytes:Vec<u8>=indices.iter().flat_map(|i|i.to_ne_bytes()).collect();
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER,&index_bytes,glow::STATIC_DRAW);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let error = gl.get_error();
            ensure!(error == glow::NO_ERROR, "GLES cube VBO initialization error: 0x{error:x}");
            info!("GLES shaders linked; touch_models=ready triangles={} stride=44",indices.len()/3);
            let press=gl.get_uniform_location(program,"u_press").context("missing touch press")?;
            let axes=gl.get_uniform_location(program,"u_axes").context("missing touch axes")?;
            let local_eye=gl.get_uniform_location(program,"u_eye").context("missing touch eye")?;
            let mvp = gl.get_uniform_location(program, "u_mvp").context("missing u_mvp")?;
            let color = gl.get_uniform_location(program, "u_color").context("missing u_color")?;
            let mut targets = Vec::new();
            for view in views {
                let width = view.recommended_image_rect_width as i32;
                let height = view.recommended_image_rect_height as i32;
                let framebuffer = gl.create_framebuffer().map_err(anyhow::Error::msg)?;
                let depth = gl.create_renderbuffer().map_err(anyhow::Error::msg)?;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT24, width, height);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
                targets.push(RenderTarget { framebuffer, depth, width, height });
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            let error = gl.get_error();
            ensure!(error == glow::NO_ERROR, "GLES render target initialization error: 0x{error:x}");
            let desktop = match DesktopScreen::new(&gl) {
                Ok(screen) => Some(screen),
                Err(error) => {
                    info!("desktop_screen=unavailable error={error:#} fallback=connections");
                    None
                }
            };
            Ok(Self { gl, _gles: gles, program, vao, vertices, mvp, color, elements, touch_ranges, press, axes, local_eye, targets, desktop, video: None, keyboard: None })
        }
    }

    fn upload_desktop(&mut self, frame: &DecodedFrame) {
        if let Some(screen) = self.desktop.as_mut() {
            if let Err(error) = screen.upload(&self.gl, frame) {
                info!("desktop_upload=failed error={error:#} fallback=connections");
            }
        }
    }

    fn update_video(&mut self) {
        if let Some(video) = self.video.as_mut() {
            if let Err(error) = video.update() { info!("video_latch=failed error={error:#}"); }
        }
    }

    fn draw(&self, eye: usize, texture: u32, view: &xr::View, hands: &[HandState; 2], hud: bool,
            screen: Option<&ScreenGeometry>, quad_active: bool, room_active: bool,
            pointer: Option<(RayHit, Vec3)>, keyboard: Option<(&ScreenGeometry, &Keyboard)>,
            games: Option<(&ScreenGeometry, &GameMenu)>) -> Result<()> {
        let gl = &self.gl;
        let target = &self.targets[eye];
        let view_projection = projection(view.fov) * pose_matrix(view.pose).inverse();
        // SAFETY: The texture is the acquired/waited XR image; EGL is current,
        // and the shader, uniforms, framebuffer and VAO belong to this context.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.framebuffer));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D,
                Some(glow::NativeTexture(NonZeroU32::new(texture).context("XR image texture is zero")?)), 0);
            ensure!(gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE, "incomplete eye framebuffer");
            gl.viewport(0, 0, target.width, target.height);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            if quad_active || room_active { gl.clear_color(0.0, 0.0, 0.0, 0.0); }
            else { gl.clear_color(0.003, 0.008, 0.016, 1.0); }
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
        }
        if let Some(geometry) = screen.filter(|_| !quad_active) {
            if let Some(video) = self.video.as_ref().filter(|video| video.is_live()) {
                video.draw(gl, view_projection * geometry.model());
            } else if let Some(screen) = &self.desktop {
                screen.draw(gl, view_projection * geometry.model());
            }
            // Restore the proven cube VBO/program for controller markers.
            unsafe {
                gl.use_program(Some(self.program));
                gl.bind_vertex_array(Some(self.vao));
            }
        }
        if let Some(renderer) = self.keyboard.as_ref() {
            if games.is_some() || keyboard.is_some() || hud {
                // Panels overlay the desktop even in the video projection fallback.
                unsafe { gl.disable(glow::DEPTH_TEST); }
                let drawn = if let Some((plane, menu)) = games {
                    renderer.draw_game_menu(gl, view_projection * plane.model(), menu)
                } else if let Some((plane, keyboard)) = keyboard {
                    renderer.draw(gl, view_projection * plane.model(), keyboard)
                } else if let Some(screen) = screen.filter(|_| hud) {
                    let width = screen.size.width * 0.60;
                    let height = width / keyboard_render::HUD_ASPECT;
                    let origin = Vec3::new(0.0, screen.size.height * 0.5 + height * 0.68, 0.0);
                    let panel = pose_matrix(screen.pose) * Mat4::from_translation(origin)
                        * Mat4::from_scale(Vec3::new(width * 0.5, height * 0.5, 1.0));
                    renderer.draw_hud(gl, view_projection * panel)
                } else {
                    Ok(())
                };
                unsafe {
                    gl.enable(glow::DEPTH_TEST);
                    gl.use_program(Some(self.program));
                    gl.bind_vertex_array(Some(self.vao));
                }
                drawn?;
            }
        }
        if let Some((hit, origin)) = pointer {
            let delta = hit.world_position_m - origin;
            let length = delta.length();
            if length > 0.02 {
                let direction = delta / length;
                let color = [0.1, 0.82, 0.97];
                self.cube(view_projection, Mat4::from_scale_rotation_translation(Vec3::new(0.002, 0.002, length),
                    Quat::from_rotation_arc(Vec3::Z, direction), origin + delta * 0.5), color);
                self.cube(view_projection, Mat4::from_scale_rotation_translation(Vec3::splat(0.012),
                    Quat::IDENTITY, hit.world_position_m - direction * 0.008), color);
            }
        }
        for (index, hand) in hands.iter().enumerate() {
            if let Some(joints) = hand.joints {
                let color = if index == 0 { [0.15, 0.82, 0.95] } else { [0.4, 0.9, 1.0] };
                // Our own simple skeleton, using the proven interleaved cube
                // VBO. Only actual valid tracked hand samples reach this path.
                for (from, to) in [(1,0), (0,2), (2,3), (3,4), (4,5),
                    (0,6), (6,7), (7,8), (8,9), (9,10),
                    (0,11), (11,12), (12,13), (13,14), (14,15),
                    (0,16), (16,17), (17,18), (18,19), (19,20),
                    (0,21), (21,22), (22,23), (23,24), (24,25)] {
                    let a = joints[from].position;
                    let b = joints[to].position;
                    let start = Vec3::new(a.x, a.y, a.z);
                    let delta = Vec3::new(b.x, b.y, b.z) - start;
                    let length = delta.length();
                    if (0.001..0.18).contains(&length) {
                        self.cube(view_projection, Mat4::from_scale_rotation_translation(
                            Vec3::new(0.005, 0.005, length * 0.5),
                            Quat::from_rotation_arc(Vec3::Z, delta / length), start + delta * 0.5), color);
                    }
                }
                continue;
            }
            if let Some(pose) = hand.pose {
                let model=pose_matrix(pose);
                let eye=model.inverse().transform_point3(pose_matrix(view.pose).w_axis.truncate());
                let input=hand.touch;
                let (offset,count)=self.touch_ranges[index];
                // SAFETY: the two offset ranges address the immutable EBO on our VAO.
                unsafe {
                    gl.uniform_matrix_4_f32_slice(Some(&self.mvp),false,&(view_projection*model).to_cols_array());
                    gl.uniform_4_f32_slice(Some(&self.press),&input.analog);
                    gl.uniform_4_f32(Some(&self.axes),input.stick.x,input.stick.y,input.click as u8 as f32,input.side);
                    gl.uniform_3_f32(Some(&self.local_eye),eye.x,eye.y,eye.z);
                    gl.draw_elements(glow::TRIANGLES,count,glow::UNSIGNED_SHORT,offset);
                }
            }
        }
        unsafe {
            gl.bind_vertex_array(None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            // Submit GLES work before handing the image back to the compositor.
            gl.flush();
        }
        Ok(())
    }

    fn cube(&self, view_projection: Mat4, model: Mat4, color: [f32; 3]) {
        let matrix = (view_projection * model).to_cols_array();
        // SAFETY: draw() binds our program and VAO; the array has 16 floats.
        unsafe {
            self.gl.uniform_matrix_4_f32_slice(Some(&self.mvp), false, &matrix);
            self.gl.uniform_3_f32(Some(&self.color), color[0], color[1], color[2]);
            self.gl.draw_arrays(glow::TRIANGLES, 0, 36);
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: Renderer is destroyed before its current EGL context.
        unsafe {
            if let Some(video) = self.video.as_mut() { video.destroy(&self.gl); }
            if let Some(screen) = &self.desktop { screen.destroy(&self.gl); }
            if let Some(keyboard) = &self.keyboard { keyboard.destroy(&self.gl); }
            for target in &self.targets {
                self.gl.delete_framebuffer(target.framebuffer);
                self.gl.delete_renderbuffer(target.depth);
            }
            self.gl.delete_vertex_array(self.vao);
            self.gl.delete_buffer(self.vertices);
            self.gl.delete_buffer(self.elements);
            self.gl.delete_program(self.program);
        }
    }
}

fn pose_matrix(pose: xr::Posef) -> Mat4 {
    Mat4::from_rotation_translation(
        Quat::from_xyzw(pose.orientation.x, pose.orientation.y, pose.orientation.z, pose.orientation.w),
        Vec3::new(pose.position.x, pose.position.y, pose.position.z))
}

fn projection(fov: xr::Fovf) -> Mat4 {
    let (left, right, down, up) = (fov.angle_left.tan(), fov.angle_right.tan(), fov.angle_down.tan(), fov.angle_up.tan());
    let (near, far) = (0.05, 100.0);
    Mat4::from_cols_array(&[
        2.0 / (right - left), 0.0, 0.0, 0.0,
        0.0, 2.0 / (up - down), 0.0, 0.0,
        (right + left) / (right - left), (up + down) / (up - down), -(far + near) / (far - near), -1.0,
        0.0, 0.0, -(2.0 * far * near) / (far - near), 0.0,
    ])
}

/// 36 triangle vertices, each containing x/y/z and a face-lighting factor.
fn cube_vertices() -> Vec<f32> {
    const POSITIONS: [[f32; 3]; 8] = [
        [-1.0, -1.0, -1.0], [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0], [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0], [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0],
    ];
    const INDICES: [usize; 36] = [
        0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 4, 7, 0, 7, 3,
        1, 2, 6, 1, 6, 5, 3, 7, 6, 3, 6, 2, 0, 1, 5, 0, 5, 4,
    ];
    const SHADE: [f32; 6] = [0.55, 1.0, 0.72, 0.85, 1.0, 0.45];
    let mut vertices = Vec::with_capacity(36 * 4);
    for (vertex, position) in INDICES.iter().enumerate() {
        vertices.extend_from_slice(&POSITIONS[*position]);
        vertices.push(SHADE[vertex / 6]);
    }
    vertices
}

const VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;
layout(location=0) in vec3 a_position;
layout(location=1) in float a_shade;
layout(location=2) in vec3 a_normal;
layout(location=3) in vec3 a_albedo;
layout(location=4) in float a_part;
uniform mat4 u_mvp;
uniform vec3 u_color;
uniform vec3 u_eye;
uniform vec4 u_press;
uniform vec4 u_axes;
out mediump vec3 v_color;
void main() {
    vec3 p=a_position;
    v_color=u_color*a_shade;
    if (a_part>0.5) {
        float push=0.0;
        if (a_part==2.0) {
            float lever=clamp((dot(p,vec3(0.,0.79608,-0.60519))-0.017)*130.,0.,1.);
            p+=vec3(u_axes.x*0.003,-u_axes.z*0.0009-u_axes.y*0.00182,u_axes.z*0.0007-u_axes.y*0.00239)*lever;
            push=u_axes.z;
        } else if (a_part==3.0 || a_part==4.0) {
            push=a_part==3.0 ? u_press.z : u_press.w;
            p-=vec3(0.,0.0014,-0.00106)*push;
        } else if (a_part==5.0) {
            p.z+=0.004*u_press.x;
            push=u_press.x;
        } else if (a_part==6.0) {
            p.x+=u_axes.w*0.0025*u_press.y;
            push=u_press.y;
        } else if (a_part==7.0) {
            push=0.35+0.65*u_press.x;
        }
        vec3 n=a_normal;
        vec3 l=normalize(vec3(-0.49,0.71,0.51));
        vec3 v=normalize(u_eye-p);
        float diffuse=max(dot(n,l),0.);
        float edge=pow(1.-clamp(dot(n,v),0.,1.),3.);
        float spec=pow(max(dot(n,normalize(l+v)),0.),32.);
        v_color=a_albedo*(0.39+0.73*diffuse)+vec3(0.11,0.16,0.19)*edge+vec3(0.15)*spec;
        v_color+=vec3(0.02,0.45,0.70)*push;
    }
    gl_Position = u_mvp * vec4(p,1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"#version 300 es
precision mediump float;
in mediump vec3 v_color;
out vec4 out_color;
void main() { out_color = vec4(v_color,1.0); }
"#;
