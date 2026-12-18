// SPDX-License-Identifier: MIT OR Apache-2.0
//! Optional, allocation-free hand input shared by Desktop and PCVR.
//!
//! Enable `XR_EXT_hand_tracking` and `XR_FB_hand_tracking_aim` before creating
//! the session. All poses are in the caller's base space at the requested time.

use openxr as xr;
use std::ptr;

pub const JOINT_COUNT: usize = xr::HAND_JOINT_COUNT;

#[derive(Clone, Copy, Debug)]
pub struct HandInput {
    /// Tracked palm pose, suitable for manipulating the desktop screen.
    pub grip: xr::Posef,
    /// Runtime-provided ray pose. Its forward direction is local -Z.
    pub aim: xr::Posef,
    /// Index-to-thumb pinch strength, from zero to one.
    pub pinch: f32,
    /// Middle/ring/little finger curl, from an open hand to a closed fist.
    pub squeeze: f32,
    /// OpenXR default joint order, including palm and wrist, in the base space.
    pub joints: [xr::Posef; JOINT_COUNT],
}

pub struct Hands {
    // The trackers own their session too. Keeping it here also gives us the
    // loaded extension function without storing an unowned raw function table.
    session: xr::Session<xr::OpenGlEs>,
    trackers: [xr::HandTracker; 2],
}

impl Hands {
    /// Unsupported extensions or tracking hardware leave Touch input usable.
    pub fn new(session: &xr::Session<xr::OpenGlEs>) -> Option<Self> {
        let extensions = session.instance().exts();
        if extensions.ext_hand_tracking.is_none() || extensions.fb_hand_tracking_aim.is_none() {
            return None;
        }
        let left = match session.create_hand_tracker(xr::Hand::LEFT) {
            Ok(tracker) => tracker,
            Err(error) => {
                crate::log_message(5, &format!("Hand tracking unavailable: {error:?}"));
                return None;
            }
        };
        let right = match session.create_hand_tracker(xr::Hand::RIGHT) {
            Ok(tracker) => tracker,
            Err(error) => {
                crate::log_message(5, &format!("Right hand tracking unavailable: {error:?}"));
                return None;
            }
        };
        crate::log_message(4, "Hand trackers created; EXT joints + FB aim");
        Some(Self {
            session: session.clone(),
            trackers: [left, right],
        })
    }

    /// Left, then right. Loss of tracking or a reserved system gesture returns
    /// `None`, so callers can release held buttons instead of using stale poses.
    pub fn sample(&self, base: &xr::Space, time: xr::Time) -> [Option<HandInput>; 2] {
        let Some(extension) = self.session.instance().exts().ext_hand_tracking.as_ref() else {
            return [None, None];
        };
        let info = xr::sys::HandJointsLocateInfoEXT {
            ty: xr::sys::HandJointsLocateInfoEXT::TYPE,
            next: ptr::null(),
            base_space: base.as_raw(),
            time,
        };
        std::array::from_fn(|index| {
            // Initialize every output field as an additional safeguard against
            // reading undefined joint data when a runtime reports inactive input.
            let mut joints = [xr::sys::HandJointLocationEXT::default(); JOINT_COUNT];
            let mut aim = empty_aim();
            let mut locations = xr::sys::HandJointLocationsEXT {
                ty: xr::sys::HandJointLocationsEXT::TYPE,
                next: (&raw mut aim).cast(),
                is_active: false.into(),
                joint_count: JOINT_COUNT as u32,
                joint_locations: joints.as_mut_ptr(),
            };
            // SAFETY: The RAII tracker belongs to this live session. The base
            // space/time are supplied by its frame loop; all output pointers and
            // the correctly typed FB aim output chain live through the call.
            let result = unsafe {
                (extension.locate_hand_joints)(self.trackers[index].as_raw(), &info, &mut locations)
            };
            if result != xr::sys::Result::SUCCESS
                || !bool::from(locations.is_active)
                || locations.joint_count != JOINT_COUNT as u32
            {
                return None;
            }
            validated_input(&joints, &aim)
        })
    }
}

fn empty_aim() -> xr::sys::HandTrackingAimStateFB {
    xr::sys::HandTrackingAimStateFB {
        ty: xr::sys::HandTrackingAimStateFB::TYPE,
        next: ptr::null_mut(),
        status: xr::sys::HandTrackingAimFlagsFB::EMPTY,
        aim_pose: xr::Posef::IDENTITY,
        pinch_strength_index: 0.0,
        pinch_strength_middle: 0.0,
        pinch_strength_ring: 0.0,
        pinch_strength_little: 0.0,
    }
}

