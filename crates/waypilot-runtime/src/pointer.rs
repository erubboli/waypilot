//! Virtual input is a separate local region workflow. A portal, imported PNG,
//! semantic proposal or model response is never authority to move the pointer.
use super::{Cancellation, Completion, LocalLookup, Runtime, SessionPhase, controls};
use std::time::Duration;
use waypilot_core::{
    annotations::{Annotation, GuidancePlan, GuidanceStep},
    context::{DesktopContext, LogicalRect},
    snapshot::Proposal,
};
use waypilot_grounding::inspect_region_ocr_cancellable;
pub use waypilot_hyprland::pointer::Gesture;
use waypilot_hyprland::pointer::{self, Error};

#[derive(PartialEq)]
pub struct PointerReview {
    target: LocalLookup,
    bounds: LogicalRect,
    generation: u64,
}
impl PointerReview {
    pub fn description(&self) -> String {
        let win = &self.target.window;
        format!(
            "{} · {} · {}\nMove the pointer to “{}” and act once. Local region OCR includes overlaps.",
            win.app_id, win.title, win.address, self.target.label
        )
    }
    pub fn can_click(&self) -> bool {
        controls::allowed_control(&self.target.label, &Proposal::Press)
    }
    pub fn bounds(&self) -> LogicalRect {
        self.bounds
    }
    fn read(&self, cancel: &Cancellation, hud: Option<LogicalRect>) -> Option<bool> {
        let snapshot =
            inspect_region_ocr_cancellable(&self.target.window, &self.target.monitor, hud, cancel)
                .ok()?;
        let plan = waypilot_grounding::build_grounded_guidance(&self.target.label, &snapshot);
        Some(
            unique_bounds(&plan, &self.target.label)
                .is_some_and(|rect| same_label_bounds(rect, self.bounds)),
        )
    }
    fn perform(self, gesture: Gesture, cancel: &Cancellation) -> Completion {
        let result = pointer::dispatch(
            &self.target.window,
            &self.target.monitor,
            self.bounds,
            gesture,
            cancel,
            |hud| self.read(cancel, hud),
        )?;
        cancel.check()?;
        let note = match result {
            Some(false) => "The label is no longer in the same place. Check the result.",
            Some(true) => "The label is still visible. Check the result in the app.",
            None => "The result could not be verified. No retry was sent.",
        };
        Ok(GuidancePlan {
            summary: "One pointer gesture sent".into(),
            provider_label: "local/virtual-pointer".into(),
            steps: vec![GuidanceStep {
                index: 1,
                instruction: note.into(),
                rationale: "Locate again to request another action.".into(),
                snapshot_target: None,
                annotations: vec![],
            }],
        })
    }
}

