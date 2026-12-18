// SPDX-License-Identifier: MIT OR Apache-2.0

use std::collections::VecDeque;

/// One identity sequence for the lifetime of a SurfaceTexture. An ALVR
/// source pose can be reused or chosen out of order by the Windows driver.
#[derive(Default)]
pub(crate) struct ImageTimestamps {
    last_image_ns: i64,
    last_source_ns: i64,
}

impl ImageTimestamps {
    pub(crate) fn accept(&mut self, source_ns: i64) -> Option<(i64, bool)> {
        if source_ns <= 0 {
            return None;
        }
        let image_ns = source_ns.max(self.last_image_ns.checked_add(1)?);
        let non_monotonic_source = source_ns <= self.last_source_ns;
        self.last_image_ns = image_ns;
        self.last_source_ns = source_ns;
        Some((image_ns, non_monotonic_source))
    }

    pub(crate) fn reset_source_history(&mut self) {
        // A queued surface image can outlive the codec revision.
        self.last_source_ns = 0;
    }
}

/// Once a known output advances the presentation watermark, older mappings
/// can no longer yield a presentable image. Some codecs omit their outputs.
pub(crate) fn retire_completed<T>(
    pending: &mut VecDeque<T>,
    output_ns: i64,
    image_ns: impl Fn(&T) -> i64,
) -> Option<(T, usize)> {
    let skipped = pending.iter().position(|stamp| image_ns(stamp) == output_ns)?;
    pending.drain(..=skipped).last().map(|stamp| (stamp, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_and_reordered_source_poses_receive_distinct_image_ids() {
        let mut timestamps = ImageTimestamps::default();
        assert_eq!(timestamps.accept(1_000), Some((1_000, false)));
        assert_eq!(timestamps.accept(1_010), Some((1_010, false)));
        assert_eq!(timestamps.accept(1_010), Some((1_011, true)));
        assert_eq!(timestamps.accept(1_005), Some((1_012, true)));
        assert_eq!(timestamps.accept(1_009), Some((1_013, false)));
        assert_eq!(timestamps.accept(1_030), Some((1_030, false)));
    }

    #[test]
    fn codec_replacement_keeps_image_identity_unique() {
        let mut timestamps = ImageTimestamps::default();
        assert_eq!(timestamps.accept(42), Some((42, false)));
        timestamps.reset_source_history();
        assert_eq!(timestamps.accept(17), Some((43, false)));
    }

    #[test]
    fn invalid_or_exhausted_timestamps_do_not_wrap() {
        let mut timestamps = ImageTimestamps::default();
        assert_eq!(timestamps.accept(0), None);
        assert_eq!(timestamps.accept(-1), None);
        assert_eq!(timestamps.accept(1), Some((1, false)));
        assert_eq!(timestamps.accept(i64::MAX), Some((i64::MAX, false)));
        assert_eq!(timestamps.accept(1), None);
        timestamps.reset_source_history();
        assert_eq!(timestamps.accept(1), None);
    }

    #[test]
    fn known_output_retires_skipped_mappings_but_unknown_output_keeps_them() {
        let mut pending = VecDeque::from([(10, "pose 1"), (20, "pose 2"), (30, "pose 1"), (40, "pose 3")]);
        assert_eq!(retire_completed(&mut pending, 35, |stamp| stamp.0), None);
        assert_eq!(pending.len(), 4);
        assert_eq!(retire_completed(&mut pending, 30, |stamp| stamp.0), Some(((30, "pose 1"), 2)));
        assert_eq!(pending, VecDeque::from([(40, "pose 3")]));
        assert_eq!(retire_completed(&mut pending, 20, |stamp| stamp.0), None);
        assert_eq!(retire_completed(&mut pending, 40, |stamp| stamp.0), Some(((40, "pose 3"), 0)));
        assert!(pending.is_empty());
    }
}
