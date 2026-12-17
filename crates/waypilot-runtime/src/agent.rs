//! A provider can suggest desired states, never supply an executable ticket.
//! Resolve the entire scope against the named foreground app before approval.
use super::{LocalLookup, Mode, PointerReview, Runtime, controls};
use controls::{Observation, Outcome};
use std::time::{Duration, Instant};
use waypilot_core::context::LogicalRect;
use waypilot_core::diagnostics::{Code, Event, emit};
use waypilot_core::{
    annotations::{Annotation, AnnotationKind},
    context::DesktopContext,
    session::SessionPhase,
    snapshot::Proposal,
    worker::Cancellation,
};

#[cfg(test)]
mod tests;

const LIMIT: usize = 3;

// This only names an optional checkbox. Text matching never grants permission.
pub(super) fn named_control<'a>(
    goal: &str,
    labels: impl Iterator<Item = &'a str>,
) -> Option<String> {
    let words = goal
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let mut matches = labels.filter(|label| {
        controls::allowed_control(label, &Proposal::Press)
            && label
                .split_whitespace()
                .all(|word| words.iter().any(|w| word.eq_ignore_ascii_case(w)))
    });
    let single = matches.next()?;
    matches.next().is_none().then(|| single.to_string())
}

#[derive(Clone, PartialEq)]
pub struct ClickScope {
    generation: u64,
    goal: String,
    target: LocalLookup,
}
impl ClickScope {
    pub fn target(&self) -> &LocalLookup {
        &self.target
    }
    pub fn matches(&self, task: &Task) -> bool {
        task.visual()
            && task.generation == self.generation
            && task.goal == self.goal
            && self.target == task.target
    }
}
impl Runtime {
    pub fn preview_click(&self, ctx: &DesktopContext, goal: &str) -> Option<ClickScope> {
        if !self.awaiting_approval()
            || self.goal() != Some(goal)
            || self.mode() != Mode::Manual
            || ctx.monitors.len() != 1
        {
            return None;
        }
        let label = self
            .pending
            .as_ref()?
            .preview_info
            .as_ref()?
            .click_label
            .as_ref()?;
        let target = LocalLookup::for_pointer(ctx, label)?;
        if !displayable(&target.window.app_id, 96) || !displayable(&target.window.title, 160) {
            return None;
        }
        Some(ClickScope {
            generation: self.state.generation(),
            goal: goal.into(),
            target,
        })
    }
}
#[derive(Clone, PartialEq)]
pub struct Task {
    generation: u64,
    step: usize,
    goal: String,
    target: LocalLookup,
    changes: Vec<(String, Proposal)>,
}

impl Runtime {
    pub fn visual_attempted(&self) -> bool {
        self.visual_attempt == Some(self.state.generation())
    }
    pub fn suggested_task(&self, ctx: &DesktopContext, goal: &str) -> Option<Task> {
        if self.mode() != Mode::Manual
            || self.watching()
            || self.goal() != Some(goal)
            || self.state.phase != SessionPhase::Guiding
        {
            return None;
        }
        let steps = &self.state.active_plan.as_ref()?.steps;
        if !(1..=LIMIT).contains(&steps.len()) {
            return None;
        }
        let mut changes: Vec<(String, Proposal)> = Vec::new();
        for step in steps {
            let mark = step.snapshot_target.as_ref()?;
            let label = mark.label.as_ref()?;
            // Only one independently marked press can enter visual review.
            // Never combine a model-directed click with a group of changes.
            if steps.len() == 1
                && mark.pointer_hint
                && matches!(mark.proposal, None | Some(Proposal::Press))
                && (controls::allowed_control(label, &Proposal::Press)
                    || waypilot_core::snapshot::ribbon_tab(label))
            {
                if ctx.monitors.len() != 1
                    || (self.visual_attempt == Some(self.state.generation())
                        && self.navigation.is_none())
                {
                    return None;
                }
                changes.push((label.clone(), Proposal::Press));
                break;
            }
            let proposal = mark.proposal.as_ref()?;
            if !matches!(proposal, Proposal::SetChecked(_) | Proposal::Select)
                || !controls::allowed_control(label, proposal)
                || changes
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(label))
            {
                return None;
            }
            changes.push((label.clone(), proposal.clone()));
        }
        let target = if changes[0].1 == Proposal::Press {
            LocalLookup::for_pointer(ctx, &changes[0].0)?
        } else {
            LocalLookup::new(ctx, &changes[0].0)?
        };
        // Never truncate or allow the app to add lines to the approval card.
        if !displayable(&target.window.app_id, 96) || !displayable(&target.window.title, 160) {
            return None;
        }
        Some(Task {
            generation: self.state.generation(),
            step: self.state.current_step_idx,
            goal: goal.into(),
            target,
            changes,
        })
    }
}

