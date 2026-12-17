use super::{SessionPhase, Share, UiState};
use gtk4::prelude::*;
use std::{cell::RefCell, rc::Rc};
use waypilot_runtime::{Feedback, Prompt};

pub(super) struct Panel {
    row: gtk4::Box,
    proceed: gtk4::Button,
    stuck: gtk4::Button,
    watch: gtk4::Button,
    done: gtk4::Button,
    history: gtk4::Expander,
    text: gtk4::Label,
}

impl Panel {
    pub(super) fn new(drawer: &gtk4::Box, body: &gtk4::Box) -> Self {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let proceed = gtk4::Button::with_label("Continue");
        let stuck = gtk4::Button::with_label("I’m stuck");
        let watch = gtk4::Button::with_label("Watch once");
        let done = gtk4::Button::with_label("Done");
        proceed.set_tooltip_text(Some(
            "Check the latest shared frame and get the next instruction for this goal",
        ));
        stuck.set_tooltip_text(Some(
            "Recheck this window and ask for an alternative to the current step",
        ));
        watch.set_tooltip_text(Some("Watch locally for up to 60 seconds. A settled change triggers one recheck: a new preview for ChatGPT or a local Ollama request."));
        done.set_tooltip_text(Some("Forget this walkthrough and stop sharing"));
        proceed.add_css_class("wp-action-btn");
        for button in [&stuck, &watch, &done] {
            button.add_css_class("wp-ghost-btn");
        }
        for button in [&proceed, &stuck, &watch, &done] {
            row.append(button);
        }
        drawer.append(&row);
        let history = gtk4::Expander::new(Some("Recent steps included with this frame"));
        let text = gtk4::Label::builder()
            .wrap(true)
            .xalign(0.)
            .max_width_chars(72)
            .build();
        text.add_css_class("wp-drawer-detail");
        history.set_child(Some(&text));
        body.append(&history);
        Self {
            row,
            proceed,
            stuck,
            watch,
            done,
            history,
            text,
        }
    }
    fn prioritize_run(&self, ready: bool, more: bool) {
        self.proceed
            .set_label(if ready { "Ask again" } else { "Continue" });
        if ready {
            self.proceed.set_visible(more);
        }
    }
    fn update_controls(&self, active: bool, phase: SessionPhase, enabled: bool, watching: bool) {
        self.row.set_visible(active);
        for button in [&self.proceed, &self.stuck, &self.watch] {
            button.set_visible(active && phase == SessionPhase::Guiding);
            button.set_sensitive(enabled);
        }
        self.watch.set_label(if watching {
            "Stop watching"
        } else {
            "Watch once"
        });
    }
}

impl UiState {
    pub(super) fn render_walkthrough(&self) {
        let ui = &self.walkthrough;
        let active = matches!(self.share, Share::Active(..)) && self.session.goal().is_some();
        let same_goal = self.session.goal() == Some(self.entry.text().as_str());
        ui.update_controls(
            active,
            self.session.state().phase.clone(),
            same_goal && !self.context_stale,
            self.session.watching(),
        );
        let busy = self.targets.busy();
        ui.prioritize_run(self.run_available(), self.layout.more.is_active());
        ui.row
            .set_visible(active && !busy && self.session.state().phase == SessionPhase::Guiding);
        ui.watch
            .set_visible(active && (self.session.watching() || self.layout.more.is_active()));
        ui.stuck
            .set_visible(active && (self.layout.more.is_active() || !self.actions_requested()));
        self.dock.task(
            active && !busy && self.session.state().phase == SessionPhase::Guiding,
            same_goal && !self.context_stale,
            self.session.watching(),
            self.session.awaiting_approval(),
        );
        self.render_automation(
            active && self.session.state().phase == SessionPhase::Guiding,
            same_goal && !self.context_stale,
        );
        let history = self.session.recent();
        let show = active
            && self.session.mode() != waypilot_runtime::Mode::Continuous
            && self.session.awaiting_approval()
            && !history.is_empty();
        ui.history.set_visible(show);
        if show {
            let lines = history
                .iter()
                .map(|attempt| {
                    let kind = match attempt.feedback {
                        Feedback::Continue => "Continue",
                        Feedback::Stuck => "Stuck",
                        Feedback::Changed => "Window changed",
                    };
                    format!("{kind}: {}", attempt.instruction)
                })
                .collect::<Vec<_>>()
                .join("\n");
            ui.text.set_text(&lines);
        } else {
            ui.text.set_text("");
            ui.history.set_expanded(false);
        }
        self.cloud_consent
            .set_label(if show && self.session.similar_preview() {
                "Send similar frame, labels, goal and steps to OpenAI once"
            } else if show {
                "Send frame, labels, goal and recent steps to OpenAI once"
            } else {
                "Send this frame, labels and question to OpenAI once"
            });
    }

