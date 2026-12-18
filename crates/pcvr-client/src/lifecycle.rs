// SPDX-License-Identifier: MIT OR Apache-2.0
//! Lifecycle reconciliation without ALVR or a live connection.
//!
//! Desired state can coalesce, but closing a frame gate on pause creates an
//! obligation to disconnect. A later resume must not erase that obligation.

use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const PAUSED: u8 = 0;
pub(crate) const RESUMED: u8 = 1;
pub(crate) const SHUTDOWN: u8 = 2;

pub(crate) struct Requests {
    // Publish intent and its mandatory pause in one indivisible word.
    word: AtomicU64,
    completed_pause_epoch: AtomicU64,
}

#[derive(Clone, Copy)]
pub(crate) struct Snapshot { desired: u8, pause_epoch: u64 }

impl Requests {
    pub(crate) fn new() -> Self {
        Self { word: AtomicU64::new(PAUSED as u64), completed_pause_epoch: AtomicU64::new(0) }
    }

    pub(crate) fn request(&self, desired: u8) {
        let _ = self.word.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            if current & 3 == SHUTDOWN as u64 { return None; }
            let epoch_bits = (current & !3).wrapping_add(if desired == PAUSED { 4 } else { 0 });
            Some(epoch_bits | desired as u64)
        });
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let word = self.word.load(Ordering::Acquire);
        Snapshot { desired: (word & 3) as u8, pause_epoch: word >> 2 }
    }

    pub(crate) fn pause_completed(&self, epoch: u64) {
        self.completed_pause_epoch.store(epoch, Ordering::Release);
    }

    // Immediate admission barrier without a late gate.close() racing a newly
    // completed reconnect. The renderer/decoder gate is separately worker-owned.
    pub(crate) fn permits_stream(&self) -> bool {
        let request = self.snapshot();
        request.desired == RESUMED
            && request.pause_epoch == self.completed_pause_epoch.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action { Idle, Pause { epoch: u64 }, Resume, Stop }

pub(crate) struct Reconciler { applied: u8, completed_pause_epoch: u64 }
impl Reconciler {
    pub(crate) fn new() -> Self { Self { applied: PAUSED, completed_pause_epoch: 0 } }

    pub(crate) fn next(&self, requested: Snapshot) -> Action {
        if requested.desired == SHUTDOWN { Action::Stop }
        else if requested.pause_epoch != self.completed_pause_epoch
            || (requested.desired == PAUSED && self.applied == RESUMED) {
            Action::Pause { epoch: requested.pause_epoch }
        } else if requested.desired == RESUMED && self.applied == PAUSED { Action::Resume }
        else { Action::Idle }
    }

    /// Acknowledge only after the blocking core operation actually returned.
    pub(crate) fn completed(&mut self, action: Action) {
        match action {
            Action::Pause { epoch } => { self.applied = PAUSED; self.completed_pause_epoch = epoch; }
            Action::Resume => self.applied = RESUMED,
            Action::Idle | Action::Stop => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A small observable transport model: only completing Pause disconnects;
    // resuming a disconnected transport starts a new stream/CSD generation.
    #[derive(Default)]
    struct Transport { connected: bool, generation: u64, disconnects: u32 }
    impl Transport {
        fn apply(&mut self, worker: &mut Reconciler, action: Action) {
            match action {
                Action::Pause { .. } => {
                    if self.connected { self.disconnects += 1; }
                    self.connected = false;
                }
                Action::Resume => {
                    assert!(!self.connected, "resume must follow a real disconnect");
                    self.connected = true;
                    self.generation += 1;
                }
                Action::Stop => self.connected = false,
                Action::Idle => (),
            }
            worker.completed(action);
        }
    }

    #[test]
    fn coalesced_pause_resume_reconnects_before_a_new_stream() {
        let requests = Requests::new(); let mut worker = Reconciler::new(); let mut transport = Transport::default();
        requests.request(RESUMED);
        let start = worker.next(requests.snapshot());
        transport.apply(&mut worker, start);
        assert_eq!(transport.generation, 1);
        requests.request(PAUSED);
        requests.request(RESUMED); // Both arrive before the next worker tick.
        assert!(!requests.permits_stream(), "old decoder admission must close immediately");
        let pause = worker.next(requests.snapshot());
        assert!(matches!(pause, Action::Pause { .. }));
        transport.apply(&mut worker, pause);
        if let Action::Pause { epoch } = pause { requests.pause_completed(epoch); }
        assert!(!transport.connected);
        let resume = worker.next(requests.snapshot());
        assert_eq!(resume, Action::Resume);
        transport.apply(&mut worker, resume);
        assert!(transport.connected);
        assert_eq!((transport.disconnects, transport.generation), (1, 2));
        assert!(requests.permits_stream());
        assert_eq!(worker.next(requests.snapshot()), Action::Idle);
    }

    #[test]
    fn rapid_resume_then_pause_never_starts_an_idle_transport() {
        let requests = Requests::new(); let mut worker = Reconciler::new(); let mut transport = Transport::default();
        requests.request(RESUMED); requests.request(PAUSED);
        let action = worker.next(requests.snapshot());
        transport.apply(&mut worker, action);
        assert!(!transport.connected);
        assert_eq!(transport.generation, 0);
        assert_eq!(worker.next(requests.snapshot()), Action::Idle);
    }

    #[test]
    fn shutdown_is_terminal_even_with_pending_pause_and_later_resume() {
        let requests = Requests::new(); let worker = Reconciler::new();
        requests.request(RESUMED); requests.request(PAUSED); requests.request(SHUTDOWN);
        requests.request(RESUMED); requests.request(PAUSED); requests.request(RESUMED);
        assert_eq!(requests.snapshot().desired, SHUTDOWN);
        assert!(!requests.permits_stream());
        assert_eq!(worker.next(requests.snapshot()), Action::Stop);
    }

    #[test]
    fn pause_arriving_during_a_blocking_pause_is_not_acknowledged_early() {
        let requests = Requests::new(); let mut worker = Reconciler::new();
        requests.request(PAUSED);
        let first_pause = worker.next(requests.snapshot());
        requests.request(RESUMED); requests.request(PAUSED); requests.request(RESUMED);
        worker.completed(first_pause); // First operation returns after newer requests.
        if let Action::Pause { epoch } = first_pause { requests.pause_completed(epoch); }
        assert!(!requests.permits_stream(), "old completion cannot acknowledge a newer pause");
        let second_pause = worker.next(requests.snapshot());
        assert!(matches!(second_pause, Action::Pause { .. }));
        assert_ne!(first_pause, second_pause);
        worker.completed(second_pause);
        assert_eq!(worker.next(requests.snapshot()), Action::Resume);
    }
}