impl Runtime {
    /// Authorize one named foreground click, not a coordinate or an open-ended
    /// instruction. Consume the observation even if local validation later fails.
    pub fn authorize_click(
        &mut self,
        ctx: &DesktopContext,
        goal: &str,
        task: &Task,
        cancel: Cancellation,
    ) -> Option<ClickGrant> {
        if !task.visual()
            || self.visual_attempted()
            || self.suggested_task(ctx, goal).as_ref() != Some(task)
            || !self.begin_navigation(cancel.clone())
        {
            emit(Event::Review {
                action: Code::Click,
                state: Code::Rejected,
            });
            return None;
        }
        self.visual_attempt = Some(self.state.generation());
        emit(Event::Review {
            action: Code::Click,
            state: Code::Approved,
        });
        Some(ClickGrant {
            task: task.clone(),
            cancel,
            started: Instant::now(),
        })
    }
    /// Consume the exact review once. The cancellation token is shared with
    /// session revocation; neither a provider response nor a preview starts work.
    pub fn approve_task(
        &mut self,
        ctx: &DesktopContext,
        goal: &str,
        review: Review,
        cancel: Cancellation,
    ) -> Option<Approved> {
        let visual = review.task.visual();
        let action = if visual { Code::Click } else { Code::Group };
        if review.expired()
            || (visual && self.visual_attempt == Some(self.state.generation()))
            || self.suggested_task(ctx, goal).as_ref() != Some(review.task.as_ref())
            || !self.begin_navigation(cancel.clone())
        {
            emit(Event::Review {
                action,
                state: if review.expired() {
                    Code::Expired
                } else {
                    Code::Rejected
                },
            });
            return None;
        }
        if visual {
            self.visual_attempt = Some(self.state.generation());
        }
        emit(Event::Review {
            action,
            state: Code::Approved,
        });
        Some(Approved { review, cancel })
    }
}
pub struct ClickGrant {
    task: Task,
    cancel: Cancellation,
    started: Instant,
}
impl ClickGrant {
    pub fn run(
        self,
        hud: LogicalRect,
        focused: impl Fn() -> bool,
        preview: impl FnOnce(Annotation) -> bool,
    ) -> Result<Report, &'static str> {
        let deadline = self.started + Duration::from_secs(10);
        let guard = || Instant::now() < deadline && focused() && Instant::now() < deadline;
        let review = self.task.review_click(&self.cancel, guard, hud)?;
        let cue = review
            .annotations()
            .next()
            .ok_or("No verified target. Nothing clicked.")?;
        if !guard() || !preview(cue) || !guard() || self.cancel.check().is_err() {
            return Err(
                "Click cancelled before dispatch. Check the window and try a fresh observation.",
            );
        }
        Ok(Approved {
            review,
            cancel: self.cancel,
        }
        .run(guard, |_| {}))
    }
}

pub struct Approved {
    review: Review,
    cancel: Cancellation,
}
impl Approved {
    pub fn target(&self) -> &LocalLookup {
        self.review.task.target()
    }
    pub fn run(self, focused: impl Fn() -> bool, progress: impl FnMut(&str)) -> Report {
        let changes = self.review.changes.len();
        let result = self.review.run(&self.cancel, focused, progress);
        let (attempts, state) = match result {
            Report::Verified { actions, .. } => (actions, Code::Verified),
            Report::Click(_) => (1, Code::Unverified),
            Report::Stopped { actions } => (
                actions,
                if self.cancel.check().is_err() {
                    Code::Cancelled
                } else {
                    Code::Stopped
                },
            ),
        };
        emit(Event::Task {
            changes,
            attempts,
            state,
        });
        result
    }
}

