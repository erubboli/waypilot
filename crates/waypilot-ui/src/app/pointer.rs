//! Region mode, shared guidance and approval are three independent decisions.
use super::{SessionPhase, Share, UiState};
use gtk4::prelude::*;
use std::{cell::RefCell, rc::Rc};
use waypilot_core::{
    annotations::{Annotation, AnnotationKind},
    session::OperatingMode,
};
use waypilot_runtime::{Gesture, Mode, PointerReview};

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
        let zoom = gtk4::Button::with_label("Approve View → 150% zoom");
        zoom.add_css_class("wp-action-btn");
        card.append(&description);
        card.append(&buttons);
        card.append(&zoom);
        card.set_visible(false);
        parent.append(&card);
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
            self.switch
                .set_label(&format!("Stop sharing · copy “{label}” to Locate"));
            self.note
                .set_text("Label only. Switch to Local pointer for a fresh region scan.");
        } else if self.enabled {
            self.switch.set_label("Back to guidance");
            self.note.set_text(
                "Local pointer · screen regions include overlaps. Locate a label to review.",
            );
        } else {
            self.switch.set_label("Local pointer");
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
    fn block_zoom(&mut self, reason: &str) {
        self.clear();
        self.description.set_text(reason);
        self.zoom.set_visible(true);
        self.card.set_visible(true);
    }
    fn show(&mut self, review: PointerReview, blocked: Option<&str>) {
        let mut text = review.description();
        let start = review.zoom_start();
        if let Some(percent) = start {
            text.push_str(&format!("\nOptional task: open View if needed, then Zoom In from {percent}% to 150% in verified 10-point steps. Up to {} clicks · 25 s · no retry. Move mouse to stop.",1+(150-percent)/10));
            if review.narrow_ribbon() {
                text.push_str("\nNarrow window: maximize Wordcraft and locate View again if Zoom In is collapsed.");
            }
        } else if let Some(reason) = blocked {
            text.push('\n');
            text.push_str(reason);
        }
        self.description.set_text(&text);
        self.click.set_visible(review.can_click());
        self.actions.set_visible(true);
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
            || state.phase != SessionPhase::Guiding
            || state.mode != OperatingMode::GuidanceOnly
            || self.session.goal() != Some(self.entry.text().as_str())
        {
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
            // Copy only a local OCR label. Wait for the portal to close. Neither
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
        let xwayland = self.selected_window().is_some_and(|w| w.xwayland);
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
        if panel.enabled && xwayland {
            panel.note.set_text("XWayland · highlighting only. Relaunch the app in native Wayland mode for pointer actions.");
        }
        if !panel.enabled || !matches!(self.share, Share::Region) || self.context_stale {
            panel.clear();
            return;
        }
        let query = self.entry.text();
        let blocked = self.session.zoom_blocker(&self.context, query.as_str());
        let review = self
            .session
            .pointer_review(&self.context, query.as_str())
            .filter(|r| allowed && matches!(cues,[cue] if cue.target_bounds==r.bounds()));
        let Some(review) = review else {
            if let Some(reason) = blocked {
                panel.block_zoom(reason);
            } else {
                panel.clear();
            }
            return;
        };
        let monitor = &self.context.monitors[0];
        if !self.overlay.pin_to_monitor(&monitor.name) {
            if review.is_view_tab() {
                panel.block_zoom("Cannot place the highlight on this monitor. Locate View again.");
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
            panel.show(review, blocked);
        }
    }
    pub(super) fn connect_pointer(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        let Some(panel) = &s.pointer else {
            return;
        };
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
                s.change_pointer_mode();
                s.sync_widgets();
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
    panel.block_zoom("XWayland · use native Wayland");
    window.present();
    let loop_ = gtk4::glib::MainLoop::new(None, false);
    let done = loop_.clone();
    gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || done.quit());
    loop_.run();
    assert!(panel.zoom.is_mapped() && panel.zoom.width() > 0);
    assert!(panel.card.is_visible() && panel.zoom.is_visible());
    assert!(!panel.zoom.is_sensitive() && !panel.actions.is_visible());
    assert!(panel.description.text().contains("XWayland"));
    assert!(panel.review.is_none());
    panel.clear();
    assert!(!panel.card.is_visible());
    panel.modes(false, true, Some(false), None);
    assert!(panel.provider.is_visible() && panel.switch.is_visible());
    panel.modes(true, true, Some(true), None);
    assert!(!panel.provider.is_visible() && !panel.switch.is_visible());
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
