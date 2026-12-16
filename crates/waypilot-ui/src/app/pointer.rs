//! Explicit region-only pointer controls. No shortcut or model can approve them.
use super::{Share, UiState};
use gtk4::prelude::*;
use std::{cell::RefCell, rc::Rc};
use waypilot_core::annotations::{Annotation, AnnotationKind};
use waypilot_runtime::{Gesture, PointerReview};

pub(super) struct Panel {
    card: gtk4::Box,
    description: gtk4::Label,
    click: gtk4::Button,
    up: gtk4::Button,
    down: gtk4::Button,
    review: Option<PointerReview>,
}
impl Panel {
    pub(super) fn new(parent: &gtk4::Box) -> Self {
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
        card.append(&description);
        card.append(&buttons);
        card.set_visible(false);
        parent.append(&card);
        Self {
            card,
            description,
            click,
            up,
            down,
            review: None,
        }
    }
}
impl UiState {
    fn pointer_allowed(&self) -> bool {
        !self.context_stale
            && !self.force_demo
            && matches!(self.share, Share::Region)
            && self.selected_window() == self.context.active_window
    }
    pub(super) fn render_pointer(&mut self, cues: &mut [Annotation]) {
        let allowed = self.pointer_allowed();
        let Some(panel) = &mut self.pointer else {
            return;
        };
        panel.review = None;
        panel.card.set_visible(false);
        panel.description.set_text("");
        if !allowed {
            return;
        }
        let Some(review) = self
            .session
            .pointer_review(&self.context, self.entry.text().as_str())
        else {
            return;
        };
        let [cue] = cues else {
            return;
        };
        if cue.target_bounds != review.bounds() {
            return;
        }
        let monitor = &self.context.monitors[0];
        if !self.overlay.pin_to_monitor(&monitor.name) {
            return;
        }
        self.dock.avoid_control(monitor, review.bounds());
        cue.kind = AnnotationKind::ActionPreview;
        panel.description.set_text(&review.description());
        panel.click.set_visible(review.can_click());
        panel.review = Some(review);
        panel.card.set_visible(true);
    }
    pub(super) fn connect_pointer(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        let Some(panel) = &s.pointer else {
            return;
        };
        for (button, gesture) in [
            (&panel.click, Gesture::Click),
            (&panel.up, Gesture::Up),
            (&panel.down, Gesture::Down),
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
                    s.status_notice = s
                        .session
                        .approve_pointer(review, &ctx, query.as_str(), gesture)
                        .err()
                        .map(|e| e.to_string());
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
                panel.review = None;
                panel.card.set_visible(false);
            }
        });
    }
}
