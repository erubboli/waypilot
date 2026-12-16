//! Per-walkthrough leases. Re-arming never grants permission for a new goal.
use super::{Runtime, SessionPhase};
use std::time::{Duration, Instant};
use waypilot_perception::pipewire::WindowSample;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Manual,
    Assisted,
    Continuous,
}

pub(super) struct Automation {
    mode: Mode,
    until: Instant,
    remaining: u8,
}
impl Automation {
    pub(super) fn new(mode: Mode) -> Self {
        Self {
            mode,
            until: Instant::now() + Duration::from_secs(300),
            remaining: 3,
        }
    }
    pub(super) fn reserve(&mut self, now: Instant) -> bool {
        if now >= self.until || self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }
    fn auto_deadline(&self, now: Instant) -> Option<Instant> {
        (self.mode == Mode::Continuous && self.remaining < 3 && now < self.until)
            .then_some(self.until)
    }
}
impl Runtime {
    pub fn mode(&self) -> Mode {
        self.automation
            .as_ref()
            .map_or(Mode::Manual, |run| run.mode)
    }
    pub fn remaining_turns(&self) -> u8 {
        self.automation.as_ref().map_or(0, |run| run.remaining)
    }
    pub fn enable_mode(&mut self, mode: Mode, sample: WindowSample) {
        if self.navigation.is_some()
            || mode == Mode::Manual
            || self.state.phase != SessionPhase::Guiding
            || self.walk.is_none()
            || self.baseline.is_none()
        {
            return;
        }
        self.stop_watching();
        self.automation = Some(Automation::new(mode));
        self.watch_once(sample);
    }
    pub fn end_mode(&mut self) {
        self.stop_watching();
        if self.automation.take().is_some()
            && let Some(pending) = self.pending.take()
        {
            let generation = pending.generation;
            drop(pending);
            if !self.recover(generation) {
                self.clear_annotations();
            }
        }
    }
    pub fn expire_mode(&mut self) -> bool {
        if self
            .automation
            .as_ref()
            .is_some_and(|run| Instant::now() >= run.until)
        {
            self.end_mode();
            true
        } else {
            false
        }
    }
    /// Only a changed-frame follow-up can carry the lease through start_turn.
    /// The frontend rechecks the current grant and shield before this handoff.
    pub fn approve_automatic(&mut self) -> bool {
        let Some(deadline) = self
            .automation
            .as_ref()
            .and_then(|run| run.auto_deadline(Instant::now()))
        else {
            return false;
        };
        self.pending
            .as_mut()
            .and_then(|p| p.approval.take())
            .is_some_and(|tx| tx.send(Some(deadline)).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiry_cancels_a_pending_worker_and_prevents_approval() {
        let mut rt = Runtime::default();
        let (tx, rx) = std::sync::mpsc::channel();
        rt.start(move |cancel| {
            tx.send(cancel.clone()).unwrap();
            Err(super::super::RuntimeError::WorkerExited)
        });
        let token = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let mut run = Automation::new(Mode::Continuous);
        run.until = Instant::now();
        rt.automation = Some(run);
        assert!(rt.expire_mode());
        assert!(token.check().is_err());
        assert_eq!(rt.mode(), Mode::Manual);
        assert!(!rt.approve_automatic());
        assert!(rt.poll().is_none());
    }
    #[test]
    fn only_continuous_can_send_and_only_three_times_before_expiry() {
        for mode in [Mode::Assisted, Mode::Continuous] {
            let mut run = Automation::new(mode);
            let now = Instant::now();
            assert!(run.auto_deadline(now).is_none());
            for _ in 0..3 {
                assert!(run.reserve(now));
                assert_eq!(run.auto_deadline(now).is_some(), mode == Mode::Continuous);
                assert!(run.auto_deadline(run.until).is_none());
            }
            assert!(!run.reserve(now));
        }
        let mut run = Automation::new(Mode::Continuous);
        assert!(!run.reserve(run.until));
    }
}
