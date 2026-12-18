// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::control_link::ControlLink;
use crate::game_menu::ScreenEdit;
use crate::workspace_store::SavedScreen;
use glam::{Mat4, Quat, Vec2, Vec3};
use openstreamxr_desktop_control::protocol::{InputEvent, MouseButton, WheelAxis};
use openstreamxr_desktop_interaction::{
    Bounds, PlacementMode, RayHit, RigidPose, ScreenPlacement, ScreenSize,
};
use openxr as xr;

pub struct ScreenGeometry {
    pub pose: xr::Posef,
    pub size: xr::Extent2Df,
}

impl ScreenGeometry {
    pub fn from_placement(screen: &ScreenPlacement) -> Self {
        let pose = screen.world_pose();
        let size = screen.size();
        Self {
            pose: xr::Posef {
                orientation: xr::Quaternionf {
                    x: pose.orientation.x,
                    y: pose.orientation.y,
                    z: pose.orientation.z,
                    w: pose.orientation.w,
                },
                position: xr::Vector3f {
                    x: pose.position_m.x,
                    y: pose.position_m.y,
                    z: pose.position_m.z,
                },
            },
            size: xr::Extent2Df {
                width: size.width_m,
                height: size.height_m,
            },
        }
    }

    pub fn model(&self) -> Mat4 {
        crate::pose_matrix(self.pose)
            * Mat4::from_scale(Vec3::new(
                self.size.width * 0.5,
                self.size.height * 0.5,
                1.0,
            ))
    }
}

#[derive(Clone, Copy)]
pub enum PointerTarget {
    Desktop(RayHit),
    Keyboard(RayHit),
}

impl PointerTarget {
    pub fn hit(self) -> RayHit {
        match self {
            Self::Desktop(hit) | Self::Keyboard(hit) => hit,
        }
    }
}

pub struct DesktopActions {
    pub head: RigidPose,
    pub aim: Option<RigidPose>,
    pub grip: Option<RigidPose>,
    pub squeeze: f32,
    pub trigger: f32,
    pub right_click: bool,
    pub follow: bool,
    pub reset: bool,
    pub adjust: Vec2,
    pub scroll: Vec2,
    pub active: bool,
    pub dt: f32,
}

#[derive(Default)]
pub struct DesktopUi {
    screen: Option<ScreenPlacement>,
    source_size: (u32, u32),
    follow_pressed: bool,
    reset_pressed: bool,
    grab_armed: bool,
    placement_changed: bool,
    pointer: Pointer,
}

impl DesktopUi {
    pub fn has_screen(&self) -> bool {
        self.screen.is_some()
    }

    pub fn display_options(&self) -> (bool, u16) {
        self.screen.as_ref().map_or((false, 100), |screen| {
            let width = screen.size().width_m;
            let base = screen.bounds().min_size.width_m * 4.0;
            (screen.mode() == PlacementMode::HeadFollow, (width * 100.0 / base).round() as u16)
        })
    }

    pub fn edit_screen(&mut self, edit: ScreenEdit, head: RigidPose) -> anyhow::Result<()> {
        let Some(screen) = &mut self.screen else { return Ok(()); };
        screen.release_grab();
        match edit {
            ScreenEdit::Recenter => *screen = new_screen(self.source_size, head)?,
            ScreenEdit::Follow => {
                if !screen.disable_head_follow() { screen.enable_head_follow(head)?; }
            }
            ScreenEdit::Larger | ScreenEdit::Smaller => {
                screen.resize_uniform(if edit == ScreenEdit::Larger { 1.125 } else { 1.0 / 1.125 })?;
            }
            ScreenEdit::Nearer | ScreenEdit::Farther => {
                let distance = (screen.world_pose().position_m - head.position_m).length();
                let step = if edit == ScreenEdit::Nearer { -0.2 } else { 0.2 };
                screen.set_distance_from(head, (distance + step).max(0.1))?;
            }
        }
        self.placement_changed = true;
        Ok(())
    }

    pub fn has_pending_edit(&self) -> bool {
        self.placement_changed
    }

