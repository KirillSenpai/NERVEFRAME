// SPDX-License-Identifier: MIT OR Apache-2.0
//! Spatial navigation, shared by Touch and hand rays. Coordinates belong to
//! the panel, not the current screen resolution or the projection swapchain.
use crate::lan::{Snapshot, State};
use std::sync::Arc;

pub const WIDTH: f32 = 1200.0;
pub const HEIGHT: f32 = 660.0;
pub const PANEL_ASPECT: f32 = WIDTH / HEIGHT;
pub const HOST_ROWS: usize = 3;
pub const PIN_LENGTH: usize = 8;
const PRESS: f32 = 0.65;
const RELEASE: f32 = 0.4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GameState {
    #[default]
    NoLink,
    Checking,
    Ready,
    SteamMissing,
    SteamVrMissing,
    TheLabMissing,
    Sending,
    Queued,
    LaunchFailed,
    Busy,
    Unavailable,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Page {
    #[default]
    Hosts,
    Games,
    Display,
    System,
    Pair(u64),
    Forget(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GameAction {
    Show(Page),
    LaunchTheLab,
    EnterPcvr,
    Refresh,
    Close,
    Select(u64),
    NextHosts,
    PreviousHosts,
    Digit(u8),
    Erase,
    Submit(u64),
    Forget,
    Room,
    Keyboard,
    Display(ScreenEdit),
    Motion,
    Sound,
    Hud,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScreenEdit {
    Recenter,
    Follow,
    Larger,
    Smaller,
    Nearer,
    Farther,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DisplayState {
    pub video: Option<(u32, u32)>,
    pub codec: &'static str,
    pub control: bool,
    pub room: bool,
    pub follow: bool,
    pub scale_percent: u16,
    pub muted: bool,
    pub reduce_motion: bool,
    pub hud: bool,
    pub stats: Stats,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stats {
    pub latches_per_sec: Option<u16>,
    pub frame_p95_tenths_ms: Option<u16>,
}

#[derive(Clone, Copy, Debug)]
pub struct Button {
    pub rect: [f32; 4],
    pub action: GameAction,
    pub enabled: bool,
}

impl Button {
    fn hit(self, [u, v]: [f32; 2]) -> bool {
        let [x, y, width, height] = self.rect;
        self.enabled && (x..=x + width).contains(&(u * WIDTH))
            && (y..=y + height).contains(&(v * HEIGHT))
    }
}

pub struct GameMenu {
    pub network: Arc<Snapshot>,
    pub display: DisplayState,
    pub page: Page,
    pub host_offset: usize,
    pub buttons: Vec<Button>,
    pub revision: u64,
    pub automatic: bool,
    state: GameState,
    hovered: Option<usize>,
    armed: bool,
    trigger_down: bool,
    code: String,
}

impl GameMenu {
    pub fn new(network: Arc<Snapshot>) -> Self {
        let mut menu = Self {
            network,
            page: Page::Hosts,
            display: DisplayState::default(),
            buttons: Vec::with_capacity(20),
            revision: 0,
            host_offset: 0,
            state: GameState::NoLink,
            automatic: false,
            hovered: None,
            armed: false,
            trigger_down: false,
            code: String::with_capacity(PIN_LENGTH),
        };
        menu.rebuild();
        menu
    }

    pub fn state(&self) -> GameState { self.state }

    pub fn set_state(&mut self, state: GameState) {
        if self.state != state {
            self.state = state;
            self.rebuild();
        }
    }

    pub fn show(&mut self, page: Page, automatic: bool) {
        self.page = page;
        self.automatic = automatic;
        self.code.clear();
        self.reset_input();
        self.rebuild();
    }

    pub fn sync(&mut self, network: Arc<Snapshot>, display: DisplayState) {
        let list_changed = self.network.hosts != network.hosts;
        let visible_display = |value: DisplayState| match self.page {
            Page::System => value,
            Page::Display => DisplayState { stats: Stats::default(), ..value },
            _ => DisplayState { video: value.video, ..Default::default() },
        };
        let mut redraw = visible_display(self.display) != visible_display(display)
            || self.network.state != network.state
            || (matches!(self.page, Page::Hosts | Page::Pair(_) | Page::Forget(_)) && self.network != network);
        if list_changed && self.page == Page::Hosts {
            // A discovery update must never turn a pointer press into a
            // selection of a different computer at the same row.
            self.reset_input();
            if self.host_offset >= network.hosts.len() { self.host_offset = 0; }
        }
        let invalid = match self.page {
            Page::Pair(id) => !network.hosts.iter().any(|h| h.id == id && !h.trusted),
            Page::Forget(id) => network.selected != Some(id),
            _ => false,
        };
        self.network = network;
        self.display = display;
        if invalid {
            self.show(Page::Hosts, false);
            redraw = false;
        }
        if redraw { self.rebuild(); }
    }

    pub fn hovered(&self) -> Option<usize> { self.hovered }
    pub fn code_len(&self) -> usize { self.code.len() }
    pub fn take_code(&mut self) -> String { std::mem::take(&mut self.code) }

    pub fn reset_input(&mut self) {
        self.hovered = None;
        self.armed = false;
        self.trigger_down = false;
    }

    pub fn dismiss(&mut self) {
        self.reset_input();
        self.code.clear();
        // The owner cancels in-flight game requests on dismissal. A lost
        // focus while launching must not leave the next panel disabled.
        self.state = GameState::NoLink;
        self.automatic = false;
    }

    fn rebuild(&mut self) {
        use GameAction::*;
        self.revision = self.revision.wrapping_add(1);
        self.buttons.clear();
        self.hovered = None;
        let busy = self.network.state == State::Pairing;
        let pending = matches!(self.state, GameState::Sending | GameState::Queued) || busy;
        let live = self.display.video.is_some();
        let mut add = |rect, action, enabled| self.buttons.push(Button { rect, action, enabled });
        for (row, page) in [Page::Hosts, Page::Games, Page::Display, Page::System].into_iter().enumerate() {
            add([24., 127. + 88. * row as f32, 259., 74.], Show(page), !pending);
        }
        if live {
            add([24., 544., 259., 78.], Close, !pending);
        } else if self.page != Page::Games {
            add([24., 544., 259., 78.], EnterPcvr, !pending);
        }
        match self.page {
            Page::Hosts => {
                for (i, host) in self.network.hosts.iter().skip(self.host_offset).take(HOST_ROWS).enumerate() {
                    let action = if host.trusted { Select(host.id) } else { Show(Page::Pair(host.id)) };
                    add([336., 212. + 98. * i as f32, 823., 86.], action, !busy);
                }
                if let Some(id) = self.network.selected {
                    add([336., 529., 355., 75.], Show(Page::Forget(id)), !busy);
                }
                if self.network.hosts.len() > HOST_ROWS {
                    add([930., 529., 106., 75.], PreviousHosts, self.host_offset > 0);
                    add([1053., 529., 106., 75.], NextHosts, self.host_offset + HOST_ROWS < self.network.hosts.len());
                }
            }
            Page::Pair(id) => {
                for index in 0..10 {
                    let digit = (index + 1) % 10;
                    let (x, y) = if digit == 0 { (1, 3) } else { (index % 3, index / 3) };
                    add([767. + 134. * x as f32, 189. + 105. * y as f32, 121., 92.], Digit(digit), self.code.len() < PIN_LENGTH && !busy);
                }
                add([767., 504., 121., 92.], Erase, !self.code.is_empty() && !busy);
                add([1035., 504., 121., 92.], Submit(id), self.code.len() == PIN_LENGTH && !busy);
                add([336., 504., 355., 92.], Show(Page::Hosts), !busy);
            }
            Page::Forget(_) => {
                add([336., 405., 378., 105.], Show(Page::Hosts), true);
                add([740., 405., 418., 105.], Forget, true);
            }
            Page::Games => {
                add([336., 216., 393., 210.], LaunchTheLab, self.state == GameState::Ready);
                add([749., 216., 409., 210.], EnterPcvr, !pending);
                add([861., 498., 297., 85.], Refresh, !pending && self.state != GameState::Checking);
            }
            Page::Display => {
                add([336., 193., 393., 85.], Room, true);
                add([749., 193., 409., 85.], Display(ScreenEdit::Follow), live);
                for (index, edit) in [ScreenEdit::Smaller, ScreenEdit::Larger, ScreenEdit::Nearer, ScreenEdit::Farther].into_iter().enumerate() {
                    add([336. + 208. * index as f32, 326., 194., 86.], Display(edit), live);
                }
                add([336., 452., 393., 85.], Display(ScreenEdit::Recenter), live);
                add([749., 452., 409., 85.], Keyboard, live && self.display.control);
            }
            Page::System => {
                add([336., 203., 823., 82.], Motion, true);
                add([336., 298., 823., 82.], Sound, true);
                add([336., 393., 823., 82.], Hud, true);
            }
        }
    }

    /// The caller disables input when focus or tracking is lost. A held press
    /// stays consumed across asynchronous readiness changes and page changes.
    pub fn update(&mut self, uv: Option<[f32; 2]>, trigger: f32, active: bool) -> Option<GameAction> {
        if !active || !trigger.is_finite() {
            self.reset_input();
            return None;
        }
        self.hovered = uv.and_then(|uv| self.buttons.iter().position(|button| button.hit(uv)));
        if !self.armed {
            self.armed = trigger < RELEASE;
            return None;
        }
        let down = trigger >= if self.trigger_down { RELEASE } else { PRESS };
        let rising = down && !self.trigger_down;
        self.trigger_down = down;
        if !rising { return None; }
        let action = self.buttons[self.hovered?].action;
        self.automatic = false;
        match action {
            GameAction::Show(page) => {
                self.show(page, false);
                return Some(action);
            }
            GameAction::NextHosts => self.host_offset += HOST_ROWS,
            GameAction::PreviousHosts => self.host_offset = self.host_offset.saturating_sub(HOST_ROWS),
            GameAction::LaunchTheLab => self.state = GameState::Sending,
            GameAction::Digit(digit) => self.code.push(char::from(b'0' + digit)),
            GameAction::Erase => { self.code.pop(); }
            _ => return Some(action),
        }
        self.rebuild();
        Some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lan::Host;

    fn network() -> Arc<Snapshot> {
        Arc::new(Snapshot { hosts: vec![Host { id: 33, name: "Test PC".into(), trusted: false }], selected: None, state: State::Idle, revision: 0 })
    }

    fn ray(menu: &GameMenu, action: GameAction) -> Option<[f32; 2]> {
        let [x, y, w, h] = menu.buttons.iter().find(|button| button.action == action).unwrap().rect;
        Some([(x + w * 0.5) / WIDTH, (y + h * 0.5) / HEIGHT])
    }

    fn click(menu: &mut GameMenu, action: GameAction) -> Option<GameAction> {
        let uv = ray(menu, action);
        menu.update(uv, 0.0, true);
        menu.update(uv, 0.9, true)
    }

    #[test]
    fn pcvr_is_available_without_an_online_game_service() {
        let mut menu = GameMenu::new(network());
        assert_eq!(click(&mut menu, GameAction::EnterPcvr), Some(GameAction::EnterPcvr));
        menu.show(Page::Games, false);
        assert_eq!(click(&mut menu, GameAction::LaunchTheLab), None);
        assert_eq!(click(&mut menu, GameAction::EnterPcvr), Some(GameAction::EnterPcvr));
    }

    #[test]
    fn held_or_reacquired_press_never_starts_a_game() {
        let mut menu = GameMenu::new(network());
        menu.show(Page::Games, false);
        menu.set_state(GameState::Checking);
        let uv = ray(&menu, GameAction::LaunchTheLab);
        assert_eq!(menu.update(uv, 0.0, true), None);
        assert_eq!(menu.update(uv, 1.0, true), None);
        menu.set_state(GameState::Ready);
        assert_eq!(menu.update(uv, 1.0, true), None);
        assert_eq!(menu.update(uv, 0.0, false), None);
        assert_eq!(menu.update(uv, 1.0, true), None);
        assert_eq!(menu.update(uv, 0.0, true), None);
        assert_eq!(menu.update(None, 1.0, true), None);
        assert_eq!(menu.update(uv, 1.0, true), None);
        assert_eq!(menu.update(uv, 0.0, true), None);
        assert_eq!(menu.update(uv, 1.0, true), Some(GameAction::LaunchTheLab));
        assert_eq!(menu.update(uv, 1.0, true), None);
        assert_eq!(click(&mut menu, GameAction::LaunchTheLab), None);
    }

    #[test]
    fn pin_is_exact_length_and_never_redirected_to_a_different_host() {
        let mut menu = GameMenu::new(network());
        menu.show(Page::Pair(33), false);
        for i in 0..PIN_LENGTH {
            assert_eq!(click(&mut menu, GameAction::Digit(i as u8)), Some(GameAction::Digit(i as u8)));
        }
        assert_eq!(click(&mut menu, GameAction::Digit(9)), None);
        assert_eq!(click(&mut menu, GameAction::Submit(33)), Some(GameAction::Submit(33)));
        assert_eq!(menu.take_code(), "01234567");
        menu.show(Page::Pair(33), false);
        click(&mut menu, GameAction::Digit(4));
        let mut other = network();
        Arc::make_mut(&mut other).hosts[0].id = 34;
        menu.sync(other, DisplayState::default());
        assert_eq!(menu.page, Page::Hosts);
        assert_eq!(menu.code_len(), 0);
    }

    #[test]
    fn pages_never_overlap_interactive_targets() {
        let mut menu = GameMenu::new(network());
        menu.set_state(GameState::Ready);
        menu.display.video = Some((3440, 1440));
        menu.display.control = true;
        for page in [Page::Pair(33), Page::Hosts, Page::Games, Page::System, Page::Display, Page::Forget(33)] {
            menu.show(page, false);
            for (index, b) in menu.buttons.iter().enumerate() {
                let [x, y, w, h] = b.rect;
                assert!(x > 0. && y > 0. && x + w < WIDTH && y + h < HEIGHT);
                for other in menu.buttons.iter().skip(index + 1) {
                    let [a, b, c, d] = other.rect;
                    assert!(x + w <= a || x >= a + c || y + h <= b || y >= b + d);
                }
            }
        }
    }
}
