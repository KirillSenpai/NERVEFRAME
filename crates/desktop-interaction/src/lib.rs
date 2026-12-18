// SPDX-License-Identifier: MIT OR Apache-2.0
//! Screen placement math, independent of OpenXR, rendering, input bindings or networking.
//!
//! Coordinates are right-handed, in meters. A screen occupies its local XY
//! plane, with +Z as the front normal. UV (0, 0) is its bottom-left corner.
//! Incoming rotations must be finite and unit length within the stated tolerance.

pub use glam::{Quat, Vec2, Vec3};
use std::{error::Error, fmt};

pub const QUATERNION_NORM_SQUARED_TOLERANCE: f32 = 0.0001;
const RAY_EPSILON: f32 = 0.000001;
const UV_EDGE_EPSILON: f32 = 0.000001;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidPose {
    pub position_m: Vec3,
    pub orientation: Quat,
}

impl RigidPose {
    pub const IDENTITY: Self = Self { position_m: Vec3::ZERO, orientation: Quat::IDENTITY };

    pub fn new(position_m: Vec3, orientation: Quat) -> Result<Self, InteractionError> {
        let pose = Self { position_m, orientation };
        pose.validate()?;
        Ok(pose)
    }

    pub fn validate(self) -> Result<(), InteractionError> {
        if !self.position_m.is_finite() || !self.orientation.is_finite()
            || (self.orientation.length_squared() - 1.0).abs() > QUATERNION_NORM_SQUARED_TOLERANCE {
            return Err(InteractionError::InvalidPose);
        }
        Ok(())
    }

    // Validated input is already unit length to rounding tolerance. Normalize
    // arithmetic products to avoid drift, never to repair invalid input.
    fn compose(self, local: Self) -> Result<Self, InteractionError> {
        let rotation = self.orientation.normalize();
        Self::new(self.position_m + rotation * local.position_m,
            (rotation * local.orientation.normalize()).normalize())
    }

    fn inverse(self) -> Result<Self, InteractionError> {
        let rotation = self.orientation.normalize().conjugate();
        Self::new(rotation * -self.position_m, rotation)
    }
}

impl Default for RigidPose {
    fn default() -> Self { Self::IDENTITY }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenSize {
    pub width_m: f32,
    pub height_m: f32,
}

impl ScreenSize {
    pub fn new(width_m: f32, height_m: f32) -> Result<Self, InteractionError> {
        let size = Self { width_m, height_m };
        size.validate()?;
        Ok(size)
    }

