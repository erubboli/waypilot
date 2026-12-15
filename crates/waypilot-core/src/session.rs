use serde::{Deserialize, Serialize};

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
            Self::ShieldPaused { .. } => "SHIELD PAUSED",
            Self::Stopped => "STOPPED",
        }
    }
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

    pub fn start_sharing(&mut self) {
        self.generation_counter += 1;
        self.phase = SessionPhase::Sharing;
    }

    pub fn begin_thinking(&mut self) -> u64 {
        self.generation_counter += 1;
        self.phase = SessionPhase::Thinking;
        self.generation_counter
    }

    /// Applies a completed guidance plan only if `request_generation` matches
    /// the current session generation (preventing post-stop zombie updates).
    pub fn apply_plan(&mut self, request_generation: u64, plan: GuidancePlan) -> bool {
        if request_generation != self.generation_counter
            || matches!(
                self.phase,
                SessionPhase::Stopped | SessionPhase::ShieldPaused { .. }
            )
        {
            return false;
        }
        self.current_step_idx = 0;
        self.active_plan = Some(plan);
        self.phase = SessionPhase::Guiding;
        true
    }

    pub fn apply_shield(&mut self, verdict: ShieldVerdict) {
        match verdict {
            ShieldVerdict::Paused { reason } => {
                if !matches!(self.phase, SessionPhase::ShieldPaused { .. }) {
                    self.generation_counter += 1;
                    self.active_plan = None;
                    self.current_step_idx = 0;
                }
                self.phase = SessionPhase::ShieldPaused { reason };
            }
            ShieldVerdict::Allowed => {
                if matches!(self.phase, SessionPhase::ShieldPaused { .. }) {
                    self.phase = SessionPhase::Idle;
                }
            }
        }
    }

    pub fn current_annotations(&self) -> &[Annotation] {
        if matches!(
            self.phase,
            SessionPhase::Stopped | SessionPhase::ShieldPaused { .. }
        ) {
            return &[];
        }
        self.active_plan
            .as_ref()
            .and_then(|plan| plan.steps.get(self.current_step_idx))
            .map(|step| step.annotations.as_slice())
            .unwrap_or(&[])
    }

    pub fn next_step(&mut self) -> bool {
        if let Some(plan) = &self.active_plan
            && self.current_step_idx + 1 < plan.steps.len()
        {
            self.current_step_idx += 1;
            return true;
        }
        false
    }

    pub fn prev_step(&mut self) -> bool {
        if self.current_step_idx > 0 {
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
        if matches!(self.phase, SessionPhase::Guiding | SessionPhase::Thinking) {
            self.phase = SessionPhase::Idle;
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
        self.phase = SessionPhase::Stopped;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::synthetic_guidance_plan;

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
