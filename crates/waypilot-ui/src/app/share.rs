//! Portal sharing never falls back to a composited screen region.
use super::{SessionPhase, UiState};
use futures_channel::oneshot;
use gtk4::{glib, prelude::*};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
use waypilot_perception::{
    pipewire::{StreamError, WindowStream},
    portal::with_window,
};

#[derive(Default)]
pub(super) enum Share {
    #[default]
    Region,
    Selecting(oneshot::Sender<()>),
    Active(oneshot::Sender<()>, WindowStream),
    Closing,
    Ended,
}

impl Share {
    pub(super) fn running(&self) -> bool {
        matches!(self, Self::Selecting(_) | Self::Active(..) | Self::Closing)
    }

    fn stop(&mut self) {
        if self.running()
            && let Self::Selecting(tx) | Self::Active(tx, _) =
                std::mem::replace(self, Self::Closing)
        {
            let _ = tx.send(());
        }
    }
}

// The portal can revoke the grant independently of the HUD. Stop the worker
// and invalidate its OCR results before awaiting the D-Bus close response.
struct Grant(Weak<RefCell<UiState>>);
impl Drop for Grant {
    fn drop(&mut self) {
        if let Some(st) = self.0.upgrade() {
            let mut s = st.borrow_mut();
            s.stop_share();
            s.sync_widgets();
        }
    }
}

impl UiState {
    pub(super) fn verify_shared_source(&mut self) {
        if let Share::Active(_, stream) = &self.share {
            stream.verify_source();
            // Cancel pending work; a surviving grant may keep text-only guidance.
            let interrupted = self.session.watching() || self.session.pending_model().is_some();
            self.session.recheck_shared();
            self.status_notice = (interrupted && self.session.goal().is_some()).then(||"A window closed. Pending capture cancelled. Press Continue to retry on the shared window.".into());
        }
    }

    pub(super) fn stop_share(&mut self) {
        // Close completion and Grant::drop can both arrive after a manual
        // stop. Don't clear a newly entered local search a second time.
        if matches!(self.share, Share::Selecting(_) | Share::Active(..)) {
            self.share.stop();
            self.entry.set_text("");
            self.session.sharing_ended();
        }
    }

    pub(super) fn render_share(&self) {
        let blocked = self.context_stale
            || matches!(
                self.session.state().phase,
                SessionPhase::ShieldPaused { .. }
            );
        let (label, enabled) = match &self.share {
            Share::Region | Share::Ended => ("Share window", !blocked),
            Share::Selecting(_) => ("Cancel picker", true),
            Share::Active(..) => ("Stop sharing", true),
            Share::Closing => ("Closing…", false),
        };
        let active = matches!(self.share, Share::Active(..));
        let ask = (self.codex || self.ollama_model.is_some()) && active;
        let preview = active
            && self.codex
            && self.session.mode() != waypilot_runtime::Mode::Continuous
            && self.session.awaiting_approval();
        self.retake.set_visible(preview);
        self.retake.set_sensitive(!blocked);
        self.cloud_consent.set_visible(preview);
        self.cloud_preview.set_visible(preview);
        self.cloud_consent.set_sensitive(!blocked);
        let can_submit = !self.session.pointer_pending()
            && !self.session.watching()
            && self.session.pending_model().is_none();
        self.entry.set_editable(can_submit);
        self.locate_btn.set_sensitive(can_submit);
        if !preview {
            self.cloud_preview
                .set_paintable(None::<&gtk4::gdk::Texture>);
        }
        self.locate_btn.set_label(if self.needs_ai_share() {
            "Share window ↵"
        } else if active && self.codex {
            "Preview request ↵"
        } else if ask {
            "Ask Ollama ↵"
        } else if self.pointer_enabled() {
            "Review ↵"
        } else {
            "Locate ↵"
        });
        self.entry
            .set_placeholder_text(Some(if self.needs_ai_share() {
                "Describe your goal, then share the app…"
            } else if ask {
                "Ask about the shared window…"
            } else if self.pointer_enabled() {
                "Try “increase zoom to 150%” or a visible label…"
            } else {
                "Locate button, menu, or text on screen…"
            }));
        self.share_btn.set_label(label);
        self.share_btn.set_sensitive(enabled);
        if matches!(self.share, Share::Active(..)) {
            self.share_btn.add_css_class("wp-action-btn");
        } else {
            self.share_btn.remove_css_class("wp-action-btn");
        }
    }

