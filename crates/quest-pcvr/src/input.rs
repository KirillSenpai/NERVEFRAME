// SPDX-License-Identifier: MIT OR Apache-2.0

use anyhow::{Context, Result, ensure};
use openstreamxr_pcvr_client::{
    Fov, FrameStamp, Hand, HandSkeleton, Motion, PcvrClient, Pose, TouchInput, TrackingSample,
    ViewParams,
};
use openxr as xr;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[path = "../../../src/hand_tracking.rs"]
mod hand_tracking;

use hand_tracking::{HandInput, Hands};

const HANDS: [Hand; 2] = [Hand::Left, Hand::Right];
const HAND_PATHS: [&str; 2] = ["/user/hand/left", "/user/hand/right"];
const INPUT_INTERVAL: Duration = Duration::from_millis(4);
const REPORT_MAX_AGE: Duration = Duration::from_millis(8);
const HAPTIC_MAX_AGE: Duration = Duration::from_millis(50);
const RETURN_HOLD: Duration = Duration::from_millis(1250);
const PASSTHROUGH_HOLD: Duration = Duration::from_millis(750);
const HAND_PASSTHROUGH_HOLD: Duration = Duration::from_millis(1500);
const HAND_RETURN_HOLD: Duration = Duration::from_millis(2000);
const HAND_MENU_PREFIX: Duration = Duration::from_millis(300);

struct WorkerState {
    // Held only during the XR calls, never during ALVR forwarding. Stopping the
    // session waits for any in-flight XR input call to finish.
    running: Mutex<bool>,
    stopping: AtomicBool,
    // Low bit is the current state; upper bits change on every transition. A
    // transient focus loss must still release buttons if the worker misses it.
    focus: AtomicU64,
    stream: AtomicU64,
    return_gesture: AtomicU64,
    // Serialize a local toggle with focus changes, so a completed hold from an
    // old focus epoch cannot change the requested state after a menu opens.
    local_gestures: Mutex<()>,
    passthrough_requested: AtomicBool,
}

fn set_epoch_flag(epoch: &AtomicU64, enabled: bool) {
    let _ = epoch.try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
        ((current & 1 != 0) != enabled).then(|| current.wrapping_add(1))
    });
}

struct SubmitReport {
    stamp: FrameStamp,
    vsync_queue: Duration,
    queued: Instant,
}

struct Feedback {
    hand: Hand,
    duration: Duration,
    frequency: f32,
    amplitude: f32,
    focus: u64,
    stream: u64,
    queued: Instant,
}

pub(crate) struct InputProducer {
    state: Arc<WorkerState>,
    reports: SyncSender<SubmitReport>,
    feedback: SyncSender<Feedback>,
    worker: Option<JoinHandle<()>>,
}

impl InputProducer {
    pub(crate) fn new(
        instance: xr::Instance,
        session: xr::Session<xr::OpenGlEs>,
        world: Arc<xr::Space>,
        peer: Arc<PcvrClient>,
        return_to_desktop: bool,
    ) -> Result<Self> {
        ensure!(
            instance.exts().khr_convert_timespec_time.is_some(),
            "PCVR tracking requires XR_KHR_convert_timespec_time"
        );
        let actions = TouchActions::new(&instance, &session)?;
        let hands = Hands::new(&session);
        let view_space =
            session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY)?;
        let state = Arc::new(WorkerState {
            running: Mutex::new(false),
            stopping: AtomicBool::new(false),
            focus: AtomicU64::new(0),
            stream: AtomicU64::new(0),
            return_gesture: AtomicU64::new(0),
            local_gestures: Mutex::new(()),
            passthrough_requested: AtomicBool::new(false),
        });
        let (reports, report_rx) = sync_channel(32);
        let (feedback, feedback_rx) = sync_channel(16);
        let worker_state = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("pcvr-input".into())
            .spawn(move || {
                InputWorker {
                    state: worker_state,
                    instance,
                    session,
                    world,
                    view_space,
                    actions,
                    hands,
                    hand_inputs: Mutex::new([HandInputLatch::default(); 2]),
                    peer,
                    return_to_desktop,
                    report_rx,
                    feedback_rx,
                }
                .run();
            })?;
        Ok(Self {
            state,
            reports,
            feedback,
            worker: Some(worker),
        })
    }

    pub(crate) fn set_running(&self, running: bool) {
        if !running {
            self.set_focused(false);
        }
        *self.state.running.lock().unwrap() = running;
        self.wake();
    }

    pub(crate) fn set_focused(&self, focused: bool) {
        let _local_gestures = self.state.local_gestures.lock().unwrap();
        set_epoch_flag(&self.state.focus, focused);
        self.wake();
    }

    pub(crate) fn passthrough_requested(&self) -> bool {
        self.state.passthrough_requested.load(Ordering::Acquire)
    }

    pub(crate) fn return_to_desktop(&self) -> bool {
        let gesture = self.state.return_gesture.load(Ordering::Acquire);
        gesture != 0 && gesture == self.state.focus.load(Ordering::Acquire)
    }

    pub(crate) fn new_stream(&self) {
        // Also advance if the caller observes another start without a stop.
        let _ = self
            .state
            .stream
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                Some((current & !1).wrapping_add(3))
            });
        self.wake();
    }

    pub(crate) fn end_stream(&self) {
        set_epoch_flag(&self.state.stream, false);
        self.wake();
    }

    pub(crate) fn submit(&self, stamp: FrameStamp, vsync_queue: Duration) -> bool {
        self.reports
            .try_send(SubmitReport {
                stamp,
                vsync_queue,
                queued: Instant::now(),
            })
            .is_ok()
    }

    pub(crate) fn haptic(&self, hand: Hand, duration: Duration, frequency: f32, amplitude: f32) {
        let focus = self.state.focus.load(Ordering::Acquire);
        let stream = self.state.stream.load(Ordering::Acquire);
        if focus & 1 != 0 && stream & 1 != 0 {
            let _ = self.feedback.try_send(Feedback {
                hand,
                duration,
                frequency,
                amplitude,
                focus,
                stream,
                queued: Instant::now(),
            });
        }
    }

    fn wake(&self) {
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
}