fn validated_input(
    locations: &[xr::sys::HandJointLocationEXT; JOINT_COUNT],
    aim: &xr::sys::HandTrackingAimStateFB,
) -> Option<HandInput> {
    use xr::sys::{HandTrackingAimFlagsFB as Aim, SpaceLocationFlags as Location};
    // COMPUTED means additional data sources were used; VALID alone is the
    // required validity flag. Reserve both forms of Meta system gestures.
    if !aim.status.contains(Aim::VALID)
        || aim
            .status
            .intersects(Aim::SYSTEM_GESTURE | Aim::MENU_PRESSED)
        || !valid_pose(aim.aim_pose)
        || !aim.pinch_strength_index.is_finite()
    {
        return None;
    }
    let valid = Location::POSITION_VALID | Location::ORIENTATION_VALID;
    let tracked = Location::POSITION_TRACKED | Location::ORIENTATION_TRACKED;
    for (index, joint) in locations.iter().enumerate() {
        if !joint.location_flags.contains(valid)
            || !valid_pose(joint.pose)
            || (index < 2 && !joint.location_flags.contains(tracked))
        {
            return None;
        }
    }
    let joints = locations.map(|joint| joint.pose);
    Some(HandInput {
        grip: joints[0],
        aim: aim.aim_pose,
        pinch: aim.pinch_strength_index.clamp(0.0, 1.0),
        squeeze: squeeze_strength(&joints),
        joints,
    })
}

fn valid_pose(pose: xr::Posef) -> bool {
    let p = pose.position;
    let q = pose.orientation;
    let norm = q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w;
    p.x.is_finite()
        && p.y.is_finite()
        && p.z.is_finite()
        && norm.is_finite()
        && (norm - 1.0).abs() < 0.01
}

fn distance(a: xr::Vector3f, b: xr::Vector3f) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

fn squeeze_strength(joints: &[xr::Posef; JOINT_COUNT]) -> f32 {
    // The tip-to-proximal chord shrinks relative to the finger's bone lengths
    // when curled. This ratio is independent of hand size and does not couple
    // grabbing to the index pinch used for clicking.
    let mut total = 0.0;
    for proximal in [12, 17, 22] {
        let p = |offset: usize| joints[proximal + offset].position;
        let length = distance(p(0), p(1)) + distance(p(1), p(2)) + distance(p(2), p(3));
        if length.is_finite() && length > 0.0001 {
            total += ((0.9 - distance(p(0), p(3)) / length) / 0.45).clamp(0.0, 1.0);
        }
    }
    total / 3.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_locations() -> [xr::sys::HandJointLocationEXT; JOINT_COUNT] {
        let mut locations = [xr::sys::HandJointLocationEXT::default(); JOINT_COUNT];
        for joint in &mut locations {
            joint.location_flags = xr::SpaceLocationFlags::POSITION_VALID
                | xr::SpaceLocationFlags::ORIENTATION_VALID
                | xr::SpaceLocationFlags::POSITION_TRACKED
                | xr::SpaceLocationFlags::ORIENTATION_TRACKED;
            joint.pose = xr::Posef::IDENTITY;
        }
        locations
    }

    fn valid_aim() -> xr::sys::HandTrackingAimStateFB {
        let mut aim = empty_aim();
        aim.status = xr::sys::HandTrackingAimFlagsFB::VALID;
        aim.pinch_strength_index = 0.85;
        aim
    }

    #[test]
    fn accepts_valid_aim_without_optional_computed_bit() {
        let input = validated_input(&valid_locations(), &valid_aim()).unwrap();
        assert_eq!(input.pinch, 0.85);
    }

    #[test]
    fn rejects_reserved_system_gestures_and_lost_joints() {
        for flag in [
            xr::sys::HandTrackingAimFlagsFB::SYSTEM_GESTURE,
            xr::sys::HandTrackingAimFlagsFB::MENU_PRESSED,
        ] {
            let mut aim = valid_aim();
            aim.status |= flag;
            assert!(validated_input(&valid_locations(), &aim).is_none());
        }
        let mut locations = valid_locations();
        locations[10].location_flags = xr::SpaceLocationFlags::EMPTY;
        assert!(validated_input(&locations, &valid_aim()).is_none());
        locations = valid_locations();
        locations[1].location_flags =
            xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID;
        assert!(validated_input(&locations, &valid_aim()).is_none());
    }

    #[test]
    fn rejects_nonfinite_and_nonunit_runtime_poses() {
        let mut aim = valid_aim();
        aim.pinch_strength_index = f32::NAN;
        assert!(validated_input(&valid_locations(), &aim).is_none());
        for bad in [f32::NAN, f32::INFINITY] {
            let mut locations = valid_locations();
            locations[4].pose.position.x = bad;
            assert!(validated_input(&locations, &valid_aim()).is_none());
        }
        let mut locations = valid_locations();
        locations[0].pose.orientation.w = 0.0;
        assert!(validated_input(&locations, &valid_aim()).is_none());
    }

    #[test]
    fn fist_curl_is_independent_of_hand_size_and_index_pinch() {
        for scale in [0.5, 1.0, 2.0] {
            let mut joints = [xr::Posef::IDENTITY; JOINT_COUNT];
            for proximal in [12, 17, 22] {
                for offset in 0..4 {
                    joints[proximal + offset].position.x = offset as f32 * 0.02 * scale;
                }
            }
            assert_eq!(squeeze_strength(&joints), 0.0);
            for proximal in [12, 17, 22] {
                for (offset, (x, y)) in [(0.0, 0.0), (0.02, 0.0), (0.02, 0.02), (0.0, 0.02)]
                    .into_iter()
                    .enumerate()
                {
                    joints[proximal + offset].position.x = x * scale;
                    joints[proximal + offset].position.y = y * scale;
                }
            }
            assert_eq!(squeeze_strength(&joints), 1.0);
        }
    }
}
