//! Text-only working memory for one goal, provider and portal grant.
use super::{Runtime, SessionPhase};
use waypilot_core::annotations::{GuidancePlan, GuidanceStep};
use waypilot_providers::{Attempt, Feedback};

const LIMIT: usize = 3;

pub enum Prompt {
    New(String),
    Follow(Feedback),
    Retake,
}

#[derive(Clone)]
pub(super) struct Walkthrough {
    pub goal: String,
    pub history: Vec<Attempt>,
    provider: String,
}

impl Runtime {
    pub fn goal(&self) -> Option<&str> {
        self.walk.as_ref().map(|walk| walk.goal.as_str())
    }

    pub fn recent(&self) -> &[Attempt] {
        self.walk.as_ref().map_or(&[], |walk| &walk.history)
    }

    pub(super) fn prepare(&self, prompt: Prompt, provider: String) -> Option<Walkthrough> {
        match prompt {
            Prompt::New(goal) => Some(Walkthrough {
                goal,
                provider,
                history: vec![],
            }),
            Prompt::Retake => {
                let walk = self.walk.as_ref()?;
                (self.awaiting_approval() && walk.provider == provider).then(|| walk.clone())
            }
            Prompt::Follow(feedback) => {
                let mut walk = self.walk.clone()?;
                if self.state.phase != SessionPhase::Guiding || walk.provider != provider {
                    return None;
                }
                let step = self
                    .state
                    .active_plan
                    .as_ref()?
                    .steps
                    .get(self.state.current_step_idx)?;
                if walk.history.len() == LIMIT {
                    walk.history.remove(0);
                }
                walk.history.push(Attempt {
                    instruction: step.instruction.clone(),
                    feedback,
                });
                Some(walk)
            }
        }
    }

    /// A dialog closing does not necessarily revoke the portal grant. Drop all
    /// visual evidence immediately. The stream refuses reads until fresh video
    /// arrives, and actual revocation still erases the entire walkthrough.
    pub fn recheck_shared(&mut self) {
        self.end_navigation();
        self.automation = None;
        self.stop_watching();
        // A pop-up can close while the next preview is being prepared. Revoke
        // the pending frame and approval, but leave a text-only step to retry.
        if self.state.phase == SessionPhase::Thinking && self.pending.is_some() {
            self.pending = None;
            if self.recover(self.state.generation()) {
                return;
            }
        }
        if self.walk.is_some()
            && matches!(
                self.state.phase,
                SessionPhase::Guiding | SessionPhase::Paused
            )
            && let Some(plan) = self.state.active_plan.as_mut()
        {
            for step in &mut plan.steps {
                step.snapshot_target = None;
                step.annotations.clear();
                step.rationale = "Previous observation · use Continue to recheck".into();
            }
        } else {
            self.sharing_started();
        }
    }

