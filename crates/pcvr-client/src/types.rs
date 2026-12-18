// SPDX-License-Identifier: MIT OR Apache-2.0
//! Platform-independent inputs at the owned PCVR adapter boundary.
//!
//! Validation never normalizes a quaternion, converts a clock domain, or moves
//! a pose between coordinate spaces. Callers must supply those semantics.

use std::{error::Error, fmt, time::Duration};

/// Maximum absolute error in quaternion squared length (about 0.5% in length).
pub const QUATERNION_NORM_SQUARED_TOLERANCE: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hand {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Unit quaternion, in x/y/z/w order.
    pub orientation_xyzw: [f32; 4],
    pub position_m: [f32; 3],
}

impl Pose {
    pub const IDENTITY: Self = Self {
        orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        position_m: [0.0; 3],
    };
}

impl Default for Pose {
    fn default() -> Self { Self::IDENTITY }
}

/// OpenXR XR_EXT_hand_tracking joint order: palm at 0, wrist at 1, then fingers.
/// All 26 poses are in the same tracking reference space as TrackingSample's
/// head, sampled at poll_time. These are neither parent-relative nor wrist-local.
/// The caller supplies None when the hand is inactive or its joints are invalid.
pub type HandSkeleton = [Pose; 26];

/// Signed projection angles in radians; left < right and down < up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fov {
    pub left: f32,
    pub right: f32,
    pub up: f32,
    pub down: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewParams {
    /// Eye pose relative to the head for send_view_params, not a world pose.
    /// The numerical validator cannot infer a caller's coordinate space.
    pub pose: Pose,
    pub fov: Fov,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Motion {
    /// Pose in the caller's common tracking reference space (e.g. LOCAL).
    pub pose: Pose,
    pub linear_velocity_m_s: [f32; 3],
    pub angular_velocity_rad_s: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackingSample {
    /// Poll time in the clock domain agreed with ALVR, with nanosecond precision.
    /// Caller owns verified OpenXR/monotonic mapping, not a raw XrTime cast.
    /// This is neither a wall-clock time nor the predicted display time.
    pub poll_time: Duration,
    pub head: Motion,
    pub left: Option<Motion>,
    pub right: Option<Motion>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ValidationError {
    NonFinite { field: &'static str, component: usize },
    DegenerateQuaternion,
    NonUnitQuaternion { norm_squared: f64 },
    InvalidFov { axis: &'static str },
    ZeroTimestamp,
    TimestampOutOfRange,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFinite { field, component } => write!(f, "{field}[{component}] must be finite"),
            Self::DegenerateQuaternion => write!(f, "orientation quaternion has zero length"),
            Self::NonUnitQuaternion { norm_squared } => write!(f,
                "orientation quaternion squared length {norm_squared} is outside 1 ± {QUATERNION_NORM_SQUARED_TOLERANCE}"),
            Self::InvalidFov { axis } => write!(f,
                "{axis} FOV must have strictly ordered angles inside (-pi/2, pi/2)"),
            Self::ZeroTimestamp => write!(f, "timestamp must be greater than zero"),
            Self::TimestampOutOfRange => write!(f, "timestamp exceeds i64::MAX nanoseconds"),
        }
    }
}

impl Error for ValidationError {}

fn validate_finite(values: &[f32], field: &'static str) -> Result<(), ValidationError> {
    if let Some(component) = values.iter().position(|value| !value.is_finite()) {
        return Err(ValidationError::NonFinite { field, component });
    }
    Ok(())
}

pub fn validate_pose(pose: &Pose) -> Result<(), ValidationError> {
    validate_finite(&pose.orientation_xyzw, "orientation_xyzw")?;
    validate_finite(&pose.position_m, "position_m")?;
    // Accumulate in f64 so even extreme finite f32 input cannot overflow.
    let norm_squared: f64 = pose.orientation_xyzw.iter().map(|&value| f64::from(value).powi(2)).sum();
    if norm_squared == 0.0 { return Err(ValidationError::DegenerateQuaternion); }
    if (norm_squared - 1.0).abs() > QUATERNION_NORM_SQUARED_TOLERANCE {
        return Err(ValidationError::NonUnitQuaternion { norm_squared });
    }
    Ok(())
}

pub fn validate_views(views: &[ViewParams; 2]) -> Result<(), ValidationError> {
    for view in views {
        validate_pose(&view.pose)?;
        let fov = view.fov;
        validate_finite(&[fov.left, fov.right, fov.up, fov.down], "fov(left,right,up,down)")?;
        let limit = std::f32::consts::FRAC_PI_2;
        for (axis, lower, upper) in [("horizontal", fov.left, fov.right), ("vertical", fov.down, fov.up)] {
            if lower <= -limit || upper >= limit || lower >= upper {
                return Err(ValidationError::InvalidFov { axis });
            }
        }
    }
    Ok(())
}

pub fn validate_timestamp(timestamp: Duration) -> Result<(), ValidationError> {
    let nanos = timestamp.as_nanos();
    if nanos == 0 { return Err(ValidationError::ZeroTimestamp); }
    if nanos > i64::MAX as u128 { return Err(ValidationError::TimestampOutOfRange); }
    Ok(())
}

pub fn validate_tracking(sample: &TrackingSample) -> Result<(), ValidationError> {
    validate_timestamp(sample.poll_time)?;
    for motion in [Some(&sample.head), sample.left.as_ref(), sample.right.as_ref()].into_iter().flatten() {
        validate_pose(&motion.pose)?;
        validate_finite(&motion.linear_velocity_m_s, "linear_velocity_m_s")?;
        validate_finite(&motion.angular_velocity_rad_s, "angular_velocity_rad_s")?;
    }
    Ok(())
}

pub fn validate_hand_skeletons(skeletons: &[Option<HandSkeleton>; 2]) -> Result<(), ValidationError> {
    for skeleton in skeletons.iter().flatten() {
        for pose in skeleton {
            validate_pose(pose)?;
        }
    }
    Ok(())
}

pub(crate) fn normalize_haptics(duration: Duration, frequency: f32, amplitude: f32) -> Option<(f32, f32)> {
    if duration.is_zero() || duration.as_nanos() > i64::MAX as u128
        || !frequency.is_finite() || !amplitude.is_finite() {
        return None;
    }
    // OpenXR accepts amplitudes in 0..=1. A frequency of 0 lets the
    // runtime choose its default. ALVR gain can produce amplitudes above 1.
    Some((frequency.max(0.0), amplitude.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haptics_gain_and_invalid_pulses_are_bounded_for_openxr() {
        let pulse = Duration::from_millis(30);
        assert_eq!(normalize_haptics(pulse, 120.0, 1.7), Some((120.0, 1.0)));
        assert_eq!(normalize_haptics(pulse, -1.0, -0.1), Some((0.0, 0.0)));
        assert_eq!(normalize_haptics(pulse, f32::NAN, 0.5), None);
        assert_eq!(normalize_haptics(pulse, 100.0, f32::INFINITY), None);
        assert_eq!(normalize_haptics(Duration::ZERO, 100.0, 1.0), None);
        assert_eq!(normalize_haptics(Duration::from_nanos(i64::MAX as u64 + 1), 100.0, 1.0), None);
    }

    fn eye_views() -> [ViewParams; 2] {
        [-0.032, 0.032].map(|x| ViewParams {
            pose: Pose { position_m: [x, 0.0, 0.0], ..Pose::IDENTITY },
            fov: Fov { left: -0.8, right: 0.9, down: -0.7, up: 0.85 },
        })
    }

    #[test]
    fn quaternion_validation_rejects_nan_zero_and_non_unit_without_normalizing() {
        let mut pose = Pose::IDENTITY;
        pose.orientation_xyzw[0] = f32::NAN;
        assert!(matches!(validate_pose(&pose), Err(ValidationError::NonFinite { .. })));
        pose.orientation_xyzw = [0.0; 4];
        assert_eq!(validate_pose(&pose), Err(ValidationError::DegenerateQuaternion));
        pose.orientation_xyzw = [0.0, 0.0, 0.0, 2.0];
        assert!(matches!(validate_pose(&pose), Err(ValidationError::NonUnitQuaternion { .. })));
        assert_eq!(pose.orientation_xyzw[3], 2.0);
        pose.orientation_xyzw[3] = 1.004;
        assert!(validate_pose(&pose).is_ok());
        pose.orientation_xyzw[3] = 1.006;
        assert!(validate_pose(&pose).is_err());
    }

    #[test]
    fn extreme_finite_quaternion_and_infinite_position_are_rejected() {
        let mut pose = Pose { orientation_xyzw: [f32::MAX; 4], ..Pose::IDENTITY };
        assert!(matches!(validate_pose(&pose), Err(ValidationError::NonUnitQuaternion { norm_squared }) if norm_squared.is_finite()));
        pose = Pose::IDENTITY;
        pose.position_m[2] = f32::INFINITY;
        assert!(matches!(validate_pose(&pose), Err(ValidationError::NonFinite { field: "position_m", component: 2 })));
    }

    #[test]
    fn fov_rejects_reversed_equal_singular_and_nonfinite_angles_in_either_eye() {
        let valid = eye_views();
        assert!(validate_views(&valid).is_ok());
        for (left, right) in [(0.9, -0.8), (0.1, 0.1), (-std::f32::consts::FRAC_PI_2, 0.9), (-0.8, std::f32::consts::FRAC_PI_2)] {
            let mut views = valid;
            views[1].fov.left = left;
            views[1].fov.right = right;
            assert!(matches!(validate_views(&views), Err(ValidationError::InvalidFov { axis: "horizontal" })));
        }
        let mut views = valid;
        views[0].fov.down = views[0].fov.up;
        assert!(matches!(validate_views(&views), Err(ValidationError::InvalidFov { axis: "vertical" })));
        views[0].fov.down = f32::NAN;
        assert!(matches!(validate_views(&views), Err(ValidationError::NonFinite { .. })));
    }

    #[test]
    fn timestamp_bounds_preserve_nanosecond_precision() {
        assert_eq!(validate_timestamp(Duration::ZERO), Err(ValidationError::ZeroTimestamp));
        let timestamp = Duration::from_nanos(123_456_789);
        assert!(validate_timestamp(timestamp).is_ok());
        assert_eq!(timestamp.as_nanos(), 123_456_789);
        assert!(validate_timestamp(Duration::from_nanos(1)).is_ok());
        assert!(validate_timestamp(Duration::from_nanos(i64::MAX as u64)).is_ok());
        assert_eq!(validate_timestamp(Duration::from_nanos(i64::MAX as u64 + 1)), Err(ValidationError::TimestampOutOfRange));
        assert_eq!(validate_timestamp(Duration::MAX), Err(ValidationError::TimestampOutOfRange));
    }

    #[test]
    fn head_local_eyes_are_not_transformed_by_world_tracking_validation() {
        let views = eye_views();
        let before = views;
        let sample = TrackingSample {
            poll_time: Duration::from_nanos(1_000_000_001),
            head: Motion { pose: Pose { position_m: [5.0, 1.7, -3.0], ..Pose::IDENTITY }, ..Motion::default() },
            left: None,
            right: Some(Motion::default()),
        };
        assert!(validate_views(&views).is_ok());
        assert!(validate_tracking(&sample).is_ok());
        assert_eq!(views, before);
        assert_eq!(views[0].pose.position_m, [-0.032, 0.0, 0.0]);
        assert_eq!(views[1].pose.position_m, [0.032, 0.0, 0.0]);
        assert_eq!(sample.head.pose.position_m, [5.0, 1.7, -3.0]);
        assert_eq!(sample.poll_time.as_nanos(), 1_000_000_001);
    }

    #[test]
    fn optional_hand_velocities_are_validated() {
        let mut sample = TrackingSample { poll_time: Duration::from_nanos(1), head: Motion::default(), left: None, right: None };
        assert!(validate_tracking(&sample).is_ok());
        sample.left = Some(Motion { linear_velocity_m_s: [0.0, f32::NAN, 0.0], ..Motion::default() });
        assert!(matches!(validate_tracking(&sample), Err(ValidationError::NonFinite { field: "linear_velocity_m_s", component: 1 })));
        sample.left = None;
        sample.right = Some(Motion { angular_velocity_rad_s: [f32::NEG_INFINITY, 0.0, 0.0], ..Motion::default() });
        assert!(matches!(validate_tracking(&sample), Err(ValidationError::NonFinite { field: "angular_velocity_rad_s", component: 0 })));
    }

    #[test]
    fn skeleton_validation_checks_all_joints_of_either_hand() {
        assert!(validate_hand_skeletons(&[None, None]).is_ok());
        for hand in 0..2 {
            for joint in 0..26 {
                let mut skeletons = [None, None];
                let mut skeleton = [Pose::IDENTITY; 26];
                skeleton[joint].orientation_xyzw = [0.0; 4];
                skeletons[hand] = Some(skeleton);
                assert_eq!(validate_hand_skeletons(&skeletons), Err(ValidationError::DegenerateQuaternion));
                skeleton[joint] = Pose { position_m: [0.0, f32::NAN, 0.0], ..Pose::IDENTITY };
                skeletons[hand] = Some(skeleton);
                assert!(matches!(validate_hand_skeletons(&skeletons),
                    Err(ValidationError::NonFinite { field: "position_m", component: 1 })));
            }
        }
    }

    #[test]
    fn skeleton_validation_preserves_tracking_space_and_joint_order() {
        let skeletons = [Some(std::array::from_fn(|joint| Pose {
            position_m: [4.0 + joint as f32 * 0.01, 1.2, -2.0],
            orientation_xyzw: [0.0, 1.0, 0.0, 0.0],
        })), None];
        let before = skeletons;
        assert!(validate_hand_skeletons(&skeletons).is_ok());
        assert_eq!(skeletons, before);
        assert_eq!(skeletons[0].unwrap()[0].position_m, [4.0, 1.2, -2.0]);
        assert_eq!(skeletons[0].unwrap()[25].position_m, [4.25, 1.2, -2.0]);
    }
}
