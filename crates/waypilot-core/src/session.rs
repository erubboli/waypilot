use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, time::Instant};

use crate::annotations::{Annotation, GuidancePlan};
use crate::policy::{CloudConsentGate, ShieldVerdict};

/// Operating mode distinguishing visual guidance from supervised input (v0.5+).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OperatingMode {
    #[default]
    GuidanceOnly,
    SupervisedInteraction,
}

/// Visible lifecycle state shown in the floating Waypilot pill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    #[default]
    Idle,
    Sharing,
    Thinking,
    Guiding,
    Paused,
    ShieldPaused {
        reason: String,
    },
    Stopped,
}

impl SessionPhase {
    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::Sharing => "SHARING",
            Self::Thinking => "THINKING",
            Self::Guiding => "GUIDING",
            Self::Paused => "PAUSED",
            Self::ShieldPaused { .. } => "SHIELD PAUSED",
            Self::Stopped => "STOPPED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyDecision {
    Blocked,
    Allowed,
    Revoked,
}

/// Only static phase labels, monotonic time and counters, never observed text.
#[derive(Debug, Clone, Copy)]
pub struct SessionEvent {
    pub at: Instant,
    pub generation: u64,
    pub from: &'static str,
    pub to: &'static str,
    pub policy: Option<PolicyDecision>,
}

/// Deterministic session state machine enforcing human stop and shield invariants.
#[derive(Debug, Clone, Default)]
pub struct SessionCoordinator {
    pub phase: SessionPhase,
    pub mode: OperatingMode,
    pub active_plan: Option<GuidancePlan>,
    pub current_step_idx: usize,
    pub loaded_screenshot_path: Option<String>,
    pub cloud_consent: CloudConsentGate,
    generation_counter: u64,
    events: VecDeque<SessionEvent>,
}

