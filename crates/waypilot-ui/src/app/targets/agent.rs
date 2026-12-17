mod permission;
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
    Aim(Annotation, mpsc::Sender<()>),
    Progress(String),
    Finished(Report),
}
struct Job {
    task: Task,
    phase: Phase,
    cancel: Cancellation,
    events: Receiver<Event>,
    watch_after: bool,
    aim: Option<(Annotation, std::time::Instant, mpsc::Sender<()>)>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(super) struct Panel {
    permission: permission::Permission,
    prepare: gtk4::Button,
    approve: gtk4::Button,
    watch: gtk4::CheckButton,
    stop: gtk4::Button,
    detail: gtk4::Label,
    job: Option<Job>,
    offered: Option<Task>,
}
impl Panel {
    pub(super) fn new(parent: &gtk4::Box) -> Self {
        let prepare = gtk4::Button::with_label("Review changes");
        prepare.add_css_class("wp-action-btn");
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
        let watch = gtk4::CheckButton::new();
        watch.set_visible(false);
        parent.append(&watch);
        parent.append(&row);
        Self {
            permission: permission::Permission::new(parent),
            prepare,
            watch,
            approve,
            stop,
            detail,
            job: None,
            offered: None,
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
        if !self.actions_requested()
            || self.context_stale
            || !matches!(self.share, Share::Active(..))
            || self.targets.search.is_some()
        {
            return None;
        }
        self.session
            .suggested_task(&self.context, &self.entry.text())
            .filter(|task| !task.visual() || self.pointer.is_some())
    }
    pub(in crate::app) fn run_available(&self) -> bool {
        !self.targets.busy() && self.task().is_some_and(|t| t.visual())
    }
    pub(in crate::app) fn render_agent(&mut self, cues: &mut Vec<Annotation>) {
        self.render_permission();
        let task = self.task();
        let revoked = self.permission_notice();
        let show_limit = self.actions_requested()
            && task.is_none()
            && !self.targets.find.is_visible()
            && !self.context_stale
            && self.session.state().phase == super::SessionPhase::Guiding
            && matches!(self.share, Share::Active(..))
            && self.session.goal() == Some(self.entry.text().as_str())
            && self.session.mode() == waypilot_runtime::Mode::Manual
            && self.targets.search.is_none()
            && !self.session.watching();
        let panel = &mut self.targets.agent;
        if let Some(reason) = panel.job.as_ref().and_then(|j| {
            if self.context_stale {
                Some(Code::DesktopEvent)
            } else if j.cancel.check().is_err() {
                Some(Code::Cancelled)
            } else if Some(&j.task) != task.as_ref() {
                Some(Code::ScopeMismatch)
            } else if matches!(&j.phase,Phase::Awaiting(r) if r.expired()) {
                Some(Code::Expired)
            } else {
                None
            }
        }) {
            emit(Trace::Blocker { reason });
            emit(Trace::Review {
                action: if panel.job.as_ref().is_some_and(|j| j.task.visual()) {
                    Code::Click
                } else {
                    Code::Group
                },
                state: Code::Interrupted,
            });
            panel.cancel();
            self.session.end_navigation();
            self.status_notice = Some(
                match reason {
                    Code::DesktopEvent => {
                        "Desktop changed during execution. Check the app before continuing."
                    }
                    Code::ScopeMismatch => {
                        "The approved target or request changed. Check the app before continuing."
                    }
                    Code::Expired => "Approval expired. Review the task again.",
                    _ => "Task interrupted. Check the app before continuing.",
                }
                .into(),
            );
        }
        let busy = panel.busy();
        let visual = task.as_ref().is_some_and(Task::visual);
        if task != panel.offered {
            panel.prepare.set_visible(false);
            panel.watch.set_active(false);
            panel.offered = task;
        }
        panel.prepare.set_visible(panel.offered.is_some() && !busy);
        let offer_watch = visual && !busy;
        panel.watch.set_visible(offer_watch);
        if !offer_watch {
            panel.watch.set_active(false);
        }
        panel.watch.set_label(Some(if self.codex {
            "After click, preview the next changed shared frame for ChatGPT"
        } else {
            "After click, ask local Ollama once on the next changed shared frame"
        }));
        if let Some(task) = panel.offered.as_ref().filter(|t| t.visual()) {
            panel
                .prepare
                .set_label(&format!("Run · click “{}” once", task.target().label));
        } else {
            panel.prepare.set_label("Review changes");
        }
        if panel.prepare.is_visible() && !self.layout.more.is_active() {
            self.targets.find.set_visible(false);
        }
        if show_limit {
            let attempted = self.session.visual_attempted();
            self.phase_chip
                .set_text(if attempted { "TASK ENDED" } else { "BLOCKED" });
            self.guidance_summary.set_text(if attempted {
                "Run finished"
            } else {
                "No action ran"
            });
            if let Some(reason) = revoked
                && !attempted
            {
                self.guidance_summary
                    .set_text(&format!("No click sent. {reason}"));
            }
            self.step_detail_label
                .set_text(self.status_notice.as_deref().unwrap_or(if attempted {
                    "Check the app before continuing."
                } else {
                    "This step has no verified executable target."
                }));
            let explanation = if attempted {
                "Choose Continue for a fresh observation."
            } else if self.pointer.is_none() {
                "This compositor has no supported pointer. No native action was found."
            } else if self.context.monitors.len() != 1 {
                "Visual clicks require one active monitor."
            } else {
                "No unique supported control. Show the target clearly or switch to Guide me."
            };
            panel.detail.set_text(explanation);
        } else if !busy && let Some(task) = panel.offered.as_ref().filter(|t| t.visual()) {
            let target = task.target();
            if let Some(reason) = revoked {
                self.phase_chip.set_text("CLICK CANCELLED");
                self.guidance_summary.set_text(&format!(
                    "{reason} Nothing clicked. Choose Run to approve one click now."
                ));
            } else {
                self.phase_chip.set_text("READY TO RUN");
                self.guidance_summary
                    .set_text(&format!("Click “{}” once", target.label));
            }
            self.step_detail_label.set_text(&format!(
                "Foreground: {} · {}",
                target.window.app_id, target.window.title
            ));
            panel.detail.set_text("Run scans the foreground region, including overlaps. It may differ from the share. Keep the mouse still until the click. Esc stops.");
        }
        panel.detail.set_visible(busy || show_limit || visual);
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
                Phase::Running => {
                    self.phase_chip.set_text("RUNNING");
                    if job.task.visual() {
                        self.guidance_summary
                            .set_text(&format!("Running · {}", job.task.target().label));
                        self.step_detail_label
                            .set_text("Keep the mouse still. Movement or Esc cancels this click.");
                    }
                    if let Some((cue, _, _)) = &job.aim {
                        cues.push(cue.clone());
                    }
                }
                Phase::Awaiting(review) => {
                    self.phase_chip.set_text("AWAITING APPROVAL");
                    cues.extend(review.annotations());
                }
            }
        }
    }
    pub(in crate::app) fn poll_agent(&mut self) {
        self.poll_permission();
        let panel = &mut self.targets.agent;
        let Some(job) = panel.job.as_mut() else {
            return;
        };
        if matches!(&job.phase,Phase::Awaiting(r) if !r.expired()) {
            return;
        }
        let action = if job.task.visual() {
            Code::Click
        } else {
            Code::Group
        };
        if job
            .aim
            .as_ref()
            .is_some_and(|(_, since, _)| since.elapsed() >= std::time::Duration::from_millis(850))
        {
            if let Some((_, _, ack)) = job.aim.take() {
                self.sync_widgets();
                if self.targets.agent.running() {
                    let _ = ack.send(());
                }
            }
            return;
        }
        let mut watch_after = false;
        let result = match job.events.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                emit(Trace::Review {
                    action,
                    state: if matches!(job.phase, Phase::Awaiting(_)) {
                        Code::Expired
                    } else {
                        Code::Interrupted
                    },
                });
                Some("Task expired or interrupted. No automatic retry.".into())
            }
            Ok(Event::Aim(cue, ack)) => {
                let target = job.task.target();
                if !self.overlay.pin_to_monitor(&target.monitor.name) {
                    Some("Cannot show the click target. Nothing clicked.".into())
                } else {
                    self.dock.avoid_control(&target.monitor, cue.target_bounds);
                    panel.detail.set_text("Target verified. Clicking once…");
                    job.aim = Some((cue, std::time::Instant::now(), ack));
                    None
                }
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
                        action,
                        state: Code::Prepared,
                    });
                    job.phase = Phase::Awaiting(review);
                    None
                }
            }
            Ok(Event::Prepared(Err(reason))) => {
                emit(Trace::Review {
                    action,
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
            Ok(Event::Finished(Report::Click(Ok(Some(_))))) if job.watch_after => {
                watch_after = true;
                Some("Click sent. Checking the shared view for changes…".into())
            }
            Ok(Event::Finished(Report::Click(result))) => Some(match result {
                Ok(Some(true)) => {
                    "Click sent once. The label is still visible. Continue to check the result."
                        .into()
                }
                Ok(Some(false)) => {
                    "Click sent once. The label changed or moved. Continue to check the result."
                        .into()
                }
                Ok(None) => "Click sent once. Result unconfirmed. Check the app; no retry.".into(),
                Err(error) => format!("Stopped: {error}"),
            }),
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
            if watch_after {
                self.check_shield();
                if !self.context_stale
                    && self.session.goal() == Some(self.entry.text().as_str())
                    && let Share::Active(_, stream) = &self.share
                    && let Ok(sample) = stream.snapshot()
                {
                    self.session.watch_once(sample);
                }
                if !self.session.watching() {
                    self.status_notice =
                        Some("Click sent. No follow-up started. Check the app.".into());
                }
            }
        }
        self.sync_widgets();
    }
    pub(in crate::app) fn start_task(st: &Rc<RefCell<Self>>, armed: Option<permission::Armed>) {
        let mut s = st.borrow_mut();
        s.check_shield();
        let Some(task) = s.task() else { return };
        if s.targets.agent.busy() || s.targets.agent.offered.as_ref() != Some(&task) {
            return;
        }
        let cancel = Cancellation::default();
        let grant = if task.visual() {
            let ctx = s.context.clone();
            let goal = s.entry.text();
            let Some(grant) = s
                .session
                .authorize_click(&ctx, &goal, &task, cancel.clone())
            else {
                return;
            };
            s.dock.clear_top();
            // Move completely off a tiled target before scanning. A large HUD
            // can split a label even if the center of its box is uncovered.
            let target = task.target();
            let mut area = target.window.bounds;
            area.x -= f64::from(target.monitor.x);
            area.y -= f64::from(target.monitor.y);
            s.dock.avoid_control(&target.monitor, area);
            Some(grant)
        } else {
            None
        };
        let (tx, events) = mpsc::channel();
        s.status_notice = None;
        let win = &task.target().window;
        s.targets.agent.detail.set_text(&format!(
            "Checking {} · {} locally. No input yet.",
            win.app_id, win.title
        ));
        s.targets.agent.job = Some(Job {
            phase: if grant.is_some() {
                Phase::Running
            } else {
                Phase::Checking
            },
            aim: None,
            watch_after: grant.is_some() && s.targets.agent.watch.is_active(),
            task: task.clone(),
            events,
            cancel: cancel.clone(),
        });
        s.sync_widgets();
        let weak = Rc::downgrade(st);
        gtk4::glib::spawn_future_local(async move {
            let hud = if task.visual() {
                gtk4::glib::timeout_future(std::time::Duration::from_millis(180)).await;
                let Some(st) = weak.upgrade() else { return };
                let s = st.borrow();
                if s.task().as_ref() != Some(&task) || cancel.check().is_err() {
                    return;
                }
                s.dock.exclusion(task.target().monitor.logical_bounds())
            } else {
                None
            };
            gio::spawn_blocking(move || {
                let failure = std::cell::Cell::new(None);
                let result = super::navigation::checked_focus(task.target())
                    .map_err(|reason| {
                        failure.set(Some(reason));
                        "Cannot verify the foreground window"
                    })
                    .and_then(|check| {
                        let guard = || {
                            let reason = armed
                                .as_ref()
                                .and_then(permission::Armed::blocker)
                                .or_else(|| check().err());
                            failure.set(reason);
                            reason.is_none()
                        };
                        if let Some(grant) = grant {
                            let hud = hud.ok_or("Cannot exclude the HUD from the local scan.")?;
                            grant
                                .run(hud, guard, |cue| {
                                    let (ack, rx) = mpsc::channel();
                                    tx.send(Event::Aim(cue, ack)).is_ok()
                                        && rx
                                            .recv_timeout(std::time::Duration::from_secs(2))
                                            .is_ok()
                                })
                                .map(Event::Finished)
                        } else {
                            task.review(&cancel, guard)
                                .map(|review| Event::Prepared(Ok(review)))
                        }
                    });
                let _ = tx.send(result.unwrap_or_else(|message| {
                    if let Some(reason)=failure.get(){emit(Trace::Blocker{reason});}
                    let message=match failure.get(){
                        Some(Code::Cursor)=>"The pointer moved during the scan. Nothing clicked. Keep the mouse still until the click finishes.",
                        Some(Code::Expired)=>"Click permission expired. No click sent.",
                        Some(Code::Focus)=>"The foreground window changed. No click sent.",
                        _=>message,
                    };
                    Event::Prepared(Err(message))
                }));
            });
        });
    }
    pub(super) fn connect_agent(state: &Rc<RefCell<Self>>) {
        let panel = &state.borrow().targets.agent;
        use super::super::{Hud, hud, trace_button};
        trace_button(&panel.prepare, Hud::PrepareTask);
        trace_button(&panel.stop, Hud::CancelTask);
        trace_button(&panel.approve, Hud::ApproveTask);
        panel.watch.connect_activate(|_| hud(Hud::WatchAfterClick));
        let weak = Rc::downgrade(state);
        panel.prepare.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                Self::start_task(&st, None);
            }
        });
        let weak = Rc::downgrade(state);
        panel.stop.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                let mut s = st.borrow_mut();
                if !s.targets.agent.running() {
                    s.return_to_guidance();
                }
                s.cancel_navigation();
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
