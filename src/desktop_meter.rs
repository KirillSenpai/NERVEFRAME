// SPDX-License-Identifier: MIT OR Apache-2.0
//! Desktop-only telemetry. A SurfaceTexture latch and a headset display scan
//! are different events. Never label this cadence as game or display FPS.
use crate::game_menu::Stats;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

// A profile change recreates the desktop session without restarting the
// process. Keep distinct epochs even when the new meter starts at sequence 1.
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub struct DesktopMeter {
    start: Option<(Instant, Option<u64>)>,
    last_frame: Option<Instant>,
    intervals_us: Vec<u32>,
    current: Stats,
    epoch: u64,
    sequence: u64,
    raw: String,
}

impl DesktopMeter {
    pub fn update(&mut self, now: Instant, latches: Option<u64>, visible: bool) -> Stats {
        if !visible {
            self.start = None;
            self.last_frame = None;
            self.intervals_us.clear();
            self.current = Stats::default();
            return self.current;
        }
        if self.start.is_none() {
            self.epoch = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
            self.sequence = 0;
        }
        let (start, first) = *self.start.get_or_insert((now, latches));
        if let Some(previous) = self.last_frame.replace(now) {
            let micros = now.duration_since(previous).as_micros().min(u32::MAX as u128);
            self.intervals_us.push(micros as u32);
        }
        let elapsed = now.duration_since(start);
        if elapsed < Duration::from_secs(1) || self.intervals_us.is_empty() {
            return self.current;
        }
        let latches_per_sec = first.zip(latches).and_then(|(old, last)| last.checked_sub(old))
            .map(|count| (count as f32 / elapsed.as_secs_f32()).round() as u16);
        // Retain original order and sample count for offline comparisons.
        // One 1-second slice fits logcat comfortably even at 120 Hz.
        self.raw.clear();
        for &dt in &self.intervals_us {
            if !self.raw.is_empty() { self.raw.push(','); }
            let _ = write!(self.raw, "{dt}");
        }
        self.sequence += 1;
        self.intervals_us.sort_unstable();
        let percentile = |p: usize| self.intervals_us[(self.intervals_us.len() * p).div_ceil(100) - 1];
        self.current = Stats {
            latches_per_sec,
            frame_p95_tenths_ms: Some((percentile(95) / 100).min(u16::MAX as u32) as u16),
        };
        crate::log_message(4, &format!(
            "desktop_cadence sample_ms={} intervals={} xr_p50_us={} xr_p95_us={} xr_p99_us={} latches_per_sec={} epoch={} seq={} raw_us={}",
            elapsed.as_millis(), self.intervals_us.len(), percentile(50), percentile(95), percentile(99),
            latches_per_sec.map_or(-1, i32::from), self.epoch, self.sequence, self.raw
        ));
        self.intervals_us.clear();
        self.start = Some((now, latches));
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_intervals_and_latches_independently_and_resets_on_pause() {
        let start = Instant::now();
        let mut meter = DesktopMeter::default();
        for n in 0..=100 {
            meter.update(start + Duration::from_millis(n * 10), Some(n / 2), true);
        }
        assert_eq!(meter.current.latches_per_sec, Some(50));
        assert_eq!(meter.current.frame_p95_tenths_ms, Some(100));
        assert_eq!(meter.update(start + Duration::from_secs(2), Some(55), false), Stats::default());
        assert_eq!(meter.update(start + Duration::from_secs(3), Some(70), true), Stats::default());
    }

    #[test]
    fn log_preserves_order_and_starts_new_epoch_after_focus_loss() {
        let start = Instant::now();
        let mut meter = DesktopMeter::default();
        for ms in [0, 600, 800, 1000] {
            meter.update(start + Duration::from_millis(ms), None, true);
        }
        let first = meter.epoch;
        assert_eq!(meter.sequence, 1);
        assert_eq!(meter.raw, "600000,200000,200000");
        assert_eq!(meter.current.latches_per_sec, None);
        meter.update(start + Duration::from_secs(2), None, true);
        assert_eq!(meter.sequence, 2);
        meter.update(start + Duration::from_secs(3), None, false);
        meter.update(start + Duration::from_secs(7), Some(10), true);
        meter.update(start + Duration::from_secs(8), Some(2), true);
        assert_ne!(meter.epoch, first);
        assert_eq!(meter.sequence, 1);
        assert_eq!(meter.raw, "1000000");
        assert_eq!(meter.current.latches_per_sec, None);
    }
}
