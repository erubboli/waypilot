//! Explicit, process-lifetime portal bindings. Never write compositor settings.
use super::{ControlCommand, UiState};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
use futures_channel::oneshot;
use futures_util::{FutureExt, StreamExt, select_biased};
use gtk4::{glib, prelude::*};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

const ACTIONS: [(&str, &str, &str); 3] = [
    ("toggle-hud", "Tuck or restore Waypilot", "CTRL+ALT+w"),
    ("continue", "Continue the current walkthrough", "CTRL+ALT+n"),
    (
        "stop",
        "Emergency stop and revoke sharing",
        "CTRL+ALT+Escape",
    ),
];
fn event(expected: &str, actual: &str, id: &str) -> Option<ControlCommand> {
    if actual != expected {
        return None;
    }
    match id {
        "toggle-hud" => Some(ControlCommand::ToggleHud),
        "continue" => Some(ControlCommand::Continue),
        "stop" => Some(ControlCommand::Stop),
        _ => None,
    }
}
fn describe(keys: &[Shortcut]) -> String {
    ACTIONS
        .iter()
        .map(|(id, _, _)| {
            let trigger = keys
                .iter()
                .find(|s| s.id() == *id)
                .map(Shortcut::trigger_description)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("no key reported");
            format!("{id}: {trigger}")
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

async fn listen(
    state: Weak<RefCell<UiState>>,
    status: gtk4::Label,
    stop: oneshot::Receiver<()>,
) -> Result<(), ashpd::Error> {
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session().await?;
    // ashpd exposes the D-Bus object path through Session's Serialize impl.
    let path = serde_json::to_value(&session)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned));
    let task = async {
        let Some(path) = path else {
            return Ok(());
        };
        let mut activated = portal.receive_activated().await?.fuse();
        let mut changed = portal.receive_shortcuts_changed().await?.fuse();
        let mut closed = session.receive_closed().await?.fuse();
        let keys = ACTIONS
            .map(|(id, description, key)| NewShortcut::new(id, description).preferred_trigger(key));
        let response = portal
            .bind_shortcuts(&session, &keys, None)
            .await?
            .response()?;
        status.set_text(&describe(response.shortcuts()));
        loop {
            select_biased! {
                _=closed.next()=>break,
                entry=changed.next()=>{
                    let Some(entry)=entry else{break;};
                    if entry.session_handle().as_str()==path {status.set_text(&describe(entry.shortcuts()));}
                },
                key=activated.next()=>{
                    let Some(key)=key else{break;};
                    let Some(state)=state.upgrade() else{break;};
                    if let Some(cmd)=event(&path,key.session_handle().as_str(),key.shortcut_id()){
                        state.borrow_mut().shortcut(cmd);
                    }
                },
            }
        }
        Ok(())
    };
    let result = select_biased! {_=stop.fuse()=>Ok(()), result=task.fuse()=>result};
    let _ = session.close().await;
    result
}

pub(super) fn install(state: &Rc<RefCell<UiState>>) {
    let panel = &state.borrow().shortcuts_box;
    let toggle = gtk4::Button::with_label("Enable global shortcuts…");
    let status = gtk4::Label::builder()
        .wrap(true)
        .xalign(0.)
        .max_width_chars(68)
        .build();
    status.add_css_class("wp-drawer-detail");
    panel.append(&toggle);
    panel.append(&status);
    let state = Rc::downgrade(state);
    let stop = Rc::new(RefCell::new(None::<oneshot::Sender<()>>));
    super::trace_button(&toggle, super::Hud::Shortcuts);
    toggle.connect_clicked(move |button| {
        if let Some(sender) = stop.borrow_mut().take() {
            button.set_sensitive(false);
            let _ = sender.send(());
            return;
        }
        let (tx, rx) = oneshot::channel();
        *stop.borrow_mut() = Some(tx);
        button.set_label("Disable global shortcuts");
        status.set_text("Waiting for desktop shortcut permission…");
        let (stop, state, button, status) = (
            stop.clone(),
            state.clone(),
            button.downgrade(),
            status.clone(),
        );
        glib::spawn_future_local(async move {
            let result = listen(state, status.clone(), rx).await;
            stop.borrow_mut().take();
            if let Some(button) = button.upgrade() {
                button.set_sensitive(true);
                button.set_label("Enable global shortcuts…");
                status.set_text(if result.is_err() {
                    "Portal unavailable or declined. Use waypilot toggle-hud, continue or stop."
                } else {
                    "Global shortcuts off"
                });
            }
        });
    });
}

impl UiState {
    pub(super) fn shortcut(&mut self, cmd: ControlCommand) {
        match cmd {
            ControlCommand::Stop => self.trigger_emergency_stop(),
            ControlCommand::ToggleHud => {
                self.dock.change(false, self.share.running());
                self.render_walkthrough();
            }
            ControlCommand::Continue => self.follow(waypilot_runtime::Feedback::Continue),
            _ => (),
        }
    }
}

#[cfg(test)]
#[test]
fn shortcuts_are_session_scoped_and_cannot_approve_frames() {
    assert_eq!(event("/our", "/other", "continue"), None);
    for id in ["send", "approve", "share", "toggle_demo"] {
        assert_eq!(event("/our", "/our", id), None);
    }
    assert_eq!(event("/our", "/our", "stop"), Some(ControlCommand::Stop));
    assert_eq!(
        event("/our", "/our", "continue"),
        Some(ControlCommand::Continue)
    );
    assert_eq!(
        event("/our", "/our", "toggle-hud"),
        Some(ControlCommand::ToggleHud)
    );
}
