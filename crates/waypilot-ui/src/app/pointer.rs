//! Region mode, shared guidance and approval are three independent decisions.
#[cfg(test)]
mod tests;
use super::{SessionPhase, Share, UiState};
use gtk4::prelude::*;
use std::{cell::RefCell, rc::Rc};
use waypilot_core::{
    annotations::{Annotation, AnnotationKind},
    session::OperatingMode,
};
use waypilot_runtime::{Gesture, LocalRequest, Mode, PointerReview};

pub(super) struct Panel {
    enabled: bool,
    switch: gtk4::Button,
    provider: gtk4::Button,
    note: gtk4::Label,
    card: gtk4::Box,
    actions: gtk4::Box,
    description: gtk4::Label,
    click: gtk4::Button,
    up: gtk4::Button,
    down: gtk4::Button,
    zoom: gtk4::Button,
    review: Option<PointerReview>,
}
impl Panel {
    pub(super) fn new(parent: &gtk4::Box, body: &gtk4::Box, enabled: bool) -> Self {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let switch = gtk4::Button::new();
        switch.add_css_class("wp-ghost-btn");
        let note = gtk4::Label::builder()
            .wrap(true)
            .max_width_chars(48)
            .xalign(0.)
            .build();
        note.add_css_class("wp-drawer-detail");
        row.append(&switch);
        let provider = gtk4::Button::new();
        provider.add_css_class("wp-ghost-btn");
        provider.set_tooltip_text(Some("Choose guidance for the next share. ChatGPT requires a preview and separate consent before sending anything."));
        row.append(&provider);
        row.append(&note);
        body.append(&row);
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 5);
        let description = gtk4::Label::builder()
            .wrap(true)
            .max_width_chars(68)
            .xalign(0.)
            .build();
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let click = gtk4::Button::with_label("Click once");
        let up = gtk4::Button::with_label("Wheel up once");
        let down = gtk4::Button::with_label("Wheel down once");
        for button in [&click, &up, &down] {
            button.add_css_class("wp-ghost-btn");
            buttons.append(button);
        }
        let zoom = gtk4::Button::new();
        zoom.add_css_class("wp-action-btn");
        // Put approval above the OCR details, not below the step controls.
        // It is a separate button: Enter and Review never dispatch input.
        card.append(&zoom);
        card.append(&description);
        card.append(&buttons);
        card.set_visible(false);
        parent.prepend(&card);
        Self {
            enabled,
            switch,
            provider,
            note,
            card,
            actions: buttons,
            description,
            click,
            up,
            down,
            zoom,
            review: None,
        }
    }
    fn modes(
        &self,
        sharing: bool,
        available: bool,
        codex: Option<bool>,
        suggestion: Option<String>,
    ) {
        self.provider
            .set_visible(!self.enabled && !sharing && codex.is_some());
        self.provider.set_label(if codex == Some(true) {
            "ChatGPT selected · use local OCR"
        } else {
            "Use ChatGPT guidance"
        });
        self.provider.set_sensitive(available);
        self.switch.set_sensitive(available);
        self.switch.set_visible(!sharing || suggestion.is_some());
        self.note.set_visible(self.enabled || suggestion.is_some());
        if let Some(label) = suggestion {
            if let LocalRequest::ZoomTo(percent) = LocalRequest::parse(&label) {
                self.switch
                    .set_label(&format!("Stop sharing · keep {percent}% zoom request"));
                self.note.set_text(
                    "Then choose Local pointer and press Enter. No shared coordinates are used.",
                );
            } else {
                self.switch
                    .set_label(&format!("Stop sharing · copy “{label}” to Locate"));
                self.note
                    .set_text("Label only. Switch to Local pointer for a fresh region scan.");
            }
        } else if self.enabled {
            self.switch.set_label("Back to guidance");
            self.note
                .set_text("Local OCR only · no AI. Regions include overlaps.");
        } else {
            self.switch.set_label("Local pointer · no AI");
        }
    }
    fn clear(&mut self) {
        self.review = None;
        self.card.set_visible(false);
        self.description.set_text("");
        self.actions.set_visible(false);
        self.zoom.set_sensitive(false);
        self.zoom.set_visible(false);
    }
    fn block_zoom(&mut self, (code, reason): (waypilot_core::diagnostics::Code, &str), goal: u16) {
        use waypilot_core::diagnostics::{Code, Event, emit};
        if self.description.text() != reason {
            emit(Event::Blocker { reason: code });
            emit(Event::Review {
                action: Code::Zoom,
                state: Code::Blocked,
            });
        }
        self.clear();
        self.description.set_text(reason);
        self.zoom.set_label(&format!("Zoom to {goal}% unavailable"));
        self.zoom.set_visible(true);
        self.card.set_visible(true);
    }
    fn show(&mut self, review: PointerReview, blocked: Option<&str>) {
        let mut text = review.description();
        let start = review.zoom_start();
        if let Some(goal) = review.zoom_target() {
            self.zoom
                .set_label(&if start.is_some() && blocked.is_none() {
                    format!("Approve & run · zoom to {goal}%")
                } else {
                    format!("Zoom to {goal}% unavailable")
                });
        }
        if let (Some(percent), Some(goal)) = (start, review.zoom_target()) {
            let clicks = 1 + (goal - percent) / 10;
            text.push_str(&format!("\nOpen View if needed, then Zoom In from {percent}% to {goal}% in verified 10-point steps. Up to {clicks} clicks · 25 s · no retry. Move mouse to stop."));
        } else if let Some(reason) = blocked {
            text.push('\n');
            text.push_str(reason);
        }
        self.description.set_text(&text);
        self.click.set_visible(review.can_click());
        self.actions.set_visible(!review.task_only());
        self.zoom.set_visible(start.is_some() || blocked.is_some());
        self.zoom
            .set_sensitive(start.is_some() && blocked.is_none());
        self.review = Some(review);
        self.card.set_visible(true);
    }
}
impl UiState {
    pub(super) fn pointer_enabled(&self) -> bool {
        self.pointer.as_ref().is_some_and(|p| p.enabled)
    }
    fn pointer_allowed(&self) -> bool {
        self.pointer_enabled()
            && !self.context_stale
            && !self.force_demo
            && matches!(self.share, Share::Region)
            && self.selected_window() == self.context.active_window
    }
    fn suggested_label(&self) -> Option<String> {
        let state = self.session.state();
        if !matches!(self.share, Share::Active(..))
            || self.session.mode() != Mode::Manual
            || self.session.watching()
            || !matches!(state.phase, SessionPhase::Guiding | SessionPhase::Sharing)
            || state.mode != OperatingMode::GuidanceOnly
        {
            return None;
        }
        let entry = self.entry.text();
        // Keep actionable model turns in the walkthrough. Never replace a
        // pending AI question with a local zoom command.
        if self.session.visual_attempted()
            || self.session.suggested_task(&self.context, &entry).is_some()
            || (self.session.goal().is_none() && (self.codex || self.ollama_model.is_some()))
        {
            return None;
        }
        // The percentage is always the user's, never a number inferred from
        // a model response or a shared screenshot.
        match LocalRequest::parse(entry.as_str()) {
            LocalRequest::ZoomTo(_) => return Some(entry.to_string()),
            LocalRequest::UnsupportedZoom => return None,
            _ => {}
        }
        if self.session.goal() != Some(entry.as_str()) {
            return None;
        }
        let t = state
            .active_plan
            .as_ref()?
            .steps
            .get(state.current_step_idx)?
            .snapshot_target
            .as_ref()?;
        if t.pointer_hint {
            t.label.clone()
        } else {
            None
        }
    }
    fn can_switch(&self) -> bool {
        !self.context_stale
            && !matches!(
                self.session.state().phase,
                SessionPhase::Thinking | SessionPhase::ShieldPaused { .. }
            )
    }
    fn change_pointer_mode(&mut self) {
        self.check_shield();
        if !self.can_switch() {
            return;
        }
        if self.share.running() {
            // Preserve only the typed goal or the approved OCR label. Neither
            // this click nor completion of the close starts a region capture.
            if let Some(label) = self.suggested_label() {
                self.stop_share();
                self.entry.set_text(&label);
            }
            return;
        }
        let enabled = !self.pointer_enabled();
        self.session.set_screenshot(None);
        self.screenshot_picture
            .set_paintable(None::<&gtk4::gdk::Texture>);
        self.pinned_window_address = None;
        if let Some(panel) = &mut self.pointer {
            panel.enabled = enabled;
        }
        if enabled {
            self.share = Share::Region;
            self.dock.clear_top();
        } else {
            self.entry.set_text("");
        }
        self.status_notice = None;
    }
    pub(super) fn render_pointer(&mut self, cues: &mut [Annotation]) {
        let allowed = self.pointer_allowed();
        let suggestion = self.suggested_label();
        let available = self.can_switch();
        let Some(panel) = &mut self.pointer else {
            return;
        };
        self.share_btn.set_visible(!panel.enabled);
        panel.modes(
            self.share.running(),
            available,
            self.ollama_model.is_none().then_some(self.codex),
            suggestion,
        );
        if panel.enabled && (self.codex || self.ollama_model.is_some()) {
            panel.switch.set_label("Use AI · share window");
        }
        if !panel.enabled || !matches!(self.share, Share::Region) || self.context_stale {
            panel.clear();
            return;
        }
        let query = self.entry.text();
        let goal = LocalRequest::parse(query.as_str()).zoom_target();
        let blocked = self.session.zoom_blocker(&self.context, query.as_str());
        let review = self
            .session
            .pointer_review(&self.context, query.as_str())
            .filter(|r| allowed && matches!(cues,[cue] if cue.target_bounds==r.bounds()));
        let Some(review) = review else {
            if let (Some(reason), Some(goal)) = (blocked, goal) {
                panel.block_zoom(reason, goal);
            } else {
                panel.clear();
            }
            return;
        };
        let monitor = &self.context.monitors[0];
        if !self.overlay.pin_to_monitor(&monitor.name) {
            if let Some(goal) = goal {
                panel.block_zoom(
                    (
                        waypilot_core::diagnostics::Code::Monitor,
                        "Cannot place the highlight on this monitor. Try again.",
                    ),
                    goal,
                );
            } else {
                panel.clear();
            }
            return;
        }
        self.dock.avoid_control(monitor, review.bounds());
        cues[0].kind = AnnotationKind::ActionPreview;
        // Periodic refreshes must not unmap the pressed button between a
        // pointer-down and its release. A changed ticket still replaces it.
        if panel.review.as_ref() != Some(&review) {
            panel.clear();
            use waypilot_core::diagnostics::{Code, Event, emit};
            emit(Event::Review {
                action: if review.task_only() {
                    Code::Zoom
                } else {
                    Code::Press
                },
                state: if review.task_only() && blocked.is_some() {
                    Code::Blocked
                } else {
                    Code::Prepared
                },
            });
            if let Some((reason, _)) = blocked {
                emit(Event::Blocker { reason });
            }
            panel.show(review, blocked.map(|(_, message)| message));
        }
    }
    pub(super) fn render_task_status(&self) {
        let Some(panel) = &self.pointer else {
            return;
        };
        if !panel.card.is_visible() || !panel.zoom.is_visible() {
            return;
        }
        let ready = panel.zoom.is_sensitive();
        self.phase_chip.set_text(if ready {
            "AWAITING APPROVAL"
        } else {
            "BLOCKED"
        });
        self.guidance_summary.set_text(if ready {
            "No clicks sent. Choose Approve & run to start."
        } else {
            "Task not started. Check the reason above, then review again."
        });
        self.step_detail_label
            .set_text(self.status_notice.as_deref().unwrap_or(""));
        self.step_nav_box.set_visible(false);
    }
    pub(super) fn connect_pointer(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        let Some(panel) = &s.pointer else {
            return;
        };
        use super::{Hud, trace_button};
        for (button, control) in [
            (&panel.provider, Hud::Provider),
            (&panel.switch, Hud::PointerMode),
            (&panel.click, Hud::ApproveClick),
            (&panel.zoom, Hud::ApproveZoom),
            (&panel.up, Hud::WheelUp),
            (&panel.down, Hud::WheelDown),
        ] {
            trace_button(button, control);
        }
        let weak = Rc::downgrade(state);
        panel.provider.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                let mut s = st.borrow_mut();
                if !s.share.running()
                    && !s.pointer_enabled()
                    && s.ollama_model.is_none()
                    && s.can_switch()
                {
                    s.codex = !s.codex;
                    s.sync_widgets();
                }
            }
        });
        let weak = Rc::downgrade(state);
        panel.switch.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                let mut s = st.borrow_mut();
                let share =
                    s.pointer_enabled() && (s.codex || s.ollama_model.is_some()) && s.can_switch();
                let prompt = s.entry.text();
                s.change_pointer_mode();
                if share && !s.pointer_enabled() {
                    s.entry.set_text(&prompt);
                }
                s.sync_widgets();
                drop(s);
                if share {
                    UiState::toggle_share(&st);
                }
            }
        });
        for (button, gesture) in [
            (&panel.click, Some(Gesture::Click)),
            (&panel.up, Some(Gesture::Up)),
            (&panel.down, Some(Gesture::Down)),
            (&panel.zoom, None),
        ] {
            let weak = Rc::downgrade(state);
            button.connect_clicked(move |_| {
                let Some(st) = weak.upgrade() else {
                    return;
                };
                let mut s = st.borrow_mut();
                s.check_shield();
                if s.pointer_allowed()
                    && let Some(review) = s.pointer.as_mut().and_then(|panel| panel.review.take())
                {
                    let ctx = s.context.clone();
                    let query = s.entry.text();
                    let result = match gesture {
                        Some(g) => s.session.approve_pointer(review, &ctx, query.as_str(), g),
                        None => s
                            .session
                            .approve_wordcraft_zoom(review, &ctx, query.as_str()),
                    };
                    s.status_notice = result.err().map(|e| e.to_string());
                } else if !s.session.pointer_pending() {
                    s.status_notice=Some("Approval is no longer valid. Focus the intended window and press Review again.".into());
                }
                s.sync_widgets();
            });
        }
        let weak = Rc::downgrade(state);
        s.entry.connect_changed(move |_| {
            if let Some(st) = weak.upgrade()
                && let Ok(mut s) = st.try_borrow_mut()
                && let Some(panel) = s.pointer.as_mut()
            {
                panel.clear();
            }
        });
    }
}