    fn validate(self) -> Result<(), InteractionError> {
        if !self.width_m.is_finite() || !self.height_m.is_finite()
            || self.width_m <= 0.0 || self.height_m <= 0.0 {
            return Err(InteractionError::InvalidSize);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min_size: ScreenSize,
    pub max_size: ScreenSize,
    pub min_distance_m: f32,
    pub max_distance_m: f32,
}

impl Bounds {
    pub fn validate(self) -> Result<(), InteractionError> {
        if self.min_size.validate().is_err() || self.max_size.validate().is_err()
            || self.min_size.width_m > self.max_size.width_m || self.min_size.height_m > self.max_size.height_m
            || !self.min_distance_m.is_finite() || !self.max_distance_m.is_finite()
            || self.min_distance_m <= 0.0 || self.min_distance_m > self.max_distance_m {
            return Err(InteractionError::InvalidBounds);
        }
        Ok(())
    }

    fn contains_size(self, size: ScreenSize) -> bool {
        size.width_m >= self.min_size.width_m && size.width_m <= self.max_size.width_m
            && size.height_m >= self.min_size.height_m && size.height_m <= self.max_size.height_m
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacementMode { WorldAnchored, HeadFollow }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin_m: Vec3,
    /// Unit world-space direction. `new` validates rather than normalizes it.
    pub direction: Vec3,
}

impl Ray {
    pub fn new(origin_m: Vec3, direction: Vec3) -> Result<Self, InteractionError> {
        let ray = Self { origin_m, direction };
        ray.validate()?;
        Ok(ray)
    }

    pub fn from_controller(controller: RigidPose) -> Result<Self, InteractionError> {
        controller.validate()?;
        Self::new(controller.position_m, controller.orientation.normalize() * -Vec3::Z)
    }

    fn validate(self) -> Result<(), InteractionError> {
        if !self.origin_m.is_finite() || !self.direction.is_finite()
            || (self.direction.length_squared() - 1.0).abs() > QUATERNION_NORM_SQUARED_TOLERANCE {
            return Err(InteractionError::InvalidRay);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub distance_m: f32,
    pub uv: Vec2,
    pub world_position_m: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionError {
    InvalidPose,
    InvalidSize,
    InvalidBounds,
    SizeOutsideBounds,
    InvalidDistance,
    InvalidScale,
    InvalidRay,
    GrabInProgress,
    NoActiveGrab,
    UnrepresentableGeometry,
}

impl fmt::Display for InteractionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPose => "pose needs finite coordinates and a unit quaternion",
            Self::InvalidSize => "screen dimensions must be finite and positive",
            Self::InvalidBounds => "bounds must be finite, positive and ordered",
            Self::SizeOutsideBounds => "initial screen size is outside configured bounds",
            Self::InvalidDistance => "requested distance must be finite and positive",
            Self::InvalidScale => "resize scale must be finite and positive",
            Self::InvalidRay => "ray needs a finite origin and a unit direction",
            Self::GrabInProgress => "operation cannot replace an active controller grab",
            Self::NoActiveGrab => "no controller grab is active",
            Self::UnrepresentableGeometry => "geometry cannot be represented with finite coordinates",
        })
    }
}

impl Error for InteractionError {}

#[derive(Clone, Debug, PartialEq)]
pub struct ScreenPlacement {
    world_pose: RigidPose,
    size: ScreenSize,
    bounds: Bounds,
    controller_to_screen: Option<RigidPose>,
    head_to_screen: Option<RigidPose>,
}

impl ScreenPlacement {
    pub fn new(world_pose: RigidPose, size: ScreenSize, bounds: Bounds) -> Result<Self, InteractionError> {
        world_pose.validate()?;
        size.validate()?;
        bounds.validate()?;
        if !bounds.contains_size(size) { return Err(InteractionError::SizeOutsideBounds); }
        Ok(Self { world_pose, size, bounds, controller_to_screen: None, head_to_screen: None })
    }

    pub fn world_pose(&self) -> RigidPose { self.world_pose }
    pub fn size(&self) -> ScreenSize { self.size }
    pub fn bounds(&self) -> Bounds { self.bounds }
    pub fn is_grabbed(&self) -> bool { self.controller_to_screen.is_some() }
    pub fn mode(&self) -> PlacementMode {
        if self.head_to_screen.is_some() { PlacementMode::HeadFollow } else { PlacementMode::WorldAnchored }
    }

    /// Express the current screen pose in a caller-provided coordinate frame.
    pub fn relative_pose(&self, origin: RigidPose) -> Result<RigidPose, InteractionError> {
        origin.validate()?;
        origin.inverse()?.compose(self.world_pose)
    }

    pub fn head_follow_offset(&self) -> Option<RigidPose> { self.head_to_screen }

    /// Restore placement in a new coordinate frame, releasing any grab.
    /// In head-follow mode the frame must be the current tracked head pose.
    pub fn restore_relative(
        &mut self,
        relative: RigidPose,
        origin: RigidPose,
        mode: PlacementMode,
    ) -> Result<(), InteractionError> {
        relative.validate()?;
        origin.validate()?;
        let world_pose = origin.compose(relative)?;
        self.world_pose = world_pose;
        self.controller_to_screen = None;
        self.head_to_screen = (mode == PlacementMode::HeadFollow).then_some(relative);
        Ok(())
    }

    /// Explicit world placement cancels grabbing and head following.
    pub fn set_world_pose(&mut self, pose: RigidPose) -> Result<(), InteractionError> {
        pose.validate()?;
        self.world_pose = pose;
        self.controller_to_screen = None;
        self.head_to_screen = None;
        Ok(())
    }

    /// Capture the existing controller-relative transform without moving the
    /// screen. A grab switches head follow off, leaving the current world pose.
    pub fn begin_grab(&mut self, controller: RigidPose) -> Result<(), InteractionError> {
        controller.validate()?;
        if self.is_grabbed() { return Err(InteractionError::GrabInProgress); }
        let relative = controller.inverse()?.compose(self.world_pose)?;
        self.controller_to_screen = Some(relative);
        self.head_to_screen = None;
        Ok(())
    }

    pub fn update_grab(&mut self, controller: RigidPose) -> Result<(), InteractionError> {
        controller.validate()?;
        let relative = self.controller_to_screen.ok_or(InteractionError::NoActiveGrab)?;
        let pose = controller.compose(relative)?;
        self.world_pose = pose;
        Ok(())
    }

    /// Idempotent; releasing never modifies the world pose.
    pub fn release_grab(&mut self) -> bool { self.controller_to_screen.take().is_some() }

    /// Capture the current head-relative offset on the transition only. Enabling
    /// is idempotent and never moves the screen. Release an active grab first.
    pub fn enable_head_follow(&mut self, head: RigidPose) -> Result<(), InteractionError> {
        head.validate()?;
        if self.is_grabbed() { return Err(InteractionError::GrabInProgress); }
        if self.head_to_screen.is_none() {
            self.head_to_screen = Some(head.inverse()?.compose(self.world_pose)?);
        }
        Ok(())
    }

    /// Does not require current head tracking and preserves the world pose.
    pub fn disable_head_follow(&mut self) -> bool { self.head_to_screen.take().is_some() }

    pub fn update_head(&mut self, head: RigidPose) -> Result<(), InteractionError> {
        head.validate()?;
        if let Some(offset) = self.head_to_screen {
            let pose = head.compose(offset)?;
            self.world_pose = pose;
        }
        Ok(())
    }

    /// Clamp each requested dimension independently; return the applied size.
    pub fn resize(&mut self, requested: ScreenSize) -> Result<ScreenSize, InteractionError> {
        requested.validate()?;
        let size = ScreenSize {
            width_m: requested.width_m.clamp(self.bounds.min_size.width_m, self.bounds.max_size.width_m),
            height_m: requested.height_m.clamp(self.bounds.min_size.height_m, self.bounds.max_size.height_m),
        };
        self.size = size;
        Ok(size)
    }

    /// Scale both dimensions by the same bounded factor, preserving aspect.
    pub fn resize_uniform(&mut self, scale: f32) -> Result<ScreenSize, InteractionError> {
        if !scale.is_finite() || scale <= 0.0 { return Err(InteractionError::InvalidScale); }
        let width = f64::from(self.size.width_m);
        let height = f64::from(self.size.height_m);
        let minimum = (f64::from(self.bounds.min_size.width_m) / width).max(f64::from(self.bounds.min_size.height_m) / height);
        let maximum = (f64::from(self.bounds.max_size.width_m) / width).min(f64::from(self.bounds.max_size.height_m) / height);
        let factor = f64::from(scale).clamp(minimum, maximum);
        let size = ScreenSize { width_m: (width * factor) as f32, height_m: (height * factor) as f32 };
        self.size = size;
        Ok(size)
    }

    /// Move radially along head-to-screen while preserving orientation. This
    /// explicit distance command applies bounds; arbitrary world/grab positions
    /// and the user's physical motion are not automatically clamped.
    /// In head-follow mode `head` must be the current tracked head pose.
    pub fn set_distance_from(&mut self, head: RigidPose, requested_m: f32) -> Result<f32, InteractionError> {
        head.validate()?;
        if self.is_grabbed() { return Err(InteractionError::GrabInProgress); }
        if !requested_m.is_finite() || requested_m <= 0.0 { return Err(InteractionError::InvalidDistance); }
        let offset = self.world_pose.position_m - head.position_m;
        let length = offset.length();
        if !offset.is_finite() || !length.is_finite() { return Err(InteractionError::UnrepresentableGeometry); }
        let direction = if length > RAY_EPSILON { offset / length }
                        else { head.orientation.normalize() * -Vec3::Z };
        let applied = requested_m.clamp(self.bounds.min_distance_m, self.bounds.max_distance_m);
        let pose = RigidPose::new(head.position_m + direction * applied, self.world_pose.orientation)?;
        let follow = if self.head_to_screen.is_some() { Some(head.inverse()?.compose(pose)?) } else { None };
        self.world_pose = pose;
        self.head_to_screen = follow;
        Ok(applied)
    }

    /// No hit for back-facing, near-parallel, behind-origin or outside rays.
    /// Invalid rays return an error. UV boundary rounding up to 1e-6 is clamped.
    pub fn ray_hit(&self, ray: Ray) -> Result<Option<RayHit>, InteractionError> {
        ray.validate()?;
        let inverse = self.world_pose.orientation.normalize().conjugate();
        let origin = inverse * (ray.origin_m - self.world_pose.position_m);
        let direction = inverse * ray.direction.normalize();
        if !origin.is_finite() || !direction.is_finite() { return Err(InteractionError::UnrepresentableGeometry); }
        if direction.z >= -RAY_EPSILON { return Ok(None); }
        let distance_m = -origin.z / direction.z;
        if !distance_m.is_finite() { return Err(InteractionError::UnrepresentableGeometry); }
        if distance_m <= RAY_EPSILON { return Ok(None); }
        let point = origin + direction * distance_m;
        let uv = Vec2::new(point.x / self.size.width_m + 0.5, point.y / self.size.height_m + 0.5);
        if !point.is_finite() || !uv.is_finite() { return Err(InteractionError::UnrepresentableGeometry); }
        if uv.x < -UV_EDGE_EPSILON || uv.x > 1.0 + UV_EDGE_EPSILON
            || uv.y < -UV_EDGE_EPSILON || uv.y > 1.0 + UV_EDGE_EPSILON { return Ok(None); }
        let world_position_m = ray.origin_m + ray.direction.normalize() * distance_m;
        if !world_position_m.is_finite() { return Err(InteractionError::UnrepresentableGeometry); }
        Ok(Some(RayHit { distance_m, uv: uv.clamp(Vec2::ZERO, Vec2::ONE), world_position_m }))
    }

    pub fn controller_hit(&self, controller: RigidPose) -> Result<Option<RayHit>, InteractionError> {
        self.ray_hit(Ray::from_controller(controller)?)
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    fn screen() -> ScreenPlacement {
        ScreenPlacement::new(
            RigidPose::new(Vec3::new(0.5, 1.0, -2.0), Quat::from_rotation_x(0.15)).unwrap(),
            ScreenSize::new(2.0, 1.0).unwrap(),
            Bounds {
                min_size: ScreenSize::new(0.5, 0.25).unwrap(),
                max_size: ScreenSize::new(6.0, 3.0).unwrap(),
                min_distance_m: 0.5,
                max_distance_m: 8.0,
            },
        ).unwrap()
    }

    fn assert_same_pose(actual: RigidPose, expected: RigidPose) {
        assert!(actual.position_m.abs_diff_eq(expected.position_m, 0.00001));
        assert!((1.0 - actual.orientation.dot(expected.orientation).abs()).abs() < 0.00001);
    }

    #[test]
    fn world_placement_rebases_to_new_origin_then_stays_fixed() {
        let previous_origin =
            RigidPose::new(Vec3::new(1.0, 1.0, 0.0), Quat::from_rotation_y(0.2)).unwrap();
        let new_origin =
            RigidPose::new(Vec3::new(-1.0, 1.5, 2.0), Quat::from_rotation_y(-0.4)).unwrap();
        let mut screen = screen();
        let relative = screen.relative_pose(previous_origin).unwrap();
        screen.begin_grab(RigidPose::IDENTITY).unwrap();
        screen.restore_relative(relative, new_origin, PlacementMode::WorldAnchored).unwrap();

        assert!(!screen.is_grabbed());
        assert_eq!(screen.head_follow_offset(), None);
        assert_same_pose(screen.relative_pose(new_origin).unwrap(), relative);
        let restored = screen.world_pose();
        screen.update_head(RigidPose::IDENTITY).unwrap();
        assert_eq!(screen.world_pose(), restored);
    }

    #[test]
    fn head_follow_restores_the_original_offset_across_new_head_poses() {
        let mut screen = screen();
        screen.enable_head_follow(RigidPose::IDENTITY).unwrap();
        let relative = screen.head_follow_offset().unwrap();
        let head =
            RigidPose::new(Vec3::new(1.0, 1.6, 0.0), Quat::from_rotation_x(-0.25)).unwrap();
        screen.restore_relative(relative, head, PlacementMode::HeadFollow).unwrap();

        assert_eq!(screen.mode(), PlacementMode::HeadFollow);
        assert_same_pose(screen.relative_pose(head).unwrap(), relative);
        screen.update_head(RigidPose::IDENTITY).unwrap();
        assert_same_pose(screen.world_pose(), relative);
    }

    #[test]
    fn invalid_relative_placement_keeps_existing_state() {
        let mut screen = screen();
        screen.begin_grab(RigidPose::IDENTITY).unwrap();
        let previous = screen.clone();
        let invalid = RigidPose {
            position_m: Vec3::ZERO,
            orientation: Quat::from_xyzw(0.0, 0.0, 0.0, 2.0),
        };
        assert_eq!(
            screen.restore_relative(invalid, RigidPose::IDENTITY, PlacementMode::HeadFollow),
            Err(InteractionError::InvalidPose)
        );
        assert_eq!(
            screen.restore_relative(RigidPose::IDENTITY, invalid, PlacementMode::WorldAnchored),
            Err(InteractionError::InvalidPose)
        );
        assert_eq!(screen.relative_pose(invalid), Err(InteractionError::InvalidPose));
        assert_eq!(screen, previous);
    }
}
