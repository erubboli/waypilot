use super::{Share, UiState, navigation::focus_guard};
use gtk4::{gio, prelude::*};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::mpsc::{self, Receiver, TryRecvError},
};
use waypilot_core::diagnostics::{Code, Event as Trace, emit};
use waypilot_core::{annotations::Annotation, worker::Cancellation};
use waypilot_runtime::agent::{Report, Review, Task};

enum Phase {
    Checking,
    Awaiting(Review),
    Running,
}
enum Event {
    Prepared(Result<Review, &'static str>),
    Progress(String),
    Finished(Report),
}
struct Job {
    task: Task,
    phase: Phase,
    cancel: Cancellation,
    events: Receiver<Event>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(super) struct Panel {
    prepare: gtk4::Button,
    approve: gtk4::Button,
    stop: gtk4::Button,
    detail: gtk4::Label,
    job: Option<Job>,
}
impl Panel {
    pub(super) fn new(parent: &gtk4::Box) -> Self {
        let prepare = gtk4::Button::with_label("Do it for me · review changes");
        let approve = gtk4::Button::with_label("Approve listed changes once");
        let stop = gtk4::Button::with_label("Stop task");
        let detail = gtk4::Label::builder()
            .wrap(true)
            .max_width_chars(60)
            .xalign(0.)
            .build();
        approve.add_css_class("wp-action-btn");
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        for button in [&prepare, &approve, &stop] {
            button.set_visible(false);
            row.append(button);
        }
        detail.set_visible(false);
        parent.append(&detail);
        parent.append(&row);
        Self {
            prepare,
            approve,
            stop,
            detail,
            job: None,
        }
    }
    pub(super) fn cancel(&mut self) -> bool {
        self.job.take().is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| matches!(j.phase, Phase::Running))
    }
}
impl UiState {
    fn task(&self) -> Option<Task> {
        if self.context_stale
            || !matches!(self.share, Share::Active(..))
            || self.targets.search.is_some()
        {
            return None;
        }
        self.session
            .suggested_task(&self.context, &self.entry.text())
    }
    pub(in crate::app) fn render_agent(&mut self, cues: &mut Vec<Annotation>) {
        let task = self.task();
        let show_limit = task.is_none()
            && !self.context_stale
            && self.session.state().phase == super::SessionPhase::Guiding
            && matches!(self.share, Share::Active(..))
            && self.session.goal() == Some(self.entry.text().as_str())
            && self.session.mode() == waypilot_runtime::Mode::Manual
            && self.targets.search.is_none()
            && !self.session.watching();
        let panel = &mut self.targets.agent;
        if panel.job.as_ref().is_some_and(|j| {
            Some(&j.task) != task.as_ref()
                || j.cancel.check().is_err()
                || matches!(&j.phase,Phase::Awaiting(r) if r.expired())
        }) {
            emit(Trace::Review {
                action: Code::Group,
                state: Code::Interrupted,
            });
            panel.cancel();
            self.session.end_navigation();
            self.status_notice =
                Some("Task expired or interrupted. Check the app before continuing.".into());
        }
        let busy = panel.busy();
        panel.prepare.set_visible(task.is_some() && !busy);
        if show_limit {
            panel.detail.set_text(if self.context.active_window.as_ref().is_some_and(|w|w.xwayland){
                "Guide only · grouped changes need a native Wayland app with accessible controls."
            }else{
                "No grouped action · requires 1–3 visible, supported checkbox or selection changes."
            });
        }
        panel.detail.set_visible(busy || show_limit);
        panel.stop.set_visible(busy);
        panel.stop.set_label(if panel.running() {
            "Stop task"
        } else {
            "Guide me instead"
        });
        panel.approve.set_visible(matches!(
            panel.job.as_ref().map(|job| &job.phase),
            Some(Phase::Awaiting(_))
        ));
        if let Some(job) = &panel.job {
            self.targets.find.set_visible(false);
            self.targets.scroll.set_visible(false);
            match &job.phase {
                Phase::Checking => self.phase_chip.set_text("CHECKING"),
                Phase::Running => self.phase_chip.set_text("RUNNING"),
                Phase::Awaiting(review) => {
                    self.phase_chip.set_text("AWAITING APPROVAL");
                    cues.extend(review.annotations());
                }
            }
        }
    }
    pub(in crate::app) fn poll_agent(&mut self) {
        let panel = &mut self.targets.agent;
        let Some(job) = panel.job.as_mut() else {
            return;
        };
        if matches!(&job.phase,Phase::Awaiting(r) if !r.expired()) {
            return;
        }
        let result = match job.events.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                emit(Trace::Review {
                    action: Code::Group,
                    state: if matches!(job.phase, Phase::Awaiting(_)) {
                        Code::Expired
                    } else {
                        Code::Interrupted
                    },
                });
                Some("Task expired or interrupted. No automatic retry.".into())
            }
            Ok(Event::Prepared(Ok(review))) => {
                let target = job.task.target();
                if !self.overlay.pin_to_monitor(&target.monitor.name) {
                    Some("Cannot place the action preview. No changes made.".into())
                } else {
                    let list = review.descriptions().collect::<Vec<_>>().join("\n");
                    panel.detail.set_text(&format!(
                        "Focused app (not verified as the share): {} · {}\n{list}\nOnly these changes · 10 seconds maximum · Esc stops",
                        target.window.app_id,target.window.title
                    ));
                    emit(Trace::Review {
                        action: Code::Group,
                        state: Code::Prepared,
                    });
                    job.phase = Phase::Awaiting(review);
                    None
                }
            }
            Ok(Event::Prepared(Err(reason))) => {
                emit(Trace::Review {
                    action: Code::Group,
                    state: Code::Blocked,
                });
                Some(reason.into())
            }
            Ok(Event::Progress(change)) => {
                panel
                    .detail
                    .set_text(&format!("{change} · checking result · Esc stops"));
                None
            }
            Ok(Event::Finished(Report::Verified { changes, actions })) => Some(format!(
                "Verified {changes} requested settings after {actions} actions. Use Continue for a fresh view."
            )),
            Ok(Event::Finished(Report::Stopped { actions })) => Some(format!(
                "Stopped after {actions} attempted actions. Check the app. No automatic retry."
            )),
        };
        if let Some(message) = result {
            panel.cancel();
            self.session.end_navigation();
            self.status_notice = Some(message);
        }
        self.sync_widgets();
    }
    pub(super) fn connect_agent(state: &Rc<RefCell<Self>>) {
        let panel = &state.borrow().targets.agent;
        let weak = Rc::downgrade(state);
        panel.prepare.connect_clicked(move |_| {
            let Some(st) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.check_shield();
            let Some(task) = s.task() else { return };
            if s.targets.agent.busy() {
                return;
            }
            let cancel = Cancellation::default();
            let (tx, events) = mpsc::channel();
            s.status_notice = None;
            let win = &task.target().window;
            s.targets.agent.detail.set_text(&format!(
                "Checking {} · {} locally. Nothing sent.",
                win.app_id, win.title
            ));
            s.targets.agent.job = Some(Job {
                phase: Phase::Checking,
                task: task.clone(),
                events,
                cancel: cancel.clone(),
            });
            s.sync_widgets();
            gio::spawn_blocking(move || {
                let result = focus_guard(task.target())
                    .ok_or("Cannot verify the foreground window")
                    .and_then(|guard| task.review(&cancel, guard));
                let _ = tx.send(Event::Prepared(result));
            });
        });
        let weak = Rc::downgrade(state);
        panel.stop.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                st.borrow_mut().cancel_navigation();
            }
        });
        let weak = Rc::downgrade(state);
        panel.approve.connect_clicked(move |_| {
            let Some(st) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            s.check_shield();
            let current = s.task();
            let Some(job) = s.targets.agent.job.as_mut() else {
                return;
            };
            if !matches!(&job.phase, Phase::Awaiting(_)) {
                return;
            }
            let Phase::Awaiting(review) = std::mem::replace(&mut job.phase, Phase::Running) else {
                return;
            };
            let (tx, events) = mpsc::channel();
            job.events = events;
            let task = job.task.clone();
            let cancel = job.cancel.clone();
            let ctx = s.context.clone();
            let goal = s.entry.text();
            let Some(approved) = current
                .filter(|c| c == &task)
                .and_then(|_| s.session.approve_task(&ctx, &goal, review, cancel))
            else {
                s.cancel_navigation();
                return;
            };
            s.targets
                .agent
                .detail
                .set_text("Verifying approved changes · Esc stops");
            s.sync_widgets();
            gio::spawn_blocking(move || {
                let target = approved.target().clone();
                let Some(guard) = focus_guard(&target) else {
                    return;
                };
                let result = approved.run(guard, |name| {
                    let _ = tx.send(Event::Progress(name.into()));
                });
                let _ = tx.send(Event::Finished(result));
            });
        });
        let weak = Rc::downgrade(state);
        state.borrow().entry.connect_changed(move |_| {
            if let Some(st) = weak.upgrade()
                && let Ok(mut s) = st.try_borrow_mut()
                && s.targets.agent.busy()
            {
                s.cancel_navigation();
            }
        });
    }
}