fn displayable(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

// Never accept a model-supplied option, fuzzy match, or numeric substring.
fn option<'a>(goal: &str, choices: &[&'a str]) -> Option<&'a str> {
    let goal = goal.to_ascii_lowercase();
    let boundary =
        |c: char| !c.is_alphanumeric() && !matches!(c, '_' | '.' | ',' | '%' | '+' | '-' | '/');
    let mut found = choices.iter().copied().filter(|name| {
        !name.is_empty()
            && goal
                .match_indices(&name.to_ascii_lowercase())
                .any(|(i, matched)| {
                    goal[..i].chars().next_back().is_none_or(boundary)
                        && goal[i + matched.len()..]
                            .chars()
                            .next()
                            .is_none_or(boundary)
                })
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

enum Ticket {
    Native(Box<controls::Review>),
    Visual(Box<PointerReview>),
}
struct Change {
    ticket: Ticket,
    value: Option<String>,
    description: String,
}

pub struct Review {
    task: Box<Task>,
    started: Instant,
    changes: Vec<Change>,
}
impl Task {
    pub fn visual(&self) -> bool {
        matches!(self.changes.as_slice(), [(_, Proposal::Press)])
    }
    /// Called only after the user asks for a separate local region scan.
    pub fn review_click(
        &self,
        cancel: &Cancellation,
        focused: impl Fn() -> bool,
        hud: LogicalRect,
    ) -> Result<Review, &'static str> {
        if !self.visual() {
            return Err("Not a visual suggestion.");
        }
        let start = Instant::now();
        let guard = || cancel.check().is_ok() && focused() && cancel.check().is_ok();
        if !guard() {
            return Err("The foreground app changed before the scan.");
        }
        let win = &self.target.window;
        emit(Event::Window {
            xwayland: win.xwayland,
            width: win.bounds.width.round() as u32,
            height: win.bounds.height.round() as u32,
            scale: self.target.monitor.scale,
            pointer: true,
        });
        let snapshot = waypilot_grounding::inspect_action_region(
            win,
            &self.target.monitor,
            Some(hud),
            &self.target.label,
            cancel,
        )
        .map_err(|_| "Could not inspect the local region. No click sent.")?;
        if !guard() {
            return Err("The foreground app changed during the scan.");
        }
        self.resolve_scan(&snapshot, start)
    }
    fn resolve_scan(
        &self,
        snapshot: &waypilot_grounding::GroundingSnapshot,
        started: Instant,
    ) -> Result<Review, &'static str> {
        let ticket = PointerReview::from_visual_hint(&self.target, snapshot, self.generation)?;
        let change = Change {
            ticket: Ticket::Visual(Box::new(ticket)),
            value: None,
            description: format!("Click “{}” once", self.target.label),
        };
        Ok(Review {
            task: Box::new(self.clone()),
            started,
            changes: vec![change],
        })
    }
    pub fn target(&self) -> &LocalLookup {
        &self.target
    }
    pub fn review(
        &self,
        cancel: &Cancellation,
        focused: impl Fn() -> bool,
    ) -> Result<Review, &'static str> {
        if self.visual() {
            return Err("A separate local region review is required.");
        }
        let started = Instant::now();
        let mut changes = Vec::new();
        for (label, proposal) in &self.changes {
            if cancel.check().is_err() || !focused() {
                return Err("Window changed. Nothing sent.");
            }
            let ticket=controls::review(&self.target.window,&self.target.monitor,label,proposal,cancel)
                .ok_or("Cannot verify every requested change. Check for missing, disabled or already-set controls.")?;
            let (value, description) = match proposal {
                Proposal::SetChecked(want) => (
                    None,
                    format!("{} {label}", if *want { "Check" } else { "Uncheck" }),
                ),
                Proposal::Select => {
                    let mut choices = ticket.options();
                    let from = ticket.current_choice().ok_or("Unknown selection")?;
                    choices.push(from);
                    let value = option(&self.goal, &choices).filter(|v| *v != from).ok_or(
                        "Include one exact new option or review the selection separately.",
                    )?;
                    if !displayable(from, 64) || !displayable(value, 64) {
                        return Err("Cannot safely display this option.");
                    }
                    (Some(value.to_owned()), format!("{label}: {from} → {value}"))
                }
                _ => return Err("This operation needs individual review."),
            };
            changes.push(Change {
                ticket: Ticket::Native(Box::new(ticket)),
                value,
                description,
            });
        }
        if !focused() || cancel.check().is_err() {
            return Err("Window changed. Nothing sent.");
        }
        Ok(Review {
            task: Box::new(self.clone()),
            started,
            changes,
        })
    }
}
impl Review {
    pub fn descriptions(&self) -> impl Iterator<Item = &str> {
        self.changes.iter().map(|c| c.description.as_str())
    }
    pub fn expired(&self) -> bool {
        self.started.elapsed() >= Duration::from_secs(18)
    }
    pub fn annotations(&self) -> impl Iterator<Item = Annotation> + '_ {
        self.changes.iter().enumerate().map(|(i, c)| Annotation {
            id: format!("task-{i}"),
            label: c.description.clone(),
            kind: AnnotationKind::ActionPreview,
            confidence: 1.,
            target_bounds: match &c.ticket {
                Ticket::Native(t) => t.bounds(),
                Ticket::Visual(t) => t.bounds(),
            },
        })
    }
    fn run(
        self,
        cancel: &Cancellation,
        focused: impl Fn() -> bool,
        mut progress: impl FnMut(&str),
    ) -> Report {
        let start = Instant::now();
        let guard = || {
            cancel.check().is_ok()
                && !self.expired()
                && focused()
                && !self.expired()
                && start.elapsed() < Duration::from_secs(10)
                && cancel.check().is_ok()
        };
        if let [
            Change {
                ticket: Ticket::Visual(ticket),
                description,
                ..
            },
        ] = self.changes.as_slice()
        {
            if !guard() {
                return Report::Stopped { actions: 0 };
            }
            progress(description);
            return Report::Click(ticket.click_once(cancel));
        }
        drive(
            self.changes.len(),
            guard,
            |i| {
                let change = &self.changes[i];
                let Ticket::Native(ticket) = &change.ticket else {
                    return Observation::Unknown;
                };
                match ticket.observe_change(change.value.as_deref(), cancel) {
                    Observation::Ready(fresh) => Observation::Ready((i, fresh)),
                    Observation::Satisfied => Observation::Satisfied,
                    Observation::Unknown => Observation::Unknown,
                }
            },
            |(i, ticket)| {
                let change = &self.changes[i];
                progress(&change.description);
                match &change.value {
                    Some(value) => ticket.choose(value, cancel, guard) == Outcome::Selected,
                    None => matches!(ticket.execute(cancel, guard), Outcome::Checked(_)),
                }
            },
        )
    }
}

