//! A separate, unchecked one-click permission on the exact cloud preview.
//! Nothing from the provider can choose or widen the permission.
use super::{Share, UiState, focus_guard};
use gtk4::prelude::*;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use waypilot_core::{
    diagnostics::{Code, Event, emit},
    worker::Cancellation,
};
use waypilot_runtime::agent::ClickScope;

pub(super) struct Permission {
    option: gtk4::CheckButton,
    text: gtk4::Label,
    offered: Option<ClickScope>,
    armed: Option<Armed>,
}
pub(in crate::app) struct Armed {
    scope: ClickScope,
    until: Instant,
    stop: Cancellation,
    ready: mpsc::Receiver<()>,
}
impl Drop for Armed {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
impl Armed {
    fn new(scope: ClickScope) -> Self {
        let until = Instant::now() + Duration::from_secs(20);
        let stop = Cancellation::default();
        let token = stop.clone();
        let (tx, ready) = mpsc::sync_channel(1);
        let target = scope.target().clone();
        std::thread::spawn(move || {
            if let Some(check) = focus_guard(&target) {
                while token.check().is_ok() && Instant::now() < until && check() {
                    if matches!(tx.try_send(()), Err(mpsc::TrySendError::Disconnected(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            token.cancel();
        });
        Self {
            scope,
            until,
            stop,
            ready,
        }
    }
    pub(super) fn valid(&self) -> bool {
        Instant::now() < self.until && self.stop.check().is_ok()
    }
}
impl Permission {
    pub(super) fn new(parent: &gtk4::Box) -> Self {
        let option = gtk4::CheckButton::new();
        let text = gtk4::Label::builder()
            .wrap(true)
            .xalign(0.)
            .max_width_chars(58)
            .build();
        option.set_child(Some(&text));
        option.set_visible(false);
        option.connect_activate(|_| {
            waypilot_core::diagnostics::hud(waypilot_core::diagnostics::Hud::AllowNamedClick)
        });
        parent.append(&option);
        Self {
            option,
            text,
            offered: None,
            armed: None,
        }
    }
}
impl UiState {
    fn click_scope(&self) -> Option<ClickScope> {
        if self.context_stale
            || self.pointer.is_none()
            || !self.actions_requested()
            || !self.codex
            || !matches!(self.share, Share::Active(..))
        {
            return None;
        }
        self.session
            .preview_click(&self.context, &self.entry.text())
    }
    pub(super) fn render_permission(&mut self) {
        let scope = self.click_scope();
        let p = &mut self.targets.agent.permission;
        if p.offered != scope {
            p.option.set_active(false);
            p.offered = scope;
        }
        p.option.set_visible(p.offered.is_some());
        if let Some(scope) = &p.offered {
            let target = scope.target();
            p.text.set_text(&format!(
                "Also click “{}” once if ChatGPT confirms it.\nForeground: {} · {} (may differ from share). Local scan includes overlaps. Keep mouse still after sending · 20 s limit.",
                target.label,target.window.app_id,target.window.title
            ));
        }
        if p.armed.is_some() {
            self.phase_chip.set_text("CLICK ARMED");
            self.step_detail_label
                .set_text("Waiting for the same target. Move the pointer or press Esc to cancel.");
        }
    }
    pub(in crate::app) fn arm_named_click(&mut self) {
        let scope = self.click_scope();
        let p = &mut self.targets.agent.permission;
        if p.option.is_active()
            && p.option.is_mapped()
            && scope == p.offered
            && let Some(scope) = scope
        {
            emit(Event::Review {
                action: Code::Click,
                state: Code::Waiting,
            });
            p.armed = Some(Armed::new(scope));
        }
    }
    pub(in crate::app) fn disarm_click(&mut self) {
        let p = &mut self.targets.agent.permission;
        if p.armed.take().is_some() {
            emit(Event::Review {
                action: Code::Click,
                state: Code::Revoked,
            });
        }
        p.option.set_active(false);
    }
    pub(super) fn poll_permission(&mut self) {
        let p = &self.targets.agent.permission;
        if let Some(a) = &p.armed
            && (!a.valid()
                || self.session.pending_model().is_none()
                || !self.actions_requested()
                || self.context_stale
                || !matches!(self.share, Share::Active(..)))
        {
            self.disarm_click();
            self.sync_widgets();
        }
    }
    pub(in crate::app) fn key_interrupt_click(&mut self) {
        if self.targets.agent.permission.armed.is_some() {
            self.disarm_click();
            self.sync_widgets();
        }
    }
    pub(in crate::app) fn take_named_click(&mut self) -> Option<Armed> {
        let armed = self.targets.agent.permission.armed.take()?;
        let matched = armed.valid()
            && armed.ready.try_recv().is_ok()
            && self.task().is_some_and(|t| armed.scope.matches(&t));
        if !matched {
            emit(Event::Review {
                action: Code::Click,
                state: Code::Revoked,
            });
        }
        matched.then_some(armed)
    }
}