fn same_label_bounds(a: LogicalRect, b: LogicalRect) -> bool {
    let (x, y) = a.center();
    let (u, v) = b.center();
    (x - u).hypot(y - v) <= 2.
        && (a.width - b.width).abs() <= 4.
        && (a.height - b.height).abs() <= 4.
        && a.contains(u, v)
}
fn unique_bounds(plan: &GuidancePlan, label: &str) -> Option<LogicalRect> {
    let [step] = plan.steps.as_slice() else {
        return None;
    };
    let [
        Annotation {
            label: actual,
            confidence,
            target_bounds,
            ..
        },
    ] = step.annotations.as_slice()
    else {
        return None;
    };
    (actual.trim().eq_ignore_ascii_case(label) && (0.85..=1.).contains(confidence))
        .then_some(*target_bounds)
}
impl Runtime {
    pub fn inspect_pointer_region(
        &mut self,
        query: String,
        window: waypilot_core::context::WindowInfo,
        monitor: waypilot_core::context::MonitorInfo,
        exclusion: Option<LogicalRect>,
    ) {
        self.inspect_region(query, window, monitor, exclusion, true);
    }
    pub fn pointer_review(&self, context: &DesktopContext, query: &str) -> Option<PointerReview> {
        let live = self.live_target.as_ref()?;
        if self.state.phase != SessionPhase::Guiding
            || self.pending.is_some()
            || self.walk.is_some()
            || self.state.loaded_screenshot_path.is_some()
            || context.monitors.len() != 1
            || query != live.query
            || live.started.elapsed() > Duration::from_secs(30)
        {
            return None;
        }
        let label = query.trim();
        if !(2..=48).contains(&label.chars().count())
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || " -_".contains(c))
        {
            return None;
        }
        let target = LocalLookup::new(context, label)?;
        let (window, monitor) = live.pointer_scope.as_ref()?;
        if &target.window != window || &target.monitor != monitor {
            return None;
        }
        let bounds = unique_bounds(self.state.active_plan.as_ref()?, label)?;
        Some(PointerReview {
            target,
            bounds,
            generation: self.state.generation(),
        })
    }
    pub fn pointer_pending(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.pointer)
    }
    pub fn approve_pointer(
        &mut self,
        review: PointerReview,
        context: &DesktopContext,
        query: &str,
        gesture: Gesture,
    ) -> Result<(), Error> {
        if self.pointer_review(context, query).as_ref() != Some(&review)
            || (gesture == Gesture::Click && !review.can_click())
        {
            return Err(Error::Changed);
        }
        let live = self.live_target.take();
        self.start(move |cancel| review.perform(gesture, cancel));
        if let Some(pending) = &mut self.pending {
            pending.pointer = true;
            self.state.mode = waypilot_core::session::OperatingMode::SupervisedInteraction;
            self.live_target = live;
            Ok(())
        } else {
            Err(Error::Changed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waypilot_core::{
        annotations::AnnotationKind,
        demo::{synthetic_desktop_context, synthetic_guidance_plan},
    };
    #[test]
    fn stopping_or_pausing_drops_pointer_permission_and_cancels_the_worker() {
        use waypilot_core::session::OperatingMode;
        for pause in [false, true] {
            let mut rt = Runtime::default();
            rt.start(|_| Err(super::super::RuntimeError::WorkerExited));
            let p = rt.pending.as_mut().unwrap();
            p.pointer = true;
            let token = p.cancel.clone();
            rt.state.mode = OperatingMode::SupervisedInteraction;
            rt.end_navigation();
            assert_eq!(rt.state.mode, OperatingMode::SupervisedInteraction);
            if pause {
                assert!(rt.pause());
            } else {
                rt.emergency_stop();
            }
            assert_eq!(rt.state.mode, OperatingMode::GuidanceOnly);
            assert!(token.check().is_err());
            assert!(rt.poll().is_none());
        }
    }
    #[test]
    fn only_an_unambiguous_current_live_label_is_eligible() {
        let mut context = synthetic_desktop_context();
        context.demo_mode = false;
        let win = context.active_window.as_ref().unwrap();
        let mut rt = Runtime::default();
        let mut plan = synthetic_guidance_plan("", (800., 600.));
        plan.steps.truncate(1);
        let rect = LogicalRect::new(50., 60., 100., 25.);
        plan.steps[0].annotations = vec![Annotation {
            id: "hit".into(),
            label: "Preview".into(),
            target_bounds: rect,
            confidence: 0.95,
            kind: AnnotationKind::Ring,
        }];
        rt.show_demo(plan.clone());
        assert!(rt.pointer_review(&context, "Preview").is_none());
        rt.live_target = Some(super::super::LiveTarget {
            pointer_scope: None,
            address: win.address.clone(),
            pid: win.pid,
            app_id: win.app_id.clone(),
            query: "Preview".into(),
            started: std::time::Instant::now(),
        });
        assert!(rt.pointer_review(&context, "Preview").is_none());
        rt.live_target.as_mut().unwrap().pointer_scope =
            Some((win.clone(), context.monitors[0].clone()));
        let ticket = rt.pointer_review(&context, "Preview").unwrap();
        let mut changed = context.clone();
        changed.monitors[0].scale = 1.25;
        assert!(rt.pointer_review(&changed, "Preview").is_none());
        assert!(ticket.can_click());
        assert!(rt.pointer_review(&context, "Settings").is_none());
        assert!(!same_label_bounds(
            rect,
            LogicalRect::new(55., 60., 100., 25.)
        ));
        plan.steps.push(plan.steps[0].clone());
        assert!(unique_bounds(&plan, "Preview").is_none());
        rt.sharing_started();
        assert!(
            rt.approve_pointer(ticket, &context, "Preview", Gesture::Click)
                .is_err()
        );
        assert!(!rt.pointer_pending());
    }
}
