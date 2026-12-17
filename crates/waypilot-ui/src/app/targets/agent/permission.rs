//! A separate, unchecked one-click permission on the exact cloud preview.
//! Nothing from the provider can choose or widen the permission.

#[test]
fn revocation_is_scoped_to_the_failed_turn_and_does_not_authorize_input() {
    let reason = Revocation {
        generation: 2,
        code: Code::Cursor,
    };
    assert!(reason.message(2).unwrap().contains("pointer"));
    assert!(reason.message(3).is_none());
    assert_ne!(
        reason.message(2),
        Revocation {
            generation: 2,
            code: Code::Focus
        }
        .message(2)
    );
}

use super::super::navigation::checked_focus;
use super::{Share, UiState};
use gtk4::prelude::*;
use std::{
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};
use waypilot_core::{
    diagnostics::{Code, Event, emit},
    worker::Cancellation,
};
use waypilot_runtime::agent::ClickScope;

struct Revocation {
    generation: u64,
    code: Code,
}
impl Revocation {
    fn message(&self, generation: u64) -> Option<&'static str> {
        if generation != self.generation {
            return None;
        }
        Some(match self.code {
            Code::Cursor => "The pointer moved.",
            Code::CursorUnavailable => "Could not verify the pointer position.",
            Code::Focus => "The foreground window changed or lost focus.",
            Code::Identity => "Could not verify the same window and monitor.",
            Code::DesktopEvent => "The desktop changed while waiting.",
            Code::Expired => "The 20-second permission expired.",
            Code::HudKey => "A key was pressed in Waypilot.",
            Code::ScopeMismatch => "The proposed action did not match the permission.",
            Code::GuardNotReady => "The foreground check was not ready.",
            Code::Unavailable => "Hyprland did not confirm the desktop state.",
            _ => "The request was interrupted.",
        })
    }
}

pub(super) struct Permission {
    revoked: Option<Revocation>,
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
    failure: Arc<OnceLock<Code>>,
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
        let failure = Arc::new(OnceLock::new());
        let cause = failure.clone();
        std::thread::spawn(move || {
            let result = checked_focus(&target).and_then(|check| {
                while token.check().is_ok() && Instant::now() < until {
                    check()?;
                    if matches!(tx.try_send(()), Err(mpsc::TrySendError::Disconnected(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(())
            });
            if let Err(reason) = result {
                let _ = cause.set(reason);
            }
            token.cancel();
        });
        Self {
            scope,
            until,
            stop,
            ready,
            failure,
        }
    }
    pub(super) fn blocker(&self) -> Option<Code> {
        self.failure.get().copied().or_else(|| {
            if Instant::now() >= self.until {
                Some(Code::Expired)
            } else if self.stop.check().is_err() {
                Some(Code::Cancelled)
            } else {
                None
            }
        })
    }
    pub(super) fn valid(&self) -> bool {
        self.blocker().is_none()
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
            revoked: None,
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
    pub(in crate::app) fn click_armed(&self) -> bool {
        self.targets.agent.permission.armed.is_some()
    }

    pub(super) fn permission_notice(&self) -> Option<&'static str> {
        self.targets
            .agent
            .permission
            .revoked
            .as_ref()?
            .message(self.session.state().generation())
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
        } else if self.session.pending_model().is_some()
            && let Some(reason) = self.permission_notice()
        {
            self.phase_chip.set_text("CLICK CANCELLED");
            self.step_detail_label.set_text(&format!(
                "{reason} No click will run automatically. Waiting for the answer…"
            ));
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
            p.revoked = None;
            p.armed = Some(Armed::new(scope));
        }
    }
    pub(in crate::app) fn disarm_click(&mut self, reason: Code) {
        let p = &mut self.targets.agent.permission;
        if let Some(armed) = p.armed.take() {
            let reason = armed.blocker().unwrap_or(reason);
            p.revoked = Some(Revocation {
                generation: self.session.state().generation(),
                code: reason,
            });
            emit(Event::Blocker { reason });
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
            self.disarm_click(Code::Interrupted);
            self.sync_widgets();
        }
    }
    pub(in crate::app) fn key_interrupt_click(&mut self) {
        if self.targets.agent.permission.armed.is_some() {
            self.disarm_click(Code::HudKey);
            self.sync_widgets();
        }
    }
    pub(in crate::app) fn take_named_click(&mut self) -> Option<Armed> {
        let armed = self.targets.agent.permission.armed.as_ref()?;
        if !armed.valid() || armed.ready.try_recv().is_err() {
            self.disarm_click(Code::GuardNotReady);
            return None;
        }
        if !self.task().is_some_and(|t| armed.scope.matches(&t)) {
            self.disarm_click(Code::ScopeMismatch);
            return None;
        }
        self.targets.agent.permission.armed.take()
    }
}