impl SessionCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Monotonically increasing generation token; increments on every emergency stop
    /// so stale in-flight inference responses are deterministically discarded.
    pub fn generation(&self) -> u64 {
        self.generation_counter
    }

    pub fn events(&self) -> &VecDeque<SessionEvent> {
        &self.events
    }

    fn transition(&mut self, next: SessionPhase, policy: Option<PolicyDecision>) {
        if self.events.len() == 200 {
            self.events.pop_front();
        }
        use crate::diagnostics::{Code, Event, emit};
        let phase = |p: &SessionPhase| match p {
            SessionPhase::Idle => Code::Idle,
            SessionPhase::Sharing => Code::Sharing,
            SessionPhase::Thinking => Code::Thinking,
            SessionPhase::Guiding => Code::Guiding,
            SessionPhase::Paused => Code::Paused,
            SessionPhase::ShieldPaused { .. } => Code::ShieldPaused,
            SessionPhase::Stopped => Code::Stopped,
        };
        emit(Event::Transition {
            generation: self.generation_counter,
            from: phase(&self.phase),
            to: phase(&next),
            policy: policy.map(|p| match p {
                PolicyDecision::Allowed => Code::Allowed,
                PolicyDecision::Blocked => Code::Blocked,
                PolicyDecision::Revoked => Code::Revoked,
            }),
        });
        self.events.push_back(SessionEvent {
            at: Instant::now(),
            generation: self.generation_counter,
            from: self.phase.badge_label(),
            to: next.badge_label(),
            policy,
        });
        self.phase = next;
    }

    pub fn pause(&mut self) -> bool {
        if self.phase != SessionPhase::Guiding {
            return false;
        }
        self.generation_counter += 1;
        self.transition(SessionPhase::Paused, None);
        true
    }

    pub fn resume(&mut self) -> bool {
        if self.phase != SessionPhase::Paused || self.active_plan.is_none() {
            return false;
        }
        self.transition(SessionPhase::Guiding, None);
        true
    }

    pub fn start_sharing(&mut self) {
        self.generation_counter += 1;
        self.transition(SessionPhase::Sharing, None);
    }

    pub fn end_sharing(&mut self) {
        if self.phase == SessionPhase::Sharing {
            self.generation_counter += 1;
            self.transition(SessionPhase::Idle, Some(PolicyDecision::Revoked));
        }
    }

    pub fn begin_thinking(&mut self) -> u64 {
        self.generation_counter += 1;
        self.transition(SessionPhase::Thinking, None);
        self.generation_counter
    }

    /// Applies a completed guidance plan only if `request_generation` matches
    /// the current session generation (preventing post-stop zombie updates).
    pub fn apply_plan(&mut self, request_generation: u64, plan: GuidancePlan) -> bool {
        if request_generation != self.generation_counter || self.phase != SessionPhase::Thinking {
            return false;
        }
        self.current_step_idx = 0;
        self.active_plan = Some(plan);
        self.transition(SessionPhase::Guiding, None);
        true
    }

    pub fn apply_shield(&mut self, verdict: ShieldVerdict) {
        match verdict {
            ShieldVerdict::Paused { reason } => {
                if !matches!(self.phase, SessionPhase::ShieldPaused { .. }) {
                    self.generation_counter += 1;
                    self.active_plan = None;
                    self.current_step_idx = 0;
                    self.transition(
                        SessionPhase::ShieldPaused { reason },
                        Some(PolicyDecision::Blocked),
                    );
                } else {
                    self.phase = SessionPhase::ShieldPaused { reason };
                }
            }
            ShieldVerdict::Allowed => {
                if matches!(self.phase, SessionPhase::ShieldPaused { .. }) {
                    self.transition(SessionPhase::Idle, Some(PolicyDecision::Allowed));
                }
            }
        }
    }

    pub fn current_annotations(&self) -> &[Annotation] {
        if self.phase != SessionPhase::Guiding {
            return &[];
        }
        self.active_plan
            .as_ref()
            .and_then(|plan| plan.steps.get(self.current_step_idx))
            .map(|step| step.annotations.as_slice())
            .unwrap_or(&[])
    }

    pub fn next_step(&mut self) -> bool {
        if self.phase == SessionPhase::Guiding
            && let Some(plan) = &self.active_plan
            && self.current_step_idx + 1 < plan.steps.len()
        {
            self.current_step_idx += 1;
            return true;
        }
        false
    }

    pub fn prev_step(&mut self) -> bool {
        if self.phase == SessionPhase::Guiding && self.current_step_idx > 0 {
            self.current_step_idx -= 1;
            return true;
        }
        false
    }

    pub fn clear_annotations(&mut self) {
        self.active_plan = None;
        self.current_step_idx = 0;
        if matches!(self.phase, SessionPhase::Thinking) {
            self.generation_counter += 1;
        }
        if matches!(
            self.phase,
            SessionPhase::Guiding | SessionPhase::Thinking | SessionPhase::Paused
        ) {
            self.transition(SessionPhase::Idle, None);
        }
    }

    /// Hardware-fast Emergency Stop: invalidates in-flight generations, clears all
    /// overlays, drops cloud session consent, and resets interaction mode to GuidanceOnly.
    pub fn emergency_stop(&mut self) {
        self.generation_counter += 1;
        self.active_plan = None;
        self.current_step_idx = 0;
        self.mode = OperatingMode::GuidanceOnly;
        self.cloud_consent.revoke();
        self.transition(SessionPhase::Stopped, Some(PolicyDecision::Revoked));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::synthetic_guidance_plan;

    #[test]
    fn pause_preserves_step_without_publishing_annotations() {
        let mut s = SessionCoordinator::new();
        let generation = s.begin_thinking();
        let plan = synthetic_guidance_plan("", (800., 600.));
        assert!(s.apply_plan(generation, plan.clone()));
        assert!(s.next_step());
        assert!(s.pause());
        assert!(!s.next_step() && !s.prev_step());
        assert!(!s.apply_plan(generation, plan));
        s.apply_shield(ShieldVerdict::Allowed);
        assert!(s.current_annotations().is_empty());
        assert!(s.resume());
        assert_eq!(s.current_step_idx, 1);
        assert!(!s.current_annotations().is_empty());
        s.emergency_stop();
        assert!(!s.resume());
    }

    #[test]
    fn events_are_bounded_and_do_not_store_shield_text() {
        let mut s = SessionCoordinator::new();
        for _ in 0..205 {
            s.emergency_stop();
        }
        s.apply_shield(ShieldVerdict::Paused {
            reason: "private label".into(),
        });
        assert_eq!(s.events().len(), 200);
        assert_eq!(s.events().front().unwrap().generation, 7);
        assert!(!format!("{:?}", s.events()).contains("private label"));
        assert_eq!(
            s.events().back().unwrap().policy,
            Some(PolicyDecision::Blocked)
        );
    }

    #[test]
    fn shield_invalidates_requests_even_after_it_lifts() {
        let mut session = SessionCoordinator::new();
        let request = session.begin_thinking();
        session.apply_shield(ShieldVerdict::Paused {
            reason: "test".into(),
        });
        let plan = synthetic_guidance_plan("", (800., 600.));
        assert!(!session.apply_plan(request, plan.clone()));
        session.apply_shield(ShieldVerdict::Allowed);
        assert!(!session.apply_plan(request, plan));
    }
}
