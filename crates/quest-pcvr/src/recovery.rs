// SPDX-License-Identifier: MIT OR Apache-2.0
use std::time::{Duration, Instant};

const RETRY_DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct DecoderRecovery {
    used: bool,
    retry_at: Option<Instant>,
}

impl DecoderRecovery {
    pub fn schedule(&mut self, now: Instant) -> bool {
        if self.used {
            return false;
        }
        self.used = true;
        self.retry_at = Some(now + RETRY_DELAY);
        true
    }

    pub fn waiting(&self) -> bool {
        self.retry_at.is_some()
    }

    pub fn take_ready(&mut self, now: Instant, focused: bool) -> bool {
        if !focused || self.retry_at.is_none_or(|time| now < time) {
            return false;
        }
        self.retry_at = None;
        true
    }

    pub fn cancel(&mut self) {
        self.retry_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_waits_for_delay_and_focus_and_runs_once() {
        let now = Instant::now();
        let mut recovery = DecoderRecovery::default();
        assert!(recovery.schedule(now));
        assert!(!recovery.take_ready(now, true));
        assert!(!recovery.take_ready(now + RETRY_DELAY, false));
        assert!(recovery.waiting());
        assert!(recovery.take_ready(now + RETRY_DELAY, true));
        assert!(!recovery.take_ready(now + RETRY_DELAY, true));
        assert!(!recovery.schedule(now + RETRY_DELAY));
    }

    #[test]
    fn stopping_cancels_retry_until_a_new_session() {
        let now = Instant::now();
        let mut recovery = DecoderRecovery::default();
        assert!(recovery.schedule(now));
        recovery.cancel();
        assert!(!recovery.waiting());
        assert!(!recovery.take_ready(now + RETRY_DELAY, true));
        assert!(DecoderRecovery::default().schedule(now));
    }
}