#[derive(Debug, PartialEq)]
pub enum Report {
    /// A label remaining visible or changing is not proof of objective completion.
    Click(Result<Option<bool>, waypilot_hyprland::pointer::Error>),
    Verified {
        changes: usize,
        actions: usize,
    },
    Stopped {
        actions: usize,
    },
}

// Recompute remaining work after every transition. A dependency can satisfy a
// later change, but a reverted effect or uncertain dispatch must never replay.
fn drive<T>(
    count: usize,
    guard: impl Fn() -> bool,
    mut observe: impl FnMut(usize) -> Observation<T>,
    mut apply: impl FnMut(T) -> bool,
) -> Report {
    let mut actions = 0;
    let mut satisfied = [false; LIMIT];
    if !(1..=LIMIT).contains(&count) {
        return Report::Stopped { actions };
    }
    loop {
        let mut next = None;
        for (i, done) in satisfied.iter_mut().enumerate().take(count) {
            if !guard() {
                return Report::Stopped { actions };
            }
            let observation = observe(i);
            emit(Event::Verify {
                step: i + 1,
                state: match observation {
                    Observation::Ready(_) => Code::Ready,
                    Observation::Satisfied => Code::Satisfied,
                    Observation::Unknown => Code::Unknown,
                },
            });
            match observation {
                Observation::Satisfied => *done = true,
                Observation::Ready(ticket) if !*done => {
                    if next.is_none() {
                        next = Some((i, ticket));
                    }
                }
                _ => return Report::Stopped { actions },
            }
        }
        if !guard() {
            return Report::Stopped { actions };
        }
        let Some((i, ticket)) = next else {
            return Report::Verified {
                changes: count,
                actions,
            };
        };
        actions += 1;
        if !apply(ticket) {
            return Report::Stopped { actions };
        }
        satisfied[i] = true;
    }
}