impl Drop for InputProducer {
    fn drop(&mut self) {
        self.state.stopping.store(true, Ordering::Release);
        self.wake();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct InputWorker {
    state: Arc<WorkerState>,
    instance: xr::Instance,
    session: xr::Session<xr::OpenGlEs>,
    world: Arc<xr::Space>,
    view_space: xr::Space,
    actions: TouchActions,
    hands: Option<Hands>,
    hand_inputs: Mutex<[HandInputLatch; 2]>,
    peer: Arc<PcvrClient>,
    return_to_desktop: bool,
    report_rx: Receiver<SubmitReport>,
    feedback_rx: Receiver<Feedback>,
}

struct Sample {
    head: Option<Motion>,
    hands: [Option<Motion>; 2],
    skeletons: [Option<HandSkeleton>; 2],
    buttons: [TouchState; 2],
    hand_gestures: HandGestures,
    time: Duration,
    views: Option<[ViewParams; 2]>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum InputSource {
    #[default]
    None,
    Touch,
    Hand,
}

fn release_changed_sources(
    buttons: &mut [TouchState; 2],
    previous: &mut [InputSource; 2],
    sources: [InputSource; 2],
) {
    for i in 0..2 {
        if previous[i] != sources[i] {
            // Even equal pressures from two different sources must include a
            // release. Keep it for one poll, then resume live Touch input.
            buttons[i] = TouchState::default();
        }
    }
    *previous = sources;
}

#[derive(Clone, Copy)]
struct GestureButtons {
    stick_clicks: [bool; 2],
    left_face_clicks: Option<[bool; 2]>,
    hands: HandGestures,
}

#[derive(Clone, Copy, Default)]
struct HandGestures {
    pinches: Option<[bool; 2]>,
    squeezes: Option<[bool; 2]>,
    valid: bool,
    released: bool,
    prefix: Option<HandGestureKind>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HandGestureKind {
    Pinch,
    Squeeze,
}

impl HandGestures {
    fn from_hands(hands: [Option<HandInput>; 2]) -> Self {
        let [Some(left), Some(right)] = hands else {
            return Self::default();
        };
        // Keep the two local gestures distinct from each other and from a
        // single hand's normal game actions. A source loss resets the hold.
        let right_open = right.pinch < 0.25 && right.squeeze < 0.25;
        Self {
            pinches: (left.squeeze < 0.35 && right.squeeze < 0.35)
                .then_some([left.pinch >= 0.8, right.pinch >= 0.8]),
            squeezes: (left.pinch < 0.35 && right.pinch < 0.35)
                .then_some([left.squeeze >= 0.8, right.squeeze >= 0.8]),
            valid: true,
            released: left.pinch < 0.25 && left.squeeze < 0.25 && right_open,
            prefix: if right_open && left.pinch >= 0.8 && left.squeeze < 0.35 {
                Some(HandGestureKind::Pinch)
            } else if right_open && left.squeeze >= 0.8 && left.pinch < 0.35 {
                Some(HandGestureKind::Squeeze)
            } else {
                None
            },
        }
    }
}

#[derive(Default)]
struct HandMenuPrefix {
    focus: u64,
    ready: bool,
    pending: Option<(HandGestureKind, Instant)>,
    captured: Option<HandGestureKind>,
}

impl HandMenuPrefix {
    /// Ordinary simultaneous two-hand game actions remain ordinary input.
    /// A local hold needs a deliberate left-first prefix with the right open.
    fn update(&mut self, focus: u64, hands: HandGestures, now: Instant) -> (bool, HandGestures) {
        if self.focus != focus || !hands.valid {
            *self = Self {
                focus,
                ..Self::default()
            };
        }
        if !hands.valid {
            return (false, HandGestures::default());
        }
        if hands.released {
            self.ready = true;
            self.pending = None;
            self.captured = None;
            return (false, HandGestures::default());
        }
        let mut just_captured = false;
        if self.captured.is_none() && self.ready {
            if let Some(kind) = hands.prefix {
                if self.pending.is_none_or(|(previous, _)| previous != kind) {
                    self.pending = Some((kind, now));
                }
                if self
                    .pending
                    .is_some_and(|(_, since)| now.duration_since(since) >= HAND_MENU_PREFIX)
                {
                    self.captured = Some(kind);
                    just_captured = true;
                }
            } else {
                self.pending = None;
            }
        }
        let Some(kind) = self.captured else {
            return (false, HandGestures::default());
        };
        // The prefix arms exactly its selected hold. Until both hands open,
        // neither gesture completion nor a partial release replays game input.
        let mut local = HandGestures::default();
        match kind {
            HandGestureKind::Pinch => {
                local.pinches = if just_captured {
                    Some([false; 2])
                } else {
                    hands.pinches
                };
            }
            HandGestureKind::Squeeze => {
                local.squeezes = if just_captured {
                    Some([false; 2])
                } else {
                    hands.squeezes
                };
            }
        }
        (true, local)
    }
}

#[derive(Clone, Copy, Default)]
struct HandInputLatch {
    epoch: (u64, u64),
    pinch_armed: bool,
    squeeze_armed: bool,
}

impl HandInputLatch {
    fn sample(&mut self, epoch: (u64, u64), hand: Option<HandInput>) -> TouchState {
        if self.epoch != epoch || hand.is_none() {
            *self = Self {
                epoch,
                ..Self::default()
            };
        }
        let Some(hand) = hand else {
            return TouchState::default();
        };
        let pinch = clamp(hand.pinch, 0.0, 1.0);
        let squeeze = clamp(hand.squeeze, 0.0, 1.0);
        let trigger = if self.pinch_armed {
            pinch
        } else {
            self.pinch_armed = pinch < 0.25;
            0.0
        };
        let grip = if self.squeeze_armed {
            squeeze
        } else {
            self.squeeze_armed = squeeze < 0.25;
            0.0
        };
        TouchState {
            trigger,
            trigger_touch: trigger > 0.1,
            grip,
            ..TouchState::default()
        }
    }
}

#[derive(Default)]
struct HoldGesture {
    focus: u64,
    armed: bool,
    held_since: Option<Instant>,
}

impl HoldGesture {
    fn update(
        &mut self,
        focus: u64,
        pressed: Option<[bool; 2]>,
        now: Instant,
        hold: Duration,
    ) -> bool {
        if self.focus != focus || pressed.is_none() {
            *self = Self {
                focus,
                ..Self::default()
            };
        }
        match pressed {
            Some([true, true]) if self.armed => {
                now.duration_since(*self.held_since.get_or_insert(now)) >= hold
            }
            _ => {
                self.armed |= pressed == Some([false, false]);
                self.held_since = None;
                false
            }
        }
    }
}

impl InputWorker {
    fn run(self) {
        let mut stream = 0;
        let mut focus = 0;
        let mut profiles_sent = false;
        let mut views_sent = false;
        let mut logged_tracking = false;
        let mut last_buttons = None;
        let neutral = [TouchState::default(); 2];
        let mut entries = Vec::with_capacity(24);
        let mut last_error_log = None::<Instant>;
        let mut return_gesture = self.return_to_desktop.then(HoldGesture::default);
        let mut passthrough_gesture = self.return_to_desktop.then(HoldGesture::default);
        let mut hand_return_gesture = self.return_to_desktop.then(HoldGesture::default);
        let mut hand_passthrough_gesture = self.return_to_desktop.then(HoldGesture::default);
        let mut previous_hand_sources = [false; 2];
        let mut previous_sources = [InputSource::None; 2];
        let mut hand_menu_prefix = HandMenuPrefix::default();

        while !self.state.stopping.load(Ordering::Acquire) {
            let tick = Instant::now();
            let next_stream = self.state.stream.load(Ordering::Acquire);
            let next_focus = self.state.focus.load(Ordering::Acquire);
            let focused = next_focus & 1 != 0;
            let mut ready = true;
            let mut gesture_buttons = None;

            if next_stream != stream {
                stream = next_stream;
                profiles_sent = false;
                views_sent = false;
                logged_tracking = false;
                last_buttons = None;
                previous_sources = [InputSource::None; 2];
                hand_menu_prefix = HandMenuPrefix::default();
            }
            if stream & 1 != 0 {
                if next_focus != focus || !focused {
                    // Release before sampling the newly focused controls, even
                    // when two focus changes happened between input polls.
                    ready = self.send_buttons(neutral, &mut last_buttons, &mut entries);
                }
                if ready {
                    if !profiles_sent {
                        profiles_sent = self.peer.send_touch_profiles().is_ok();
                    }
                    match self.sample(stream, next_focus, !views_sent) {
                        Ok(Some(mut sample)) => {
                            if self.state.focus.load(Ordering::Acquire) == next_focus
                                && self.state.stream.load(Ordering::Acquire) == stream
                            {
                                if return_gesture.is_some() {
                                    let (reserved, local_hands) = hand_menu_prefix.update(
                                        next_focus,
                                        sample.hand_gestures,
                                        tick,
                                    );
                                    sample.hand_gestures = local_hands;
                                    if reserved {
                                        sample.buttons = neutral;
                                        *self.hand_inputs.lock().unwrap() =
                                            [HandInputLatch::default(); 2];
                                    }
                                    let left = sample.buttons[0];
                                    gesture_buttons = Some(GestureButtons {
                                        stick_clicks: sample
                                            .buttons
                                            .map(|touch| touch.thumbstick_click),
                                        left_face_clicks: left
                                            .face_clicks_active
                                            .then_some([left.primary_click, left.secondary_click]),
                                        hands: sample.hand_gestures,
                                    });
                                }
                                if let Some(views) = sample.views {
                                    views_sent = self.peer.send_view_params(views).is_ok();
                                }
                                let sources = std::array::from_fn(|i| {
                                    if sample.hands[i].is_some() {
                                        InputSource::Touch
                                    } else if sample.skeletons[i].is_some() {
                                        InputSource::Hand
                                    } else {
                                        InputSource::None
                                    }
                                });
                                release_changed_sources(
                                    &mut sample.buttons,
                                    &mut previous_sources,
                                    sources,
                                );
                                self.send_buttons(sample.buttons, &mut last_buttons, &mut entries);
                                let hand_sources = sample.skeletons.map(|hand| hand.is_some());
                                if hand_sources != previous_hand_sources {
                                    crate::log_message(
                                        4,
                                        &format!(
                                            "pcvr_bare_hands left={} right={}",
                                            hand_sources[0], hand_sources[1]
                                        ),
                                    );
                                    previous_hand_sources = hand_sources;
                                }
                                if let Some(head) = sample.head.filter(|_| views_sent) {
                                    let [left, right] = sample.hands;
                                    let result = self.peer.send_tracking_with_skeletons(
                                        TrackingSample {
                                            poll_time: sample.time,
                                            head,
                                            left,
                                            right,
                                        },
                                        sample.skeletons,
                                    );
                                    if result.is_ok() && !logged_tracking {
                                        crate::log_message(
                                            4,
                                            &format!(
                                                "pcvr_tracking_started left={} right={}",
                                                left.is_some(),
                                                right.is_some()
                                            ),
                                        );
                                        logged_tracking = true;
                                    }
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            *self.hand_inputs.lock().unwrap() = [HandInputLatch::default(); 2];
                            self.send_buttons(neutral, &mut last_buttons, &mut entries);
                            if last_error_log
                                .is_none_or(|time| time.elapsed() >= Duration::from_secs(1))
                            {
                                crate::log_message(
                                    5,
                                    &format!("PCVR input sample failed: {error:#}"),
                                );
                                last_error_log = Some(Instant::now());
                            }
                        }
                    }
                }
            }
            if ready {
                focus = next_focus;
            }
            if let Some(gesture) = return_gesture.as_mut() {
                // The same gesture can leave PCVR while it waits for a stream.
                let buttons = if focused {
                    gesture_buttons.or_else(|| {
                        let mut buttons = self.sample_gesture_buttons(next_focus).ok().flatten()?;
                        let (_, local_hands) =
                            hand_menu_prefix.update(next_focus, buttons.hands, tick);
                        buttons.hands = local_hands;
                        Some(buttons)
                    })
                } else {
                    hand_menu_prefix.update(next_focus, HandGestures::default(), tick);
                    None
                };
                let pressed = buttons.map(|buttons| buttons.stick_clicks);
                let touch_confirmed = gesture.update(next_focus, pressed, tick, RETURN_HOLD);
                let hand_confirmed = hand_return_gesture.as_mut().is_some_and(|gesture| {
                    gesture.update(
                        next_focus,
                        buttons.and_then(|buttons| buttons.hands.squeezes),
                        tick,
                        HAND_RETURN_HOLD,
                    )
                });
                self.state.return_gesture.store(
                    if touch_confirmed || hand_confirmed {
                        next_focus
                    } else {
                        0
                    },
                    Ordering::Release,
                );

                if let Some(gesture) = passthrough_gesture.as_mut() {
                    let pressed = buttons.and_then(|buttons| buttons.left_face_clicks);
                    if gesture.update(next_focus, pressed, tick, PASSTHROUGH_HOLD) {
                        gesture.armed = false;
                        gesture.held_since = None;
                        let _local_gestures = self.state.local_gestures.lock().unwrap();
                        if self.state.focus.load(Ordering::Acquire) == next_focus {
                            self.state
                                .passthrough_requested
                                .fetch_xor(true, Ordering::AcqRel);
                        }
                    }
                }
                if let Some(gesture) = hand_passthrough_gesture.as_mut() {
                    let pressed = buttons.and_then(|buttons| buttons.hands.pinches);
                    if gesture.update(next_focus, pressed, tick, HAND_PASSTHROUGH_HOLD) {
                        gesture.armed = false;
                        gesture.held_since = None;
                        let _local_gestures = self.state.local_gestures.lock().unwrap();
                        if self.state.focus.load(Ordering::Acquire) == next_focus {
                            self.state
                                .passthrough_requested
                                .fetch_xor(true, Ordering::AcqRel);
                        }
                    }
                }
            }

            // Limit work per poll even when the producer fills the channel
            // while draining it. Stale reports would bias the latency estimate.
            for _ in 0..8 {
                let Ok(report) = self.report_rx.try_recv() else {
                    break;
                };
                let age = report.queued.elapsed();
                if age <= REPORT_MAX_AGE {
                    let _ = self
                        .peer
                        .report_submit(report.stamp, report.vsync_queue.saturating_sub(age));
                }
            }
            thread::park_timeout(INPUT_INTERVAL.saturating_sub(tick.elapsed()));
        }
        if self.state.stream.load(Ordering::Acquire) & 1 != 0 {
            self.send_buttons(neutral, &mut last_buttons, &mut entries);
        }
    }

    fn send_buttons(
        &self,
        buttons: [TouchState; 2],
        previous: &mut Option<[TouchState; 2]>,
        entries: &mut Vec<(Hand, TouchInput)>,
    ) -> bool {
        entries.clear();
        for (i, hand) in HANDS.into_iter().enumerate() {
            buttons[i].append_changes(hand, previous.map(|p| p[i]), entries);
        }
        if entries.is_empty() || self.peer.send_touch_inputs(entries).is_ok() {
            *previous = Some(buttons);
            true
        } else {
            false
        }
    }

    fn sample_gesture_buttons(&self, focus: u64) -> Result<Option<GestureButtons>> {
        let running = self.state.running.lock().unwrap();
        if !*running || self.state.focus.load(Ordering::Acquire) != focus {
            return Ok(None);
        }
        self.session.sync_actions(&[(&self.actions.set).into()])?;
        let click = &self.actions.thumbstick_click;
        let [left, right] = self.actions.hands;
        let primary = self.actions.primary_click.state(&self.session, left)?;
        let secondary = self.actions.secondary_click.state(&self.session, left)?;
        let (_, bare_hands) = self.input_sources(self.instance.now()?)?;
        Ok(Some(GestureButtons {
            stick_clicks: [
                action_state(click, &self.session, left)?,
                action_state(click, &self.session, right)?,
            ],
            left_face_clicks: (primary.is_active && secondary.is_active)
                .then_some([primary.current_state, secondary.current_state]),
            hands: HandGestures::from_hands(bare_hands),
        }))
    }

    fn input_sources(
        &self,
        time: xr::Time,
    ) -> Result<([Option<Motion>; 2], [Option<HandInput>; 2])> {
        let mut controllers = [None; 2];
        let mut bare_hands = self
            .hands
            .as_ref()
            .map_or([None; 2], |hands| hands.sample(&self.world, time));
        for i in 0..2 {
            if self
                .actions
                .grip_pose
                .is_active(&self.session, self.actions.hands[i])?
            {
                controllers[i] = motion(&self.actions.grip_spaces[i], &self.world, time)?;
            }
            if controllers[i].is_some() {
                // Keep the established Touch path, independently for each
                // hand. Never send a duplicate controller pose plus skeleton.
                bare_hands[i] = None;
            }
        }
        Ok((controllers, bare_hands))
    }

    fn sample(&self, stream: u64, focus: u64, needs_views: bool) -> Result<Option<Sample>> {
        let running = self.state.running.lock().unwrap();
        if !*running
            || self.state.stopping.load(Ordering::Acquire)
            || self.state.focus.load(Ordering::Acquire) != focus
            || self.state.stream.load(Ordering::Acquire) != stream
        {
            return Ok(None);
        }
        let focused = focus & 1 != 0;
        for _ in 0..16 {
            let Ok(event) = self.feedback_rx.try_recv() else {
                break;
            };
            if focused
                && event.focus == focus
                && event.stream == stream
                && event.queued.elapsed() <= HAPTIC_MAX_AGE
            {
                self.actions.vibrate(&self.session, event);
            }
        }

        if focused {
            self.session.sync_actions(&[(&self.actions.set).into()])?;
        }
        let time = self.instance.now()?;
        let head = motion(&self.view_space, &self.world, time)?;
        let mut hands = [None; 2];
        let mut skeletons = [None; 2];
        let mut buttons = [TouchState::default(); 2];
        let mut hand_gestures = HandGestures::default();
        let mut hand_inputs = self.hand_inputs.lock().unwrap();
        if focused {
            let (controllers, bare_hands) = self.input_sources(time)?;
            hands = controllers;
            hand_gestures = HandGestures::from_hands(bare_hands);
            for i in 0..2 {
                let hand_buttons = hand_inputs[i].sample((stream, focus), bare_hands[i]);
                if controllers[i].is_some() {
                    buttons[i] = self.actions.read(&self.session, i)?;
                } else if let Some(hand) = bare_hands[i] {
                    // ALVR derives the hand root from these STAGE-space joints;
                    // send no controller Motion for the same bare hand.
                    skeletons[i] = Some(hand.joints.map(pose));
                    buttons[i] = hand_buttons;
                }
            }
        } else {
            *hand_inputs = [HandInputLatch::default(); 2];
        }
        drop(hand_inputs);
        let views = if needs_views {
            let (flags, eyes) = self.session.locate_views(
                xr::ViewConfigurationType::PRIMARY_STEREO,
                time,
                &self.view_space,
            )?;
            if flags.contains(
                xr::ViewStateFlags::ORIENTATION_VALID | xr::ViewStateFlags::POSITION_VALID,
            ) && let [left, right] = eyes.as_slice()
            {
                Some([*left, *right].map(view_params))
            } else {
                None
            }
        } else {
            None
        };
        let time = monotonic_time(&self.instance, time)?;
        Ok(Some(Sample {
            head,
            hands,
            skeletons,
            buttons,
            hand_gestures,
            time,
            views,
        }))
    }
}

pub(crate) fn monotonic_time(instance: &xr::Instance, time: xr::Time) -> Result<Duration> {
    let extension = instance
        .exts()
        .khr_convert_timespec_time
        .as_ref()
        .context("XR_KHR_convert_timespec_time unavailable")?;
    let mut value = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: Loaded extension belongs to this instance, and value is writable
    // for the duration of the call. The runtime owns the XrTime mapping.
    let result =
        unsafe { (extension.convert_time_to_timespec_time)(instance.as_raw(), time, &mut value) };
    ensure!(
        result == xr::sys::Result::SUCCESS,
        "XrTime conversion failed: {result:?}"
    );
    ensure!(
        value.tv_sec >= 0 && (0..1_000_000_000).contains(&value.tv_nsec),
        "invalid monotonic time"
    );
    Ok(Duration::new(value.tv_sec as u64, value.tv_nsec as u32))
}

fn pose(pose: xr::Posef) -> Pose {
    let q = pose.orientation;
    Pose {
        orientation_xyzw: [q.x, q.y, q.z, q.w],
        position_m: vector(pose.position),
    }
}

fn vector(v: xr::Vector3f) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn view_params(view: xr::View) -> ViewParams {
    ViewParams {
        pose: pose(view.pose),
        fov: Fov {
            left: view.fov.angle_left,
            right: view.fov.angle_right,
            up: view.fov.angle_up,
            down: view.fov.angle_down,
        },
    }
}

fn motion(space: &xr::Space, world: &xr::Space, time: xr::Time) -> Result<Option<Motion>> {
    let (location, velocity) = space.relate(world, time)?;
    if !location.location_flags.contains(
        xr::SpaceLocationFlags::ORIENTATION_VALID | xr::SpaceLocationFlags::POSITION_VALID,
    ) {
        return Ok(None);
    }
    Ok(Some(Motion {
        pose: pose(location.pose),
        linear_velocity_m_s: if velocity
            .velocity_flags
            .contains(xr::SpaceVelocityFlags::LINEAR_VALID)
        {
            vector(velocity.linear_velocity)
        } else {
            [0.0; 3]
        },
        angular_velocity_rad_s: if velocity
            .velocity_flags
            .contains(xr::SpaceVelocityFlags::ANGULAR_VALID)
        {
            vector(velocity.angular_velocity)
        } else {
            [0.0; 3]
        },
    }))
}

#[derive(Clone, Copy, Default)]
struct TouchState {
    face_clicks_active: bool,
    primary_click: bool,
    secondary_click: bool,
    primary_touch: bool,
    secondary_touch: bool,
    menu_click: bool,
    trigger: f32,
    trigger_touch: bool,
    grip: f32,
    thumbstick: [f32; 2],
    thumbstick_click: bool,
    thumbstick_touch: bool,
    thumbrest_touch: bool,
}

impl TouchState {
    fn append_changes(
        self,
        hand: Hand,
        previous: Option<Self>,
        entries: &mut Vec<(Hand, TouchInput)>,
    ) {
        macro_rules! changed {
            ($field:ident, $variant:ident) => {
                if previous.is_none_or(|p| self.$field != p.$field) {
                    entries.push((hand, TouchInput::$variant(self.$field)));
                }
            };
        }
        changed!(primary_click, PrimaryClick);
        changed!(secondary_click, SecondaryClick);
        changed!(primary_touch, PrimaryTouch);
        changed!(secondary_touch, SecondaryTouch);
        if hand == Hand::Left {
            changed!(menu_click, MenuClick);
        }
        changed!(trigger, Trigger);
        changed!(trigger_touch, TriggerTouch);
        changed!(grip, Grip);
        changed!(thumbstick, Thumbstick);
        changed!(thumbstick_click, ThumbstickClick);
        changed!(thumbstick_touch, ThumbstickTouch);
        changed!(thumbrest_touch, ThumbrestTouch);
    }
}

struct TouchActions {
    set: xr::ActionSet,
    hands: [xr::Path; 2],
    grip_pose: xr::Action<xr::Posef>,
    grip_spaces: [xr::Space; 2],
    primary_click: xr::Action<bool>,
    secondary_click: xr::Action<bool>,
    primary_touch: xr::Action<bool>,
    secondary_touch: xr::Action<bool>,
    menu_click: xr::Action<bool>,
    trigger: xr::Action<f32>,
    trigger_touch: xr::Action<bool>,
    grip: xr::Action<f32>,
    thumbstick: xr::Action<xr::Vector2f>,
    thumbstick_click: xr::Action<bool>,
    thumbstick_touch: xr::Action<bool>,
    thumbrest_touch: xr::Action<bool>,
    haptic: xr::Action<xr::Haptic>,
}

impl TouchActions {
    fn new(instance: &xr::Instance, session: &xr::Session<xr::OpenGlEs>) -> Result<Self> {
        let set = instance.create_action_set("pcvr_touch", "PCVR Touch controllers", 0)?;
        let hands = [
            instance.string_to_path(HAND_PATHS[0])?,
            instance.string_to_path(HAND_PATHS[1])?,
        ];
        let mut bindings = Vec::new();
        macro_rules! action {
            ($name:ident, $label:literal, $left:literal, $right:literal) => {
                let $name = set.create_action(stringify!($name), $label, &hands)?;
                bindings.push(xr::Binding::new(
                    &$name,
                    instance.string_to_path(concat!("/user/hand/left/", $left))?,
                ));
                bindings.push(xr::Binding::new(
                    &$name,
                    instance.string_to_path(concat!("/user/hand/right/", $right))?,
                ));
            };
        }
        action!(grip_pose, "Grip pose", "input/grip/pose", "input/grip/pose");
        action!(primary_click, "X or A", "input/x/click", "input/a/click");
        action!(secondary_click, "Y or B", "input/y/click", "input/b/click");
        action!(
            primary_touch,
            "X or A touch",
            "input/x/touch",
            "input/a/touch"
        );
        action!(
            secondary_touch,
            "Y or B touch",
            "input/y/touch",
            "input/b/touch"
        );
        action!(
            trigger,
            "Trigger pressure",
            "input/trigger/value",
            "input/trigger/value"
        );
        action!(
            trigger_touch,
            "Trigger touch",
            "input/trigger/touch",
            "input/trigger/touch"
        );
        action!(
            grip,
            "Grip pressure",
            "input/squeeze/value",
            "input/squeeze/value"
        );
        action!(
            thumbstick,
            "Thumbstick",
            "input/thumbstick",
            "input/thumbstick"
        );
        action!(
            thumbstick_click,
            "Thumbstick click",
            "input/thumbstick/click",
            "input/thumbstick/click"
        );
        action!(
            thumbstick_touch,
            "Thumbstick touch",
            "input/thumbstick/touch",
            "input/thumbstick/touch"
        );
        action!(
            thumbrest_touch,
            "Thumbrest touch",
            "input/thumbrest/touch",
            "input/thumbrest/touch"
        );
        action!(
            haptic,
            "Controller vibration",
            "output/haptic",
            "output/haptic"
        );
        let menu_click = set.create_action("menu_click", "Left menu button", &hands[..1])?;
        bindings.push(xr::Binding::new(
            &menu_click,
            instance.string_to_path("/user/hand/left/input/menu/click")?,
        ));
        instance
            .suggest_interaction_profile_bindings(
                instance.string_to_path("/interaction_profiles/oculus/touch_controller")?,
                &bindings,
            )
            .context("binding Quest Touch controls")?;
        session.attach_action_sets(&[&set])?;
        let grip_spaces = [
            grip_pose.create_space(session, hands[0], xr::Posef::IDENTITY)?,
            grip_pose.create_space(session, hands[1], xr::Posef::IDENTITY)?,
        ];
        Ok(Self {
            set,
            hands,
            grip_pose,
            grip_spaces,
            primary_click,
            secondary_click,
            primary_touch,
            secondary_touch,
            menu_click,
            trigger,
            trigger_touch,
            grip,
            thumbstick,
            thumbstick_click,
            thumbstick_touch,
            thumbrest_touch,
            haptic,
        })
    }

    fn read(&self, session: &xr::Session<xr::OpenGlEs>, hand: usize) -> Result<TouchState> {
        let path = self.hands[hand];
        let stick = action_state(&self.thumbstick, session, path)?;
        let primary = self.primary_click.state(session, path)?;
        let secondary = self.secondary_click.state(session, path)?;
        Ok(TouchState {
            face_clicks_active: primary.is_active && secondary.is_active,
            primary_click: primary.is_active && primary.current_state,
            secondary_click: secondary.is_active && secondary.current_state,
            primary_touch: action_state(&self.primary_touch, session, path)?,
            secondary_touch: action_state(&self.secondary_touch, session, path)?,
            menu_click: hand == 0 && action_state(&self.menu_click, session, path)?,
            trigger: clamp(action_state(&self.trigger, session, path)?, 0.0, 1.0),
            trigger_touch: action_state(&self.trigger_touch, session, path)?,
            grip: clamp(action_state(&self.grip, session, path)?, 0.0, 1.0),
            thumbstick: [clamp(stick.x, -1.0, 1.0), clamp(stick.y, -1.0, 1.0)],
            thumbstick_click: action_state(&self.thumbstick_click, session, path)?,
            thumbstick_touch: action_state(&self.thumbstick_touch, session, path)?,
            thumbrest_touch: action_state(&self.thumbrest_touch, session, path)?,
        })
    }

    fn vibrate(&self, session: &xr::Session<xr::OpenGlEs>, event: Feedback) {
        let index = usize::from(event.hand == Hand::Right);
        let result = if event.duration.is_zero() || event.amplitude == 0.0 {
            self.haptic.stop_feedback(session, self.hands[index])
        } else {
            // The adapter validates the duration, frequency and amplitude.
            let feedback = xr::HapticVibration::new()
                .duration(xr::Duration::from_nanos(event.duration.as_nanos() as i64))
                .frequency(event.frequency)
                .amplitude(event.amplitude);
            self.haptic
                .apply_feedback(session, self.hands[index], &feedback)
        };
        if let Err(error) = result {
            crate::log_message(5, &format!("PCVR haptics error: {error}"));
        }
    }
}

fn action_state<T: xr::ActionInput + Default>(
    action: &xr::Action<T>,
    session: &xr::Session<xr::OpenGlEs>,
    path: xr::Path,
) -> Result<T> {
    let state = action.state(session, path)?;
    Ok(if state.is_active {
        state.current_state
    } else {
        T::default()
    })
}

fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand(pinch: f32, squeeze: f32) -> HandInput {
        HandInput {
            grip: xr::Posef::IDENTITY,
            aim: xr::Posef::IDENTITY,
            pinch,
            squeeze,
            joints: [xr::Posef::IDENTITY; 26],
        }
    }

    #[test]
    fn hand_buttons_require_release_after_acquisition_and_tracking_loss() {
        let mut latch = HandInputLatch::default();
        let epoch = (3, 1);
        let closed = Some(hand(1.0, 1.0));
        let open = Some(hand(0.0, 0.0));
        let buttons = latch.sample(epoch, closed);
        assert_eq!((buttons.trigger, buttons.grip), (0.0, 0.0));
        latch.sample(epoch, open);
        let buttons = latch.sample(epoch, closed);
        assert_eq!((buttons.trigger, buttons.grip), (1.0, 1.0));
        let buttons = latch.sample(epoch, None);
        assert_eq!((buttons.trigger, buttons.grip), (0.0, 0.0));
        let buttons = latch.sample(epoch, closed);
        assert_eq!((buttons.trigger, buttons.grip), (0.0, 0.0));
    }

    #[test]
    fn focus_and_stream_changes_disarm_hand_buttons_independently() {
        let mut latch = HandInputLatch::default();
        for epoch in [(3, 1), (3, 3), (5, 3)] {
            let buttons = latch.sample(epoch, Some(hand(0.9, 0.8)));
            assert_eq!((buttons.trigger, buttons.grip), (0.0, 0.0));
            latch.sample(epoch, Some(hand(0.0, 0.9)));
            let buttons = latch.sample(epoch, Some(hand(0.7, 0.9)));
            assert_eq!((buttons.trigger, buttons.grip), (0.7, 0.0));
            latch.sample(epoch, Some(hand(0.0, 0.0)));
            let buttons = latch.sample(epoch, Some(hand(0.7, 0.9)));
            assert_eq!((buttons.trigger, buttons.grip), (0.7, 0.9));
        }
    }

    #[test]
    fn source_change_releases_equal_pressures_without_interrupting_other_hand() {
        let held = TouchState {
            trigger: 1.0,
            grip: 1.0,
            ..TouchState::default()
        };
        let mut buttons = [held; 2];
        let mut previous = [InputSource::Hand, InputSource::Touch];
        let sources = [InputSource::Touch; 2];
        release_changed_sources(&mut buttons, &mut previous, sources);
        assert_eq!((buttons[0].trigger, buttons[0].grip), (0.0, 0.0));
        assert_eq!((buttons[1].trigger, buttons[1].grip), (1.0, 1.0));
        buttons = [held; 2];
        release_changed_sources(&mut buttons, &mut previous, sources);
        assert_eq!((buttons[0].trigger, buttons[0].grip), (1.0, 1.0));
    }

    #[test]
    fn local_hand_gestures_require_two_hands_and_are_mutually_exclusive() {
        let pinch = Some(hand(1.0, 0.0));
        let fist = Some(hand(0.0, 1.0));
        let gestures = HandGestures::from_hands([pinch, pinch]);
        assert_eq!(gestures.pinches, Some([true, true]));
        assert_eq!(gestures.squeezes, None);
        let gestures = HandGestures::from_hands([fist, fist]);
        assert_eq!(gestures.pinches, None);
        assert_eq!(gestures.squeezes, Some([true, true]));
        let gestures = HandGestures::from_hands([pinch, None]);
        assert_eq!(gestures.pinches, None);
        assert_eq!(gestures.squeezes, None);
    }

    #[test]
    fn local_hold_requires_neutral_and_rearms_after_focus_or_hand_loss() {
        let mut gesture = HoldGesture::default();
        let time = Instant::now();
        let hold = Duration::from_millis(1500);
        let pressed = Some([true, true]);
        assert!(!gesture.update(1, pressed, time, hold));
        assert!(!gesture.update(1, pressed, time + hold, hold));
        assert!(!gesture.update(1, Some([false, false]), time + hold, hold));
        assert!(!gesture.update(1, pressed, time + hold, hold));
        assert!(gesture.update(1, pressed, time + hold * 2, hold));
        assert!(!gesture.update(3, pressed, time + hold * 3, hold));
        assert!(!gesture.update(3, Some([false, false]), time + hold * 3, hold));
        assert!(!gesture.update(3, pressed, time + hold * 3, hold));
        assert!(!gesture.update(3, None, time + hold * 4, hold));
        assert!(!gesture.update(3, pressed, time + hold * 5, hold));
    }

    #[test]
    fn simultaneous_game_actions_do_not_capture_the_local_hand_menu() {
        let mut prefix = HandMenuPrefix::default();
        let time = Instant::now();
        let open = HandGestures::from_hands([Some(hand(0.0, 0.0)); 2]);
        let both = HandGestures::from_hands([Some(hand(1.0, 0.0)); 2]);
        assert!(!prefix.update(1, open, time).0);
        assert!(!prefix.update(1, both, time).0);
        assert!(!prefix.update(1, both, time + HAND_PASSTHROUGH_HOLD).0);
    }

    #[test]
    fn left_prefix_reserves_only_after_its_hold_and_until_both_hands_open() {
        let mut prefix = HandMenuPrefix::default();
        let time = Instant::now();
        let open_hand = Some(hand(0.0, 0.0));
        let pinched = Some(hand(1.0, 0.0));
        let open = HandGestures::from_hands([open_hand; 2]);
        let left = HandGestures::from_hands([pinched, open_hand]);
        let both = HandGestures::from_hands([pinched; 2]);
        prefix.update(1, open, time);
        assert!(!prefix.update(1, left, time).0);
        let (reserved, arm) = prefix.update(1, left, time + HAND_MENU_PREFIX);
        assert!(reserved);
        assert_eq!(arm.pinches, Some([false, false]));
        let (reserved, hold) = prefix.update(1, both, time + HAND_MENU_PREFIX);
        assert!(reserved);
        assert_eq!(hold.pinches, Some([true, true]));
        assert_eq!(hold.squeezes, None);
        assert!(prefix.update(1, left, time + HAND_PASSTHROUGH_HOLD).0);
        assert!(!prefix.update(1, open, time + HAND_PASSTHROUGH_HOLD).0);
    }

    #[test]
    fn local_prefix_requires_new_open_hands_after_focus_or_tracking_loss() {
        let mut prefix = HandMenuPrefix::default();
        let time = Instant::now();
        let open_hand = Some(hand(0.0, 0.0));
        let fist = Some(hand(0.0, 1.0));
        let open = HandGestures::from_hands([open_hand; 2]);
        let left = HandGestures::from_hands([fist, open_hand]);
        assert!(!prefix.update(1, left, time).0);
        assert!(!prefix.update(1, left, time + HAND_MENU_PREFIX).0);
        prefix.update(1, open, time + HAND_MENU_PREFIX);
        prefix.update(1, left, time + HAND_MENU_PREFIX);
        assert!(prefix.update(1, left, time + HAND_MENU_PREFIX * 2).0);
        assert!(!prefix.update(3, left, time + HAND_MENU_PREFIX * 3).0);
        prefix.update(3, open, time + HAND_MENU_PREFIX * 3);
        prefix.update(3, left, time + HAND_MENU_PREFIX * 3);
        assert!(prefix.update(3, left, time + HAND_MENU_PREFIX * 4).0);
        assert!(
            !prefix
                .update(3, HandGestures::default(), time + HAND_MENU_PREFIX * 4)
                .0
        );
        assert!(!prefix.update(3, left, time + HAND_MENU_PREFIX * 5).0);
    }
}