    pub(super) fn poll_change(&mut self) {
        if self.context_stale {
            return;
        }
        if let Some(changed) = self.session.poll_watch() {
            if changed {
                self.follow(Feedback::Changed);
            } else {
                self.session.end_mode();
                self.status_notice =
                    Some("No change detected. If the menu or dialog is missing from the shared window, share it separately.".into());
                self.sync_widgets();
            }
        }
    }

    pub(super) fn follow(&mut self, feedback: Feedback) {
        if self.context_stale
            || self.session.state().phase != SessionPhase::Guiding
            || self.session.goal() != Some(self.entry.text().as_str())
        {
            return;
        }
        self.session.stop_watching();
        self.ask_window(Prompt::Follow(feedback));
    }

    fn toggle_watch(&mut self) {
        if self.session.watching() || self.session.mode() != waypilot_runtime::Mode::Manual {
            self.session.end_mode();
        } else if !self.context_stale {
            self.check_shield();
            if let Share::Active(_, stream) = &self.share {
                self.status_notice = None;
                match stream.snapshot() {
                    Ok(sample) => self.session.watch_once(sample),
                    Err(e) => self.status_notice = Some(e.to_string()),
                }
            }
        }
        self.sync_widgets();
    }

    pub(super) fn connect_walkthrough(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        use super::{Hud, trace_button};
        trace_button(&s.walkthrough.proceed, Hud::Continue);
        trace_button(&s.walkthrough.stuck, Hud::Stuck);
        trace_button(&s.walkthrough.watch, Hud::WatchOnce);
        trace_button(&s.dock.watch, Hud::WatchOnce);
        trace_button(&s.walkthrough.done, Hud::Done);
        for (button, feedback) in [
            (&s.walkthrough.proceed, Feedback::Continue),
            (&s.walkthrough.stuck, Feedback::Stuck),
        ] {
            let weak = Rc::downgrade(state);
            button.connect_clicked(move |_| {
                if let Some(st) = weak.upgrade() {
                    st.borrow_mut().follow(feedback);
                }
            });
        }
        for button in [&s.walkthrough.watch, &s.dock.watch] {
            let weak = Rc::downgrade(state);
            button.connect_clicked(move |_| {
                if let Some(st) = weak.upgrade() {
                    st.borrow_mut().toggle_watch();
                }
            });
        }
        let weak = Rc::downgrade(state);
        s.walkthrough.done.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                let mut s = st.borrow_mut();
                s.stop_share();
                s.status_notice = Some("Walkthrough finished. Closing share…".into());
                s.sync_widgets();
            }
        });
        let weak = Rc::downgrade(state);
        s.entry.connect_changed(move |_| {
            if let Some(st) = weak.upgrade()
                && let Ok(s) = st.try_borrow()
            {
                s.render_walkthrough();
                s.render_layout();
            }
        });
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated GTK display"]
fn walkthrough_controls_respect_editing_and_pending_requests() {
    gtk4::init().unwrap();
    let drawer = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let panel = Panel::new(&drawer, &body);
    panel.update_controls(true, SessionPhase::Guiding, true, false);
    assert!(panel.proceed.is_visible() && panel.stuck.is_sensitive());
    panel.prioritize_run(true, false);
    assert!(!panel.proceed.is_visible());
    panel.prioritize_run(true, true);
    assert!(panel.proceed.is_visible());
    assert_eq!(panel.proceed.label().as_deref(), Some("Ask again"));
    panel.prioritize_run(false, false);
    assert_eq!(panel.proceed.label().as_deref(), Some("Continue"));
    panel.update_controls(true, SessionPhase::Guiding, false, false);
    assert!(!panel.proceed.is_sensitive() && !panel.watch.is_sensitive());
    panel.update_controls(true, SessionPhase::Guiding, true, true);
    assert_eq!(panel.watch.label().unwrap(), "Stop watching");
    panel.update_controls(true, SessionPhase::Thinking, true, false);
    assert!(!panel.proceed.is_visible() && panel.done.is_visible());
    panel.update_controls(false, SessionPhase::Idle, true, false);
    assert!(!panel.row.is_visible());
}
