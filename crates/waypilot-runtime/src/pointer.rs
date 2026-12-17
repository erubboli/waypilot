//! Virtual input is a separate local region workflow. A portal, imported PNG,
//! semantic proposal or model response is never authority to move the pointer.
pub(super) mod ribbon;
mod visual;
use super::{Cancellation, Completion, LocalLookup, LocalRequest, Runtime, SessionPhase, controls};
use std::time::Duration;
use waypilot_core::diagnostics::{Code, Event, emit};
use waypilot_core::{
    annotations::{Annotation, GuidancePlan, GuidanceStep},
    context::{DesktopContext, LogicalRect},
    snapshot::Proposal,
};
use waypilot_grounding::inspect_region_ocr_cancellable;
pub use waypilot_hyprland::pointer::Gesture;
use waypilot_hyprland::pointer::{self, Error};

// In compact layouts the Zoom group can collapse into an unreviewed menu.
// A positively identified pair of controls takes precedence over the hint.
fn narrow_ribbon(width: f64, proof: Option<ribbon::Ribbon>) -> Option<&'static str> {
    (width<1100. && !proof.is_some_and(|p|p.zoom_visible())).then_some("Make Wordcraft wider or maximize it, then press Review again. The narrow ribbon can hide Zoom In in a menu.")
}

