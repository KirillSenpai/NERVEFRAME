// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{collections::VecDeque, time::Duration};

pub(crate) struct StageChange {
    pub display_time: i64,
    pub tracking_time: Option<Duration>,
    pub rebase: Option<Rebase>,
}

#[derive(Default)]
pub(crate) struct StageChanges {
    pending: VecDeque<StageChange>,
    effective: Option<Duration>,
}

impl StageChanges {
    pub fn schedule(&mut self, change: StageChange) {
        let index = self
            .pending
            .partition_point(|pending| pending.display_time <= change.display_time);
        self.pending.insert(index, change);
    }

    pub fn take_effective(&mut self, display_time: i64) -> Option<StageChange> {
        if self.pending.front()?.display_time > display_time {
            return None;
        }
        self.pending.pop_front()
    }

    pub fn commit(&mut self, tracking_time: Duration) -> bool {
        if self
            .effective
            .is_some_and(|previous| tracking_time < previous)
        {
            return false;
        }
        self.effective = Some(tracking_time);
        true
    }

    pub fn admits(&self, timestamp: Duration) -> bool {
        self.effective.is_none_or(|cutoff| timestamp >= cutoff)
            && self.pending.front().is_none_or(|change| {
                change
                    .tracking_time
                    .is_some_and(|cutoff| timestamp < cutoff)
            })
    }
}

/// The OpenXR event gives the new natural origin in the previous space.
/// Store its inverse rotation so an already-rendered eye can move to the
/// new coordinates without changing the image or field of view.
#[derive(Clone, Copy)]
pub(crate) struct Rebase {
    inverse: [f32; 4],
    origin: [f32; 3],
}

impl Rebase {
    pub fn from_change(rotation: [f32; 4], origin: [f32; 3]) -> Option<Self> {
        let [x, y, z, w] = unit(rotation)?;
        origin
            .iter()
            .all(|value| value.is_finite())
            .then_some(Self {
                inverse: [-x, -y, -z, w],
                origin,
            })
    }

    pub fn eye(self, rotation: [f32; 4], position: [f32; 3]) -> Option<([f32; 4], [f32; 3])> {
        let rotation = unit(multiply(self.inverse, rotation))?;
        let [x, y, z, w] = self.inverse;
        let axis = [x, y, z];
        let offset = std::array::from_fn(|i| position[i] - self.origin[i]);
        let cross = cross_product(axis, offset);
        let second = cross_product(axis, cross);
        let position = std::array::from_fn(|i| offset[i] + 2.0 * (w * cross[i] + second[i]));
        position
            .iter()
            .all(|value| value.is_finite())
            .then_some((rotation, position))
    }
}

fn unit(rotation: [f32; 4]) -> Option<[f32; 4]> {
    let norm_squared: f32 = rotation.iter().map(|v| v * v).sum();
    if !(0.99..=1.01).contains(&norm_squared) {
        return None;
    }
    let norm = norm_squared.sqrt();
    Some(rotation.map(|value| value / norm))
}

fn cross_product([ax, ay, az]: [f32; 3], [bx, by, bz]: [f32; 3]) -> [f32; 3] {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn multiply([ax, ay, az, aw]: [f32; 4], [bx, by, bz, bw]: [f32; 4]) -> [f32; 4] {
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_1_SQRT_2;

    const IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

    fn nearly<const N: usize>(actual: [f32; N], expected: [f32; N]) {
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-5)
        );
    }

    fn change(at: u64) -> StageChange {
        StageChange {
            display_time: at as i64,
            tracking_time: Some(Duration::from_nanos(at)),
            rebase: None,
        }
    }

    #[test]
    fn boundary_uses_predicted_display_time_and_equality_is_new() {
        let mut changes = StageChanges::default();
        changes.schedule(change(10));
        assert!(changes.take_effective(9).is_none());
        assert!(changes.admits(Duration::from_nanos(9)));
        assert!(!changes.admits(Duration::from_nanos(10)));
        let change = changes.take_effective(10).unwrap();
        assert!(change.rebase.is_none());
        let time = change.tracking_time.unwrap();
        assert!(changes.commit(time));
        assert!(!changes.admits(Duration::from_nanos(9)));
        assert!(changes.admits(time));
    }

    #[test]
    fn later_notice_does_not_overwrite_earlier_boundary_or_admit_old_frames() {
        let mut changes = StageChanges::default();
        changes.schedule(change(20));
        changes.schedule(change(10));
        let first = changes.take_effective(20).unwrap().tracking_time.unwrap();
        assert!(changes.commit(first));
        assert!(changes.admits(first));
        assert!(!changes.admits(Duration::from_nanos(20)));
        let second = changes.take_effective(20).unwrap().tracking_time.unwrap();
        assert!(changes.commit(second));
        assert!(!changes.commit(first));
        assert!(changes.admits(second));
        assert!(!changes.admits(first));
    }

    #[test]
    fn inverse_transform_keeps_physical_eye_pose_and_stereo_separation() {
        let s = FRAC_1_SQRT_2;
        let rotation = [0.0, s, 0.0, s];
        let transform = Rebase::from_change(rotation, [2.0, 1.0, 4.0]).unwrap();
        let (eye_rotation, left) = transform.eye(rotation, [2.97, 2.0, 4.0]).unwrap();
        let (_, right) = transform.eye(rotation, [3.03, 2.0, 4.0]).unwrap();
        nearly(eye_rotation, IDENTITY);
        nearly(left, [0.0, 1.0, 0.97]);
        nearly(right, [0.0, 1.0, 1.03]);
        let (_, second) = transform.eye(IDENTITY, [3.0, 2.0, 4.0]).unwrap();
        nearly(second, [0.0, 1.0, 1.0]);
    }

    #[test]
    fn unusable_pose_does_not_produce_a_transform() {
        assert!(Rebase::from_change([0.0; 4], [0.0; 3]).is_none());
        assert!(Rebase::from_change(IDENTITY, [f32::NAN, 0.0, 0.0]).is_none());
        let transform = Rebase::from_change(IDENTITY, [0.0; 3]).unwrap();
        assert!(transform.eye(IDENTITY, [f32::INFINITY, 0.0, 0.0]).is_none());
    }

    #[test]
    fn unmapped_clock_boundary_waits_for_a_conservative_cutoff() {
        let mut changes = StageChanges::default();
        changes.schedule(StageChange {
            display_time: 10,
            tracking_time: None,
            rebase: None,
        });
        assert!(!changes.admits(Duration::from_nanos(9)));
        assert!(changes.take_effective(9).is_none());
        assert!(changes.take_effective(10).is_some());
        assert!(changes.commit(Duration::from_nanos(11)));
        assert!(!changes.admits(Duration::from_nanos(10)));
        assert!(changes.admits(Duration::from_nanos(11)));
    }
}
