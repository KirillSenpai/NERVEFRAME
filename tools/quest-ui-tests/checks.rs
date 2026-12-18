// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::{
    deck::{self, Canvas, Color, Motion, Point, Rect, Surface},
    desktop_ui::{self, DesktopUi},
    game_menu::{
        DisplayState, GameAction, GameMenu, GameState, HEIGHT, Page, ScreenEdit, Stats, WIDTH,
    },
    lan::{Host, Snapshot, State},
};
use openstreamxr_desktop_interaction::{Quat, RigidPose, Vec3};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn known() -> Arc<Snapshot> {
    Arc::new(Snapshot {
        hosts: vec![
            Host {
                id: 1,
                name: "ORBIT".into(),
                trusted: true,
            },
            Host {
                id: 2,
                name: "DESKTOP".into(),
                trusted: false,
            },
        ],
        selected: Some(1),
        state: State::Connected,
        revision: 1,
    })
}

fn desktop() -> DisplayState {
    DisplayState {
        video: Some((3440, 1440)),
        codec: "AV1",
        control: true,
        scale_percent: 100,
        room: true,
        stats: Stats {
            latches_per_sec: Some(58),
            frame_p95_tenths_ms: Some(141),
        },
        ..Default::default()
    }
}

fn press(menu: &mut GameMenu, action: GameAction) -> Option<GameAction> {
    let [x, y, w, h] = menu
        .buttons
        .iter()
        .find(|b| b.action == action)
        .unwrap()
        .rect;
    let uv = Some([(x + w * 0.5) / WIDTH, (y + h * 0.5) / HEIGHT]);
    assert!(menu.update(uv, 0., true).is_none());
    menu.update(uv, 1., true)
}

#[test]
fn pending_game_does_not_lock_the_panel_on_focus_loss() {
    let mut menu = GameMenu::new(known());
    menu.show(Page::Games, false);
    menu.set_state(GameState::Ready);
    assert_eq!(
        press(&mut menu, GameAction::LaunchTheLab),
        Some(GameAction::LaunchTheLab)
    );
    assert_eq!(press(&mut menu, GameAction::Show(Page::Hosts)), None);
    menu.dismiss();
    assert_eq!(menu.state(), GameState::NoLink);
    menu.show(Page::Hosts, true);
    assert_eq!(
        press(&mut menu, GameAction::EnterPcvr),
        Some(GameAction::EnterPcvr)
    );
}

#[test]
fn edits_use_the_actual_screen_and_can_be_reversed() {
    let head = RigidPose::IDENTITY;
    let mut ui = DesktopUi::default();
    ui.initialize((3440, 1440), head, None, None).unwrap();
    let before = ui.snapshot(head, None).unwrap().unwrap();
    assert_eq!(ui.display_options(), (false, 100));
    ui.edit_screen(ScreenEdit::Larger, head).unwrap();
    assert!(ui.display_options().1 > 100);
    ui.edit_screen(ScreenEdit::Nearer, head).unwrap();
    let moved = ui.snapshot(head, None).unwrap().unwrap();
    assert!((moved.relative.position_m.z - before.relative.position_m.z - 0.2).abs() < 1e-5);
    ui.edit_screen(ScreenEdit::Smaller, head).unwrap();
    ui.edit_screen(ScreenEdit::Farther, head).unwrap();
    ui.edit_screen(ScreenEdit::Follow, head).unwrap();
    assert_eq!(ui.display_options(), (true, 100));
    assert!(ui.ready_to_save(glam::Vec2::ZERO));
    ui.mark_saved();
    assert!(!ui.ready_to_save(glam::Vec2::ZERO));
    ui.edit_screen(ScreenEdit::Recenter, head).unwrap();
    assert_eq!(ui.snapshot(head, None).unwrap().unwrap(), before);
}

#[test]
fn feedback_stops_and_reduced_motion_is_static() {
    let mut motion = Motion::default();
    let mut menu = GameMenu::new(known());
    let start = Instant::now();
    let t = |ms| start + Duration::from_millis(ms);
    motion.update(start, Some(&menu), false, None, false, false);
    assert_eq!(motion.phase[0], 0.);
    motion.update(t(240), Some(&menu), false, None, true, false);
    assert_eq!(motion.phase, [1., 1., 0., 1.]);
    menu.set_state(GameState::Ready);
    motion.update(t(500), Some(&menu), false, None, false, false);
    assert_eq!(motion.phase, [1., 0., 1., 1.]);
    motion.update(t(835), Some(&menu), false, None, false, false);
    assert_eq!(motion.phase, [1., 0., 0., 1.]);
    menu.show(Page::Games, false);
    motion.update(t(900), Some(&menu), false, None, true, true);
    assert_eq!(motion.phase, [1., 0., 0., 1.]);
    assert!(motion.update(t(950), None, false, Some(desktop()), false, false) == Surface::Welcome);
    assert!(motion.update(t(3850), None, false, Some(desktop()), false, false) == Surface::Welcome);
    assert!(motion.phase[3] < 0.5);
    for ms in [3950, 8000, 35000] {
        assert!(
            motion.update(t(ms), None, false, Some(desktop()), false, false) == Surface::Hidden
        );
    }
    let hud = Some(DisplayState {
        hud: true,
        ..desktop()
    });
    assert!(motion.update(t(40000), None, false, hud, false, false) == Surface::Hud);
    assert!(motion.update(t(42000), None, true, hud, false, false) == Surface::Keyboard);
    assert!(
        motion.update(t(42500), Some(&menu), false, hud, false, false)
            == Surface::Page(Page::Games)
    );
}

