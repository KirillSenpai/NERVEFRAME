// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bounded, monotonic xrEndFrame return intervals. No allocations on ordinary
//! frames, no controller data or images. These are not compositor timings.
use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Fresh,
    Reused,
    Standby,
    NoProjection,
    RenderSuppressed,
}

impl Event {
    pub fn classify(render: bool, projection: bool, fresh: bool, cached: bool) -> Self {
        match (render, projection, fresh, cached) {
            (false, _, _, _) => Self::RenderSuppressed,
            (_, false, _, _) => Self::NoProjection,
            (_, _, true, _) => Self::Fresh,
            (_, _, _, true) => Self::Reused,
            _ => Self::Standby,
        }
    }

    fn code(self) -> char {
        match self {
            Self::Fresh => 'F',
            Self::Reused => 'R',
            Self::Standby => 'B',
            Self::NoProjection => 'X',
            Self::RenderSuppressed => 'S',
        }
    }
}

pub struct Cadence<K> {
    previous: Option<(K, Instant, i64, i64)>,
    start: Instant,
    epoch: u64,
    seq: u64,
    predicted_gaps: i64,
    raw: String,
}

impl<K: Copy + Eq> Cadence<K> {
    pub fn new() -> Self {
        Self {
            previous: None,
            start: Instant::now(),
            epoch: 0,
            seq: 0,
            predicted_gaps: 0,
            raw: String::with_capacity(2600),
        }
    }

    pub fn reset(&mut self) {
        self.previous = None;
        self.raw.clear();
    }

    // Only complete windows are emitted. Never bridge two streams, passthrough
    // modes, refresh rates or focus periods, even if the above IDs are reused.
    pub fn record(
        &mut self,
        key: K,
        now: Instant,
        predicted_ns: i64,
        period_ns: i64,
        event: Event,
    ) -> Option<String> {
        if period_ns <= 0 {
            self.reset();
            return None;
        }
        let Some((_, last, last_prediction, _)) =
            self.previous.filter(|&(prior, _, time, period)| {
                prior == key && time < predicted_ns && period.abs_diff(period_ns) < 10_000
            })
        else {
            self.reset();
            if event == Event::Fresh {
                self.previous = Some((key, now, predicted_ns, period_ns));
                self.epoch = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
                self.start = now;
                self.seq = 0;
                self.predicted_gaps = 0;
            }
            return None;
        };
        self.previous = Some((key, now, predicted_ns, period_ns));
        // Empty predicted slots between successive xrWaitFrame calls. They
        // cannot establish that the panel or the game missed a frame.
        let delta = predicted_ns.saturating_sub(last_prediction);
        let slots = delta.saturating_add(period_ns / 2) / period_ns;
        self.predicted_gaps += (slots - 1).max(0);
        if !self.raw.is_empty() {
            self.raw.push(',');
        }
        let _ = write!(
            self.raw,
            "{}{}",
            event.code(),
            now.duration_since(last).as_micros()
        );
        if now.duration_since(self.start) < Duration::from_secs(2) && self.raw.len() < 2500 {
            return None;
        }
        self.seq += 1;
        let line = format!(
            "pcvr_cadence rev=1 epoch={} seq={} period_ns={} predicted_gaps={} raw_us={}",
            self.epoch, self.seq, period_ns, self.predicted_gaps, self.raw
        );
        self.start = now;
        self.raw.clear();
        self.predicted_gaps = 0;
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Event::*;

    #[test]
    fn distinguishes_no_render_no_projection_and_cache() {
        assert!(Event::classify(false, false, false, true) == RenderSuppressed);
        assert!(Event::classify(true, false, false, true) == NoProjection);
        assert!(Event::classify(true, true, false, false) == Standby);
        assert!(Event::classify(true, true, false, true) == Reused);
        assert!(Event::classify(true, true, true, true) == Fresh);
    }

    #[test]
    fn captures_all_events_and_preserves_window_boundary() {
        let t = Instant::now();
        let mut meter = Cadence::new();
        let mut record = |ms, kind| {
            meter.record(
                1,
                t + Duration::from_millis(ms),
                ms as i64 * 1_000_000,
                10_000_000,
                kind,
            )
        };
        assert!(record(0, Standby).is_none());
        assert!(record(10, Fresh).is_none());
        assert!(record(20, Reused).is_none());
        assert!(record(40, NoProjection).is_none());
        assert!(record(50, RenderSuppressed).is_none());
        assert!(record(60, Standby).is_none());
        let line = record(2010, Fresh).unwrap();
        assert!(line.contains("seq=1 period_ns=10000000 predicted_gaps=195 "));
        assert!(line.ends_with("raw_us=R10000,X20000,S10000,B10000,F1950000"));
        let next = record(4010, Reused).unwrap();
        assert!(next.contains("seq=2 ") && next.ends_with("raw_us=R2000000"));
    }

    #[test]
    fn disconnect_switch_and_pause_drop_unfinished_windows() {
        let t = Instant::now();
        let mut meter = Cadence::new();
        let record = |m: &mut Cadence<u8>, id, ms, period| {
            m.record(
                id,
                t + Duration::from_millis(ms),
                ms as i64 * 1_000_000,
                period,
                Fresh,
            )
        };
        assert!(record(&mut meter, 1, 0, 10_000_000).is_none());
        assert!(record(&mut meter, 2, 3000, 10_000_000).is_none());
        assert!(record(&mut meter, 2, 6000, 11_111_111).is_none());
        meter.reset();
        assert!(record(&mut meter, 2, 9000, 11_111_111).is_none());
        assert!(
            record(&mut meter, 2, 11000, 11_111_111)
                .unwrap()
                .ends_with("raw_us=F2000000")
        );
    }
}