    fn needs_ai_share(&self) -> bool {
        (self.codex || self.ollama_model.is_some())
            && !self.pointer_enabled()
            && !self.force_demo
            && self.session.state().loaded_screenshot_path.is_none()
            && !self.share.running()
    }
    pub(super) fn trace_submission(&self, query: &str, scan: bool) {
        use super::{Route, diagnostics};
        if !diagnostics::enabled() {
            return;
        }
        let active = matches!(self.share, Share::Active(..));
        let allowed = !self.context_stale
            && !matches!(
                self.session.state().phase,
                SessionPhase::ShieldPaused { .. }
            )
            && self
                .context
                .active_window
                .iter()
                .chain(self.selected_window().iter())
                .all(|win| self.shield.evaluate_window(win).is_allowed());
        let route = if !allowed || matches!(self.share, Share::Selecting(_) | Share::Closing) {
            Route::Unavailable
        } else if !scan && self.needs_ai_share() {
            Route::SharePicker
        } else if active && !scan && self.codex {
            Route::ChatGptPreview
        } else if active && !scan && self.ollama_model.is_some() {
            Route::Ollama
        } else if active {
            Route::SharedOcr
        } else if self.force_demo {
            Route::Demo
        } else if self.session.state().loaded_screenshot_path.is_some() {
            Route::Screenshot
        } else if self.pointer_enabled() {
            Route::LocalPointer
        } else {
            Route::LocalOcr
        };
        diagnostics::submitted(route, query, allowed);
    }
    pub(super) fn submit(state: &Rc<RefCell<Self>>, query: &str) {
        if state.borrow().targets.busy()
            || (state.borrow().run_available() && !state.borrow().layout.more.is_active())
        {
            return;
        }
        state.borrow().layout.more.set_active(false);
        state.borrow().trace_submission(query, false);
        if state.borrow().needs_ai_share() {
            Self::toggle_share(state);
            return;
        }
        state.borrow_mut().submit_prompt(query);
    }
    fn submit_prompt(&mut self, query: &str) {
        if matches!(self.share, Share::Selecting(_) | Share::Closing) {
            return;
        }
        if !self.codex
            && self.ollama_model.is_none()
            && matches!(self.share, Share::Active(..))
            && matches!(
                waypilot_runtime::LocalRequest::parse(query),
                waypilot_runtime::LocalRequest::ZoomTo(_)
                    | waypilot_runtime::LocalRequest::UnsupportedZoom
            )
        {
            self.check_shield();
            self.session.sharing_started();
            self.status_notice = Some(
                if self.pointer.is_some() {
                    "Zoom is a local task. Stop sharing and select Local pointer to review it."
                } else {
                    "Local pointer is unavailable. Window sharing alone cannot authorize input."
                }
                .into(),
            );
            self.sync_widgets();
            return;
        }
        if (!self.codex && self.ollama_model.is_none()) || !matches!(self.share, Share::Active(..))
        {
            return self.execute_grounded_query(query);
        }
        if self.context_stale
            || query.trim().is_empty()
            || self.session.watching()
            || self.session.pending_model().is_some()
        {
            return;
        }
        self.ask_window(waypilot_runtime::Prompt::New(query.into()));
    }

    pub(super) fn ask_window(&mut self, prompt: waypilot_runtime::Prompt) {
        self.check_shield();
        if let Share::Active(_, stream) = &self.share {
            let provider = if self.codex {
                waypilot_runtime::Request::Codex(Default::default())
            } else if let Some(model) = &self.ollama_model {
                waypilot_runtime::Request::Ollama(model.clone())
            } else {
                return;
            };
            self.status_notice = None;
            match stream.snapshot() {
                Ok(sample) => self.session.ask_shared(provider, prompt, sample),
                Err(err) => self.status_notice = Some(err.to_string()),
            }
        }
        self.sync_widgets();
    }

    pub(super) fn scan_shared(&mut self, query: &str) {
        let Share::Active(_, stream) = &self.share else {
            return;
        };
        match stream.snapshot() {
            Ok(sample) => self.session.inspect_shared(query.into(), sample),
            Err(err) => self.status_notice = Some(err.to_string()),
        }
        self.sync_widgets();
    }

    pub(super) fn toggle_share(state: &Rc<RefCell<Self>>) {
        let mut s = state.borrow_mut();
        if s.share.running() {
            s.stop_share();
            s.sync_widgets();
            return;
        }
        s.check_shield();
        if s.force_demo
            || s.pointer_enabled()
            || s.context_stale
            || matches!(s.session.state().phase, SessionPhase::ShieldPaused { .. })
        {
            return;
        }
        s.session.set_screenshot(None);
        s.status_notice = None;
        let (tx, rx) = oneshot::channel();
        s.share = Share::Selecting(tx);
        s.sync_widgets();
        let state = Rc::downgrade(state);
        glib::spawn_future_local(async move {
            let weak = state.clone();
            let result = with_window(
                async {
                    let _ = rx.await;
                },
                move |fd, node| async move {
                    let _grant = Grant(weak.clone());
                    let finished = {
                        let Some(st) = weak.upgrade() else {
                            return Ok(());
                        };
                        let mut s = st.borrow_mut();
                        s.check_shield();
                        let Share::Selecting(tx) = std::mem::replace(&mut s.share, Share::Closing)
                        else {
                            return Ok(());
                        };
                        let (stream, finished) = WindowStream::open(fd, node);
                        s.share = Share::Active(tx, stream);
                        s.session.sharing_started();
                        s.sync_widgets();
                        finished
                    };
                    finished.await.unwrap_or(Err(StreamError::Disconnected))
                },
            )
            .await;
            if let Some(st) = state.upgrade() {
                let mut s = st.borrow_mut();
                s.stop_share();
                s.share = Share::Ended;
                s.status_notice = Some(match result {
                    Ok(()) => "Window sharing ended. Share again or select region mode.".into(),
                    Err(err) => err.to_string(),
                });
                s.sync_widgets();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_picker_never_restores_region_mode() {
        let (tx, mut rx) = oneshot::channel();
        let mut share = Share::Selecting(tx);
        share.stop();
        assert_eq!(rx.try_recv(), Ok(Some(())));
        assert!(matches!(share, Share::Closing));
        let mut ended = Share::Ended;
        ended.stop();
        assert!(matches!(ended, Share::Ended));
    }
}