#[test]
#[ignore = "requires an isolated GTK display"]
fn pointer_modes_require_explicit_handoff_and_never_show_concurrent_providers() {
    gtk4::init().unwrap();
    let make = || gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let (drawer, body) = (make(), make());
    let mut panel = Panel::new(&drawer, &body, false);
    let window = gtk4::Window::new();
    body.append(&drawer);
    window.set_child(Some(&body));
    panel.block_zoom(
        (
            waypilot_core::diagnostics::Code::UnverifiedControl,
            "Cannot verify the ribbon",
        ),
        120,
    );
    assert_eq!(
        panel.zoom.label().as_deref(),
        Some("Zoom to 120% unavailable")
    );
    window.present();
    let loop_ = gtk4::glib::MainLoop::new(None, false);
    let done = loop_.clone();
    gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || done.quit());
    loop_.run();
    assert!(panel.zoom.is_mapped() && panel.zoom.width() > 0);
    assert!(panel.card.is_visible() && panel.zoom.is_visible());
    assert!(!panel.zoom.is_sensitive() && !panel.actions.is_visible());
    assert!(panel.description.text().contains("ribbon"));
    assert!(panel.review.is_none());
    panel.clear();
    assert!(!panel.card.is_visible());
    panel.modes(false, true, Some(false), None);
    assert!(panel.provider.is_visible() && panel.switch.is_visible());
    panel.modes(true, true, Some(true), None);
    assert!(!panel.provider.is_visible() && !panel.switch.is_visible());
    panel.modes(true, true, Some(true), Some("increase zoom to 120%".into()));
    assert!(panel.switch.label().unwrap().contains("keep 120%"));
    assert!(!panel.enabled && !panel.card.is_visible());
    panel.modes(true, true, Some(true), Some("View".into()));
    assert!(panel.switch.label().unwrap().contains("View"));
    assert!(panel.switch.is_visible() && !panel.card.is_visible() && !panel.enabled);
    panel.modes(false, true, None, None);
    assert!(!panel.provider.is_visible() && !panel.switch.label().unwrap().contains("View"));
    panel.enabled = true;
    panel.modes(false, false, Some(true), None);
    assert!(
        !panel.switch.is_sensitive() && !panel.provider.is_visible() && panel.note.is_visible()
    );
    window.close();
}
