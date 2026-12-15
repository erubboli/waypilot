//! Manual portal diagnostic, deliberately separate from region-based OCR.
use super::{SessionPhase, UiState};
use futures_channel::oneshot;
use gtk4::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc};
use waypilot_perception::portal::with_window;

#[derive(Default)]
pub(super) enum ShareTest {
    #[default]
    Idle,
    Selecting(oneshot::Sender<()>),
    Active(oneshot::Sender<()>),
    Closing,
}

impl ShareTest {
    pub(super) fn running(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(super) fn stop(&mut self) {
        if self.running()
            && let Self::Selecting(tx) | Self::Active(tx) = std::mem::replace(self, Self::Closing)
        {
            let _ = tx.send(());
        }
    }

    fn activate(&mut self) {
        if let Self::Selecting(sender) = std::mem::take(self) {
            *self = Self::Active(sender);
        } else {
            *self = Self::Closing;
        }
    }
}

impl UiState {
    pub(super) fn render_share(&self) {
        let blocked = self.context_stale
            || matches!(
                self.session.state().phase,
                SessionPhase::ShieldPaused { .. }
            );
        let (label, enabled) = match &self.share {
            ShareTest::Idle => ("Test share", !blocked),
            ShareTest::Selecting(_) => ("Cancel picker", true),
            ShareTest::Active(_) => ("Sharing · Stop sharing", true),
            ShareTest::Closing => ("Closing…", false),
        };
        self.share_btn.set_label(label);
        self.share_btn.set_sensitive(enabled);
        if matches!(self.share, ShareTest::Active(_)) {
            self.share_btn.add_css_class("wp-action-btn");
        } else {
            self.share_btn.remove_css_class("wp-action-btn");
        }
    }

    pub(super) fn toggle_share(state: &Rc<RefCell<Self>>) {
        let mut s = state.borrow_mut();
        if s.share.running() {
            s.share.stop();
            s.sync_widgets();
            return;
        }
        s.check_shield();
        if s.force_demo
            || s.context_stale
            || matches!(s.session.state().phase, SessionPhase::ShieldPaused { .. })
        {
            return;
        }
        s.session.clear_annotations();
        s.status_notice = None;
        let (tx, rx) = oneshot::channel();
        s.share = ShareTest::Selecting(tx);
        s.sync_widgets();
        let state = Rc::downgrade(state);
        glib::spawn_future_local(async move {
            let result = with_window(
                async {
                    let _ = rx.await;
                },
                |fd, _node| async {
                    if let Some(st) = state.upgrade() {
                        let mut s = st.borrow_mut();
                        s.share.activate();
                        if matches!(s.share, ShareTest::Active(_)) {
                            s.session.sharing_started();
                        }
                        s.sync_widgets();
                    }
                    // Hold the authorized remote without opening a frame consumer.
                    let _remote = fd;
                    std::future::pending::<()>().await;
                },
            )
            .await;
            if let Some(st) = state.upgrade() {
                let mut s = st.borrow_mut();
                s.share = ShareTest::Idle;
                s.session.sharing_ended();
                s.status_notice = Some(match result {
                    Ok(()) => "Share test ended. No frames read.".into(),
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
    fn stop_interrupts_picker_and_active_session() {
        for active in [false, true] {
            let (tx, mut rx) = oneshot::channel();
            let mut share = ShareTest::Selecting(tx);
            if active {
                share.activate();
            }
            assert_eq!(rx.try_recv(), Ok(None));
            share.stop();
            assert_eq!(rx.try_recv(), Ok(Some(())));
            share.activate();
            assert!(matches!(share, ShareTest::Closing));
        }
    }
}