    pub fn ready_to_save(&self, adjust: Vec2) -> bool {
        self.placement_changed && axis(adjust.x) == 0.0 && axis(adjust.y) == 0.0
            && self.screen.as_ref().is_some_and(|screen| !screen.is_grabbed())
    }

    pub fn mark_saved(&mut self) {
        self.placement_changed = false;
    }

    pub fn initialize(
        &mut self,
        size: (u32, u32),
        head: RigidPose,
        saved: Option<SavedScreen>,
        room: Option<RigidPose>,
    ) -> anyhow::Result<()> {
        let mut screen = new_screen(size, head)?;
        if let Some(saved) = saved {
            let (relative, origin, basis) = match (saved.mode, saved.in_room.zip(room)) {
                (PlacementMode::HeadFollow, _) => (saved.relative, head, "head_follow"),
                (_, Some((relative, origin))) => (relative, origin, "room"),
                _ => (saved.relative, level_head(head)?, "view"),
            };
            screen.restore_relative(relative, origin, saved.mode)?;
            screen.resize_uniform(saved.scale)?;
            crate::log_message(4, &format!("desktop_workspace=restored basis={basis} scale={:.3}", saved.scale));
        }
        self.screen = Some(screen);
        self.source_size = size;
        Ok(())
    }

    pub fn snapshot(&self, head: RigidPose, room: Option<RigidPose>) -> anyhow::Result<Option<SavedScreen>> {
        let Some(screen) = self.screen.as_ref() else { return Ok(None); };
        let (mode, relative, in_room) = if let Some(offset) = screen.head_follow_offset() {
            (PlacementMode::HeadFollow, offset, None)
        } else {
            (
                PlacementMode::WorldAnchored,
                screen.relative_pose(level_head(head)?)?,
                room.map(|origin| screen.relative_pose(origin)).transpose()?,
            )
        };
        let scale = screen.size().width_m / (4.0 * screen.bounds().min_size.width_m);
        Ok(Some(SavedScreen { mode, relative, scale, in_room }))
    }

    pub fn clear(&mut self, link: Option<&ControlLink>) {
        if let Some(link) = link {
            link.enable(false);
        }
        *self = Self::default();
    }

    pub fn idle(&mut self, link: Option<&ControlLink>) {
        if let Some(link) = link {
            link.enable(false);
        }
        if let Some(screen) = self.screen.as_mut() {
            screen.release_grab();
        }
        self.grab_armed = false;
        self.follow_pressed = true;
        self.reset_pressed = true;
        self.pointer = Pointer::default();
    }