    /// Failed requests must never re-publish the previous screenshot or reticle.
    pub(super) fn recover(&mut self, generation: u64) -> bool {
        let Some(walk) = self.walk.as_mut() else {
            return false;
        };
        let Some(last) = walk.history.pop() else {
            return false;
        };
        self.state.apply_plan(
            generation,
            GuidancePlan {
                summary: "Previous instruction · refresh to retry".into(),
                provider_label: walk.provider.clone(),
                steps: vec![GuidanceStep {
                    index: 1,
                    instruction: last.instruction,
                    rationale: "No fresh observation".into(),
                    annotations: vec![],
                    snapshot_target: None,
                }],
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waypilot_core::{demo::synthetic_guidance_plan, policy::ShieldVerdict};
    fn ready() -> Runtime {
        let mut rt = Runtime::default();
        rt.show_demo(synthetic_guidance_plan("", (800., 600.)));
        rt.walk = rt.prepare(Prompt::New("Save a copy".into()), "codex".into());
        rt
    }
    #[test]
    fn navigation_is_one_shot_and_excludes_automatic_mode() {
        let mut rt = ready();
        rt.automation = Some(super::super::Automation::new(
            super::super::Mode::Continuous,
        ));
        let token = super::super::Cancellation::default();
        assert!(!rt.begin_navigation(token.clone()));
        rt.end_mode();
        assert!(rt.begin_navigation(token.clone()));
        assert!(!rt.begin_navigation(token.clone()));
        rt.emergency_stop();
        assert!(token.check().is_err());
        assert_eq!(
            rt.state.mode,
            waypilot_core::session::OperatingMode::GuidanceOnly
        );
        assert!(!rt.begin_navigation(Default::default()));
    }

    #[test]
    fn follows_the_displayed_step_and_bounds_memory() {
        let mut rt = ready();
        assert!(rt.next_step());
        let step = rt.state.active_plan.as_ref().unwrap().steps[1]
            .instruction
            .clone();
        for _ in 0..6 {
            rt.walk = rt.prepare(Prompt::Follow(Feedback::Stuck), "codex".into());
        }
        assert_eq!(rt.recent().len(), LIMIT);
        assert_eq!(rt.recent()[0].instruction, step);
        assert_eq!(rt.goal(), Some("Save a copy"));
        assert!(
            rt.prepare(Prompt::Follow(Feedback::Continue), "other".into())
                .is_none()
        );
        assert!(
            rt.prepare(Prompt::New("Another".into()), "codex".into())
                .unwrap()
                .history
                .is_empty()
        );
        assert!(rt.pause());
        assert!(
            rt.prepare(Prompt::Follow(Feedback::Continue), "codex".into())
                .is_none()
        );
    }
    #[test]
    fn every_revocation_path_forgets_the_goal() {
        for reset in [
            Runtime::sharing_ended,
            Runtime::sharing_started,
            Runtime::emergency_stop,
            Runtime::clear_annotations,
        ] {
            let mut rt = ready();
            reset(&mut rt);
            assert!(rt.goal().is_none());
        }
        let mut rt = ready();
        rt.apply_shield(ShieldVerdict::Paused {
            reason: "test".into(),
        });
        assert!(rt.goal().is_none());
    }
    #[test]
    fn dialog_close_discards_visuals_but_not_the_goal_until_revocation() {
        let mut rt = ready();
        rt.recheck_shared();
        assert!(rt.state.current_annotations().is_empty());
        assert_eq!(rt.goal(), Some("Save a copy"));
        assert!(
            rt.prepare(Prompt::Follow(Feedback::Continue), "codex".into())
                .is_some()
        );
        rt.sharing_ended();
        assert!(rt.goal().is_none());
        assert!(rt.state.active_plan.is_none());
    }

    #[test]
    fn popup_closing_mid_capture_cancels_the_frame_not_the_followup_goal() {
        let mut rt = ready();
        let walk = rt.prepare(Prompt::Follow(Feedback::Continue), "codex".into());
        rt.start(|_| Err(super::super::RuntimeError::WorkerExited));
        rt.walk = walk;
        let cancel = rt.pending.as_ref().unwrap().cancel.clone();
        rt.recheck_shared();
        assert!(cancel.check().is_err());
        assert!(rt.poll().is_none());
        assert_eq!(rt.goal(), Some("Save a copy"));
        assert!(rt.recent().is_empty());
        assert_eq!(rt.state.phase, SessionPhase::Guiding);
    }
    #[test]
    fn failed_turn_retries_from_text_only() {
        let mut rt = ready();
        let walk = rt.prepare(Prompt::Follow(Feedback::Continue), "codex".into());
        let generation = rt.begin().unwrap();
        rt.walk = walk;
        assert!(rt.recover(generation));
        assert_eq!(rt.goal(), Some("Save a copy"));
        assert!(rt.recent().is_empty());
        assert!(rt.state.current_annotations().is_empty());
        assert!(
            rt.state.active_plan.as_ref().unwrap().steps[0]
                .snapshot_target
                .is_none()
        );
    }
}