#[test]
fn hover_and_background_counters_do_not_rebuild_the_game_panel() {
    let mut menu = GameMenu::new(known());
    menu.sync(known(), desktop());
    menu.show(Page::Games, false);
    let version = menu.revision;
    menu.update(Some([0.75, 0.50]), 0.0, true);
    assert!(menu.hovered().is_some());
    let mut display = desktop();
    display.stats.latches_per_sec = Some(49);
    menu.sync(known(), display);
    assert_eq!(version, menu.revision);
    menu.show(Page::System, false);
    let version = menu.revision;
    menu.sync(known(), desktop());
    assert_ne!(version, menu.revision);
}

#[test]
fn head_relative_ray_selects_the_rendered_digit() {
    let head = RigidPose::new(Vec3::new(1.0, 1.6, -1.0), Quat::from_rotation_y(0.7)).unwrap();
    let plane = desktop_ui::game_plane(head).unwrap();
    let mut menu = GameMenu::new(known());
    menu.show(Page::Pair(2), false);
    let digit = GameAction::Digit(7);
    let [x, y, w, h] = menu
        .buttons
        .iter()
        .find(|b| b.action == digit)
        .unwrap()
        .rect;
    let panel_uv = [(x + w * 0.5) / WIDTH, (y + h * 0.5) / HEIGHT];
    let pose = plane.world_pose();
    let at = pose.position_m
        + pose.orientation
            * Vec3::new(
                (panel_uv[0] - 0.5) * plane.size().width_m,
                (0.5 - panel_uv[1]) * plane.size().height_m,
                0.0,
            );
    let origin = head.position_m + Vec3::new(0.15, -0.3, 0.0);
    let aim = RigidPose::new(
        origin,
        Quat::from_rotation_arc(-Vec3::Z, (at - origin).normalize()),
    )
    .unwrap();
    let hit = plane.controller_hit(aim).unwrap().unwrap();
    let uv = Some([hit.uv.x, 1. - hit.uv.y]);
    assert_eq!(menu.update(uv, 0., true), None);
    assert_eq!(menu.update(uv, 1., true), Some(digit));
    assert_eq!(menu.take_code(), "7");
}

#[test]
fn revoked_selection_and_disappearing_hosts_do_not_redirect_a_click() {
    let mut menu = GameMenu::new(known());
    let forget = GameAction::Show(Page::Forget(1));
    assert_eq!(press(&mut menu, forget), Some(forget));
    let mut new = known();
    Arc::make_mut(&mut new).selected = None;
    menu.sync(new, DisplayState::default());
    assert_eq!(menu.page, Page::Hosts);
    assert!(menu.buttons.iter().all(|b| b.action != GameAction::Forget));
    let mut new = known();
    Arc::make_mut(&mut new).hosts.reverse();
    let centre = Some([0.65, 0.38]);
    assert!(menu.update(centre, 0., true).is_none());
    menu.sync(new, DisplayState::default());
    assert!(menu.update(centre, 1., true).is_none());
}

#[derive(Default)]
struct Capture {
    draw: Vec<Value>,
    labels: Vec<String>,
    hit_indices: Vec<usize>,
}

impl Canvas for Capture {
    fn face(&mut self, corners: [Point; 4], color: Color, key: i32) {
        for [x, y] in corners {
            assert!((0.0..=WIDTH).contains(&x) && (0.0..=HEIGHT).contains(&y));
        }
        assert!(color.iter().all(|v| (0.0..=1.0).contains(v)));
        if key >= 0 {
            self.hit_indices.push(key as usize);
        }
        self.draw.push(json!({"points": corners, "color": color}));
    }
    fn label(&mut self, rect: Rect, text: &str, size: f32, align: f32, color: Color) {
        let [x, y, w, h] = rect;
        assert!(x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= WIDTH && y + h <= HEIGHT);
        assert!(size >= 23. && (0.0..=1.).contains(&align) && !text.is_empty());
        self.labels.push(text.to_string());
        self.draw.push(
            json!({"rect": rect, "text": text, "size": size, "align": align, "color": color}),
        );
    }
}

#[test]
fn every_visible_button_has_geometry_and_codes_stay_masked() {
    let mut menu = GameMenu::new(Arc::new(Snapshot::default()));
    for (name, page) in [
        ("search", Page::Hosts),
        ("hosts", Page::Hosts),
        ("code", Page::Pair(2)),
        ("forget", Page::Forget(1)),
        ("games", Page::Games),
        ("workspace", Page::Display),
        ("system", Page::System),
    ] {
        if name != "search" {
            let display = if matches!(page, Page::Hosts | Page::Pair(_)) {
                DisplayState::default()
            } else {
                desktop()
            };
            menu.sync(known(), display);
        }
        menu.show(page, false);
        if matches!(page, Page::Pair(_)) {
            for i in [3, 0, 9, 7, 5, 2, 6, 4] {
                press(&mut menu, GameAction::Digit(i));
            }
        }
        if page == Page::Games {
            menu.set_state(GameState::Ready);
        }
        let mut capture = Capture::default();
        deck::render(&mut capture, &menu);
        for id in 0..menu.buttons.len() {
            assert!(
                capture.hit_indices.contains(&id),
                "Missing {name} button {id}"
            );
        }
        assert!(capture.labels.iter().any(|text| text == "NERVEFRAME"));
        assert!(capture.labels.iter().all(|text| !text.contains("3097")));
        if let Some(directory) = std::env::var_os("NERVEFRAME_UI_DIAGNOSTICS") {
            let directory = std::path::Path::new(&directory);
            std::fs::create_dir_all(directory).unwrap();
            let output = directory.join(format!("{name}.json"));
            std::fs::write(output, serde_json::to_vec(&capture.draw).unwrap()).unwrap();
        }
    }
}
