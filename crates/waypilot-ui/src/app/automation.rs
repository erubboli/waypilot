use super::{SessionPhase, Share, UiState};
use gtk4::prelude::*;
use std::{cell::RefCell, rc::Rc};
use waypilot_runtime::Mode;

pub(super) struct Controls {
    row: gtk4::Box,
    assist: gtk4::Button,
    offer: gtk4::ToggleButton,
    allow: gtk4::Button,
    stop: gtk4::Button,
}

impl Controls {
    pub(super) fn new(parent: &gtk4::Box, cloud: bool) -> Self {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let assist = gtk4::Button::with_label("Assisted");
        assist.set_tooltip_text(Some("Watch again after each answer. Review every cloud frame. Up to three changes in five minutes."));
        let offer = gtk4::ToggleButton::with_label("Continuous…");
        let allow = gtk4::Button::new();
        let warning = gtk4::Label::builder()
            .wrap(true)
            .xalign(0.)
            .max_width_chars(68)
            .build();
        if cloud {
            warning.set_text("For this goal and shared window, send up to 3 more frames, OCR labels, the goal and recent steps to OpenAI via Codex over 5 minutes without individual previews. Any settled change can trigger a send. Stop auto or Esc cancels.");
            allow.set_label("Allow 3 automatic OpenAI requests");
        } else {
            warning.set_text("Automatically send up to 3 changed frames and recent steps to local Ollama over 5 minutes for this goal. Stop auto or Esc cancels.");
            allow.set_label("Allow 3 local requests");
        }
        let stop = gtk4::Button::with_label("Stop auto");
        stop.add_css_class("wp-stop-btn");
        for widget in [
            assist.upcast_ref::<gtk4::Widget>(),
            offer.upcast_ref(),
            stop.upcast_ref(),
        ] {
            row.append(widget);
        }
        parent.append(&row);
        let confirm = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        confirm.append(&warning);
        confirm.append(&allow);
        parent.append(&confirm);
        offer
            .bind_property("active", &confirm, "visible")
            .sync_create()
            .build();
        Self {
            row,
            assist,
            offer,
            allow,
            stop,
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated GTK display"]
fn automatic_cloud_consent_is_a_separate_hidden_confirmation() {
    gtk4::init().unwrap();
    let parent = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let ui = Controls::new(&parent, true);
    assert!(!ui.offer.is_active());
    assert!(!ui.allow.is_visible());
    ui.offer.set_active(true);
    assert!(ui.allow.is_visible());
    assert_eq!(
        ui.allow.label().unwrap(),
        "Allow 3 automatic OpenAI requests"
    );
    ui.offer.set_active(false);
    assert!(!ui.allow.is_visible());
}

impl UiState {
    pub(super) fn render_automation(&self, ready: bool, enabled: bool) {
        let ui = &self.auto;
        let mode = self.session.mode();
        let running = mode != Mode::Manual;
        let available = ready
            && enabled
            && !self.session.watching()
            && !running
            && self.layout.more.is_active()
            && !self.actions_requested()
            && !self.targets.busy();
        if !available {
            ui.offer.set_active(false);
        }
        ui.row.set_visible(available || running);
        // Assisted and Continuous differ only for cloud providers.
        ui.assist.set_visible(available && self.codex);
        ui.offer.set_visible(available);
        ui.stop.set_visible(running);
        if running {
            let label = match mode {
                Mode::Assisted => "Assisted · review each frame",
                Mode::Continuous if self.codex => "Auto · OpenAI",
                _ => "Auto · local",
            };
            ui.stop.set_label(&format!(
                "Stop auto · {label} · {} left",
                self.session.remaining_turns()
            ));
            self.dock.show_auto_stop();
        }
    }

    pub(super) fn set_mode(&mut self, mode: Mode) {
        if mode == Mode::Manual {
            self.session.end_mode();
        } else if !self.context_stale
            && self.session.goal() == Some(self.entry.text().as_str())
            && self.session.state().phase == SessionPhase::Guiding
        {
            self.check_shield();
            if let Share::Active(_, stream) = &self.share {
                self.status_notice = None;
                match stream.snapshot() {
                    Ok(sample) => self.session.enable_mode(mode, sample),
                    Err(e) => self.status_notice = Some(e.to_string()),
                }
            }
        }
        self.sync_widgets();
    }

    pub(super) fn poll_automation(&mut self) {
        if self.session.mode() == Mode::Manual {
            return;
        }
        if self.session.expire_mode() {
            self.status_notice = Some("Automatic guidance expired. Continue manually.".into());
            self.sync_widgets();
            return;
        }
        if self.context_stale {
            return;
        }
        if self.session.goal() != Some(self.entry.text().as_str())
            || !matches!(self.share, Share::Active(..))
        {
            self.set_mode(Mode::Manual);
            return;
        }
        let send = self.session.mode() == Mode::Continuous && self.session.awaiting_approval();
        let arm = self.session.state().phase == SessionPhase::Guiding && !self.session.watching();
        if !send && !arm {
            return;
        }
        self.check_shield();
        if let Share::Active(_, stream) = &self.share {
            if send {
                if !self.session.approve_automatic() {
                    self.session.end_mode();
                }
            } else if let Ok(sample) = stream.snapshot() {
                self.session.watch_once(sample);
            } else {
                self.session.end_mode();
            }
        }
        self.sync_widgets();
    }

    pub(super) fn connect_automation(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        use super::{Hud, trace_button};
        trace_button(&s.auto.assist, Hud::Assisted);
        trace_button(&s.auto.offer, Hud::Continuous);
        trace_button(&s.auto.allow, Hud::AllowContinuous);
        trace_button(&s.auto.stop, Hud::StopAuto);
        for (button, mode) in [
            (&s.auto.assist, Mode::Assisted),
            (&s.auto.allow, Mode::Continuous),
            (&s.auto.stop, Mode::Manual),
        ] {
            let weak = Rc::downgrade(state);
            button.connect_clicked(move |_| {
                if let Some(st) = weak.upgrade() {
                    let mut s = st.borrow_mut();
                    if mode == Mode::Continuous && !s.auto.offer.is_active() {
                        return;
                    }
                    s.set_mode(mode);
                }
            });
        }
    }
}