#[derive(PartialEq)]
pub struct PointerReview {
    zoom_target: Option<u16>,
    task_only: bool,
    ribbon: Option<ribbon::Ribbon>,
    target: LocalLookup,
    bounds: LogicalRect,
    generation: u64,
}
impl PointerReview {
    pub fn description(&self) -> String {
        let win = &self.target.window;
        if self.task_only {
            return format!(
                "{} · {} · {}\nLocal region OCR includes overlaps.",
                win.app_id, win.title, win.address
            );
        }
        format!(
            "{} · {} · {}\nMove the pointer to “{}” and act once. Local region OCR includes overlaps.",
            win.app_id, win.title, win.address, self.target.label
        )
    }
    pub fn task_only(&self) -> bool {
        self.task_only
    }
    pub fn zoom_target(&self) -> Option<u16> {
        self.zoom_target
    }
    pub fn can_click(&self) -> bool {
        !self.task_only
            && (self.ribbon.is_some()
                || controls::allowed_control(&self.target.label, &Proposal::Press))
    }
    pub fn is_view_tab(&self) -> bool {
        self.ribbon.is_some() && self.target.label.eq_ignore_ascii_case("View")
    }
    pub fn zoom_start(&self) -> Option<u16> {
        if !self.is_view_tab() || self.zoom_blocker().is_some() {
            return None;
        }
        self.ribbon?.start(self.zoom_target?)
    }
    fn zoom_blocker(&self) -> Option<(Code, &'static str)> {
        let goal = self.zoom_target?;
        let Some(proof) = self.ribbon else {
            return Some((
                Code::UnverifiedControl,
                "Could not verify View beside other ribbon tabs. Maximize Wordcraft and review again.",
            ));
        };
        if proof.start(goal).is_none() {
            return Some(proof.zoom_blocker(goal));
        }
        narrow_ribbon(self.target.window.bounds.width, Some(proof))
            .map(|reason| (Code::NarrowWindow, reason))
    }
    fn zoom(
        self,
        cancel: &Cancellation,
        progress: std::sync::mpsc::SyncSender<String>,
    ) -> Completion {
        let initial = self.ribbon.ok_or(Error::Changed)?;
        let goal = self.zoom_target.ok_or(Error::Changed)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(25);
        let area = self.target.window.bounds;
        let evidence = [
            // Check the actual ribbon search band, not the unrelated title
            // bar or the desktop panel above the first row of tabs.
            waypilot_grounding::wordcraft_ribbon_bounds(area),
            LogicalRect::new(
                area.x + area.width - 110.,
                area.y + area.height - 36.,
                110.,
                36.,
            ),
        ];
        let mut previous = None;
        let mut sent = 0;
        let mut failure = None;
        let mut last_step = None;
        let done = ribbon::run(initial, goal, |before, step| {
            last_step = Some(step);
            emit(Event::Action {
                action: if step == ribbon::Step::View {
                    Code::View
                } else {
                    Code::Increase
                },
                state: Code::Started,
            });
            let bounds = before.bounds(step)?;
            let current = before.start(goal)?;
            let message = match step {
                ribbon::Step::View => {
                    format!("Opening View · current zoom {current}% · goal {goal}%")
                }
                ribbon::Step::Increase => {
                    format!("Zoom In · {current}% → {}% · goal {goal}%", current + 10)
                }
            };
            let _ = progress.try_send(message);
            let mut next = None;
            let result = pointer::dispatch(
                &self.target.window,
                &self.target.monitor,
                bounds,
                Gesture::Click,
                cancel,
                Some(pointer::TaskStep {
                    previous,
                    deadline,
                    evidence,
                }),
                |hud, after| {
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    let snapshot = waypilot_grounding::inspect_wordcraft_chrome(
                        &self.target.window,
                        &self.target.monitor,
                        hud,
                        cancel,
                    )
                    .ok()?;
                    let current = ribbon::observe_locked(&self.target, &snapshot, Some(before))?;
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    if after {
                        next = Some(current);
                        Some(true)
                    } else {
                        Some(before.unchanged(current))
                    }
                },
            );
            match result {
                Ok(Some(true)) => {}
                Err(err) => {
                    failure = Some(err);
                    return None;
                }
                _ => return None,
            }
            sent += 1;
            previous = Some(bounds);
            next
        });
        cancel.check()?;
        emit(Event::Action {
            action: Code::Zoom,
            state: if done {
                Code::Verified
            } else {
                Code::Unverified
            },
        });
        let summary = if done {
            format!("Wordcraft · verified {goal}% zoom after {sent} clicks")
        } else if let Some(err) = failure {
            format!("Wordcraft stopped · {err}")
        } else if last_step == Some(ribbon::Step::View) {
            "Stopped after View. Could not verify Zoom In and Zoom Out. Maximize Wordcraft, check the percentage and locate View again.".into()
        } else {
            "Stopped after Zoom In. Could not verify the expected 10-point change. Check the zoom percentage; no retry.".into()
        };
        Ok(GuidancePlan {
            summary,
            provider_label: "local/wordcraft".into(),
            steps: vec![],
        })
    }
    pub fn bounds(&self) -> LogicalRect {
        self.bounds
    }
    fn read(&self, cancel: &Cancellation, hud: Option<LogicalRect>) -> Option<bool> {
        let snapshot =
            inspect_region_ocr_cancellable(&self.target.window, &self.target.monitor, hud, cancel)
                .ok()?;
        if let Some(ribbon) = self.ribbon {
            return Some(
                ribbon::observe(&self.target, &snapshot)
                    .is_some_and(|now| same_label_bounds(ribbon.tab, now.tab)),
            );
        }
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
            None,
            |hud, _| self.read(cancel, hud),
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
        let request = LocalRequest::parse(query);
        let label = request.label(&live.app_id).ok()?;
        if !(2..=48).contains(&label.chars().count())
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || " -_".contains(c))
        {
            return None;
        }
        let target = LocalLookup::for_pointer(context, label)?;
        let (window, monitor) = live.pointer_scope.as_ref()?;
        if &target.window != window || &target.monitor != monitor {
            return None;
        }
        let bounds = unique_bounds(self.state.active_plan.as_ref()?, label)?;
        Some(PointerReview {
            zoom_target: request.zoom_target(),
            task_only: matches!(request, LocalRequest::ZoomTo(_)),
            ribbon: live
                .ribbon
                .get()
                .copied()
                .filter(|r| same_label_bounds(r.tab, bounds)),
            target,
            bounds,
            generation: self.state.generation(),
        })
    }
    /// Explain a blocked Wordcraft task without issuing a ticket. Only a
    /// current local View lookup can surface this message, never a model turn.
    pub fn zoom_blocker(
        &self,
        context: &DesktopContext,
        query: &str,
    ) -> Option<(Code, &'static str)> {
        let live = self.live_target.as_ref()?;
        let (window, _) = live.pointer_scope.as_ref()?;
        let plan = self.state.active_plan.as_ref()?;
        LocalRequest::parse(query).zoom_target()?;
        if self.state.phase != SessionPhase::Guiding
            || live.query != query
            || !waypilot_grounding::is_wordcraft(&window.app_id)
            || plan.provider_label != "local/tesseract-tiled-ocr"
        {
            return None;
        }
        if context.monitors.len() != 1 {
            return Some((Code::Monitor, "Local pointer requires one active monitor."));
        }
        if context.active_window.as_ref() != Some(window) {
            return Some((
                Code::Focus,
                "Focus the same Wordcraft window and locate View again.",
            ));
        }
        if live.started.elapsed() > Duration::from_secs(30) {
            return Some((
                Code::Expired,
                "The 30-second review expired. Locate View again.",
            ));
        }
        if live.ribbon.get().is_none()
            && let Some(hint) = narrow_ribbon(window.bounds.width, None)
        {
            return Some((Code::NarrowWindow, hint));
        }
        if unique_bounds(plan, "View").is_none() {
            return Some((
                Code::MissingTarget,
                "Need one clear View label. Uncover the ribbon and locate View again.",
            ));
        }
        let Some(review) = self.pointer_review(context, query) else {
            return Some((
                Code::Identity,
                "Cannot verify the focused Wordcraft window and monitor. Locate View again.",
            ));
        };
        review.zoom_blocker()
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
        let action = match gesture {
            Gesture::Click => Code::Click,
            Gesture::Up => Code::WheelUp,
            Gesture::Down => Code::WheelDown,
        };
        if review.task_only()
            || self.pointer_review(context, query).as_ref() != Some(&review)
            || (gesture == Gesture::Click && !review.can_click())
        {
            emit(Event::Review {
                action,
                state: Code::Rejected,
            });
            return Err(Error::Changed);
        }
        emit(Event::Review {
            action,
            state: Code::Approved,
        });
        self.start_pointer(move |cancel| review.perform(gesture, cancel))
    }
    pub fn approve_wordcraft_zoom(
        &mut self,
        review: PointerReview,
        context: &DesktopContext,
        query: &str,
    ) -> Result<(), Error> {
        if review.zoom_start().is_none()
            || self.pointer_review(context, query).as_ref() != Some(&review)
        {
            emit(Event::Review {
                action: Code::Zoom,
                state: Code::Rejected,
            });
            return Err(Error::Changed);
        }
        emit(Event::Review {
            action: Code::Zoom,
            state: Code::Approved,
        });
        let (tx, rx) = std::sync::mpsc::sync_channel(6);
        self.start_pointer(move |cancel| review.zoom(cancel, tx))?;
        self.pending.as_mut().ok_or(Error::Changed)?.progress = Some(rx);
        Ok(())
    }
    pub fn take_pointer_progress(&self) -> Option<String> {
        self.pending.as_ref()?.progress.as_ref()?.try_iter().last()
    }
    fn start_pointer(
        &mut self,
        job: impl FnOnce(&Cancellation) -> Completion + Send + 'static,
    ) -> Result<(), Error> {
        let live = self.live_target.take();
        self.start(job);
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
        for xwayland in [false, true] {
            check_live_label(xwayland);
        }
    }
    fn check_live_label(xwayland: bool) {
        let mut context = synthetic_desktop_context();
        context.active_window.as_mut().unwrap().xwayland = xwayland;
        context.workspace_windows[0].xwayland = xwayland;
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
            ribbon: Default::default(),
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
        let mut duplicate = context.clone();
        let mut other = win.clone();
        other.address = "0x42".into();
        duplicate.workspace_windows.push(other);
        assert!(rt.pointer_review(&duplicate, "Preview").is_none());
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