    pub fn tick(
        &mut self,
        size: (u32, u32),
        input: DesktopActions,
        keyboard_hit: Option<RayHit>,
        link: Option<&ControlLink>,
    ) -> anyhow::Result<Option<PointerTarget>> {
        if self.source_size != size {
            let saved = self.snapshot(input.head, None)?;
            self.idle(link);
            self.initialize(size, input.head, saved, None)?;
        }
        let screen = self.screen.as_mut().unwrap();
        screen.update_head(input.head)?;
        if !input.active {
            self.idle(link);
            return Ok(None);
        }

        let reset = input.reset && !self.reset_pressed;
        let follow = input.follow && !self.follow_pressed;
        self.reset_pressed = input.reset;
        self.follow_pressed = input.follow;
        if reset {
            self.screen = Some(new_screen(size, input.head)?);
            self.grab_armed = false;
            self.placement_changed = true;
        }
        let screen = self.screen.as_mut().unwrap();

        if input.squeeze < 0.35 || input.grip.is_none() {
            if screen.release_grab() {
                crate::log_message(4, "desktop screen placed in local space");
            }
            self.grab_armed = input.squeeze < 0.35 && input.grip.is_some();
        }
        if let Some(grip) = input.grip {
            if screen.is_grabbed() {
                screen.update_grab(grip)?;
                self.placement_changed = true;
            } else if self.grab_armed && input.squeeze >= 0.65 {
                self.grab_armed = false;
                // A grab starts on the screen and preserves the hand-to-screen
                // transform. Subsequent motion and rotation stay six-axis.
                if matches!(pointer_target(screen, input.aim, keyboard_hit)?, Some(PointerTarget::Desktop(_))) {
                    screen.begin_grab(grip)?;
                    self.placement_changed = true;
                    crate::log_message(4, "desktop screen grabbed");
                }
            }
        }
        if !screen.is_grabbed() {
            if follow {
                if !screen.disable_head_follow() {
                    screen.enable_head_follow(input.head)?;
                }
                self.placement_changed = true;
                crate::log_message(
                    4,
                    if screen.mode() == PlacementMode::HeadFollow {
                        "desktop head follow on"
                    } else {
                        "desktop head follow off"
                    },
                );
            }
            let distance_speed = axis(input.adjust.y);
            if distance_speed != 0.0 {
                let distance = (screen.world_pose().position_m - input.head.position_m).length();
                screen.set_distance_from(
                    input.head,
                    (distance - distance_speed * 1.25 * input.dt).max(0.1),
                )?;
                self.placement_changed = true;
            }
            let scale_speed = axis(input.adjust.x);
            if scale_speed != 0.0 {
                screen.resize_uniform((scale_speed * input.dt).exp())?;
                self.placement_changed = true;
            }
        }

        let hit = if screen.is_grabbed() {
            None
        } else {
            pointer_target(screen, input.aim, keyboard_hit)?
        };
        if let Some(link) = link {
            link.enable(input.aim.is_some() && !screen.is_grabbed() && !reset);
            let desktop_hit = match &hit {
                Some(PointerTarget::Desktop(hit)) => Some(hit),
                _ => None,
            };
            // Consume trigger transitions even when the keyboard owns the ray.
            // Moving a held keyboard trigger back onto Windows cannot click it.
            self.pointer.update(link, &input, desktop_hit);
        }
        Ok(hit)
    }

    pub fn geometry(&self) -> Option<ScreenGeometry> {
        self.screen.as_ref().map(ScreenGeometry::from_placement)
    }
}

fn pointer_target(
    screen: &ScreenPlacement,
    aim: Option<RigidPose>,
    keyboard: Option<RayHit>,
) -> anyhow::Result<Option<PointerTarget>> {
    // The panel is an overlay above the desktop quad, including its key gaps.
    if let Some(keyboard) = keyboard {
        return Ok(Some(PointerTarget::Keyboard(keyboard)));
    }
    Ok(hit(screen, aim)?.map(PointerTarget::Desktop))
}

pub fn keyboard_plane(head: RigidPose) -> anyhow::Result<ScreenPlacement> {
    let forward = head.orientation * -Vec3::Z;
    let yaw = Quat::from_rotation_y((-forward.x).atan2(-forward.z));
    let pose = RigidPose::new(
        head.position_m + yaw * Vec3::new(0.0, -0.37, -1.10),
        yaw * Quat::from_rotation_x(-20_f32.to_radians()),
    )?;
    let size = ScreenSize::new(1.28, 1.28 / crate::keyboard_render::PANEL_ASPECT)?;
    Ok(ScreenPlacement::new(pose, size, Bounds {
        min_size: size,
        max_size: size,
        min_distance_m: 0.2,
        max_distance_m: 8.0,
    })?)
}

pub fn game_plane(head: RigidPose) -> anyhow::Result<ScreenPlacement> {
    let forward = head.orientation * -Vec3::Z;
    let yaw = Quat::from_rotation_y((-forward.x).atan2(-forward.z));
    let pose = RigidPose::new(head.position_m + yaw * Vec3::new(0.0, -0.08, -1.08), yaw)?;
    let size = ScreenSize::new(1.28, 1.28 / crate::game_menu::PANEL_ASPECT)?;
    Ok(ScreenPlacement::new(pose, size, Bounds {
        min_size: size,
        max_size: size,
        min_distance_m: 0.2,
        max_distance_m: 8.0,
    })?)
}

fn new_screen(size: (u32, u32), head: RigidPose) -> anyhow::Result<ScreenPlacement> {
    let aspect = size.0 as f32 / size.1 as f32;
    let width = 2.5_f32.min(1.4 * aspect);
    let height = width / aspect;
    let level = level_head(head)?;
    let pose = RigidPose::new(
        level.position_m + level.orientation * Vec3::new(0.0, 0.0, -2.0),
        level.orientation,
    )?;
    Ok(ScreenPlacement::new(
        pose,
        ScreenSize::new(width, height)?,
        Bounds {
            min_size: ScreenSize::new(width * 0.25, height * 0.25)?,
            max_size: ScreenSize::new(width * 3.0, height * 3.0)?,
            min_distance_m: 0.5,
            max_distance_m: 8.0,
        },
    )?)
}

fn level_head(head: RigidPose) -> anyhow::Result<RigidPose> {
    let forward = head.orientation * -Vec3::Z;
    let yaw = (-forward.x).atan2(-forward.z);
    Ok(RigidPose::new(head.position_m, Quat::from_rotation_y(yaw))?)
}

fn hit(screen: &ScreenPlacement, aim: Option<RigidPose>) -> anyhow::Result<Option<RayHit>> {
    Ok(match aim {
        Some(aim) => screen.controller_hit(aim)?,
        None => None,
    })
}

pub fn rigid(pose: xr::Posef) -> Option<RigidPose> {
    RigidPose::new(
        Vec3::new(pose.position.x, pose.position.y, pose.position.z),
        Quat::from_xyzw(
            pose.orientation.x,
            pose.orientation.y,
            pose.orientation.z,
            pose.orientation.w,
        ),
    )
    .ok()
}

fn axis(value: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let value = value.clamp(-1.0, 1.0);
    ((value.abs() - 0.20).max(0.0) / 0.80).copysign(value)
}

#[derive(Default)]
struct Pointer {
    epoch: Option<u64>,
    armed: bool,
    trigger_pressed: bool,
    right_pressed: bool,
    left_down: bool,
    right_down: bool,
    last_uv: Option<Vec2>,
    wheel: f32,
}

impl Pointer {
    fn update(&mut self, link: &ControlLink, input: &DesktopActions, hit: Option<&RayHit>) {
        let epoch = link.ready_epoch();
        if self.epoch != epoch {
            *self = Self {
                epoch,
                ..Self::default()
            };
        }
        let Some(epoch) = epoch else {
            return;
        };
        if !self.armed {
            // Require neutral controls before a new focus/connection can click.
            self.armed = input.trigger < 0.4 && !input.right_click;
            return;
        }
        let trigger_pressed = input.trigger >= if self.trigger_pressed { 0.4 } else { 0.65 };
        let mut events = Vec::new();
        if let Some(hit) = hit {
            let uv = Vec2::new(hit.uv.x, 1.0 - hit.uv.y);
            let clicking = (trigger_pressed && !self.trigger_pressed)
                || (input.right_click && !self.right_pressed);
            self.wheel += axis(input.scroll.y) * input.dt * 9.0;
            let ticks = self.wheel.trunc() as i32;
            if clicking
                || ticks != 0
                || self
                    .last_uv
                    .is_none_or(|last| (uv - last).abs().max_element() > 0.00025)
            {
                events.push(InputEvent::Move { u: uv.x, v: uv.y });
                self.last_uv = Some(uv);
            }
            if ticks != 0 {
                self.wheel -= ticks as f32;
                events.push(InputEvent::Wheel {
                    axis: WheelAxis::Vertical,
                    delta: ticks * 120,
                });
            }
        } else {
            self.last_uv = None;
            self.wheel = 0.0;
        }

        let left_down =
            trigger_pressed && (self.left_down || (!self.trigger_pressed && hit.is_some()));
        let right_down =
            input.right_click && (self.right_down || (!self.right_pressed && hit.is_some()));
        if left_down != self.left_down {
            events.push(InputEvent::Button {
                button: MouseButton::Left,
                down: left_down,
            });
        }
        if right_down != self.right_down {
            events.push(InputEvent::Button {
                button: MouseButton::Right,
                down: right_down,
            });
        }
        self.trigger_pressed = trigger_pressed;
        self.right_pressed = input.right_click;
        self.left_down = left_down;
        self.right_down = right_down;
        link.send(epoch, events);
    }
}
