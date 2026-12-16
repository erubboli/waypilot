use super::{Proposal, Search, UiState, controls, query_live_desktop_context};
use gtk4::{gio, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};
use waypilot_core::worker::Cancellation;
use waypilot_hyprland::ipc::{
    parse_active_window_json, resolve_hyprland_sockets, send_socket_request,
};
use waypilot_runtime::menus;
use waypilot_runtime::{LocalLookup, Mode};

pub(super) struct Controls {
    card: gtk4::Box,
    text: gtk4::Label,
    approve: gtk4::Button,
    skip: gtk4::Button,
}
impl Controls {
    pub(super) fn new(parent: &gtk4::Box) -> Self {
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 5);
        let text = gtk4::Label::builder()
            .wrap(true)
            .max_width_chars(68)
            .xalign(0.)
            .build();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let approve = gtk4::Button::with_label("Open menus once");
        let skip = gtk4::Button::with_label("Skip");
        approve.add_css_class("wp-action-btn");
        row.append(&approve);
        row.append(&skip);
        card.append(&text);
        card.append(&row);
        card.set_visible(false);
        parent.append(&card);
        Self {
            card,
            text,
            approve,
            skip,
        }
    }
    pub(super) fn render(&self, search: Option<&Search>) {
        let Some(search) = search.filter(|s| s.review.is_some() || s.running) else {
            self.card.set_visible(false);
            self.text.set_text("");
            return;
        };
        let win = &search.target.window;
        let label = &search.target.label;
        let (summary, approve) = match &search.proposal {
            Some(Proposal::Menus(path)) => (
                format!(
                    "{} · Expand menus only, stop before commands.",
                    path.join(" → ")
                ),
                "Open menus once",
            ),
            Some(Proposal::Press) => (format!("Press “{label}” once."), "Press button once"),
            Some(Proposal::SetChecked(true)) => {
                (format!("“{label}” · unchecked → checked"), "Check once")
            }
            Some(Proposal::SetChecked(false)) => {
                (format!("“{label}” · checked → unchecked"), "Uncheck once")
            }
            None => {
                self.card.set_visible(false);
                return;
            }
        };
        self.approve.set_label(approve);
        self.text.set_text(&format!(
            "{} · {} · {}\n{}",
            win.app_id, win.title, win.address, summary
        ));
        self.approve.set_visible(!search.running);
        self.skip.set_label(if search.running {
            "Stop action"
        } else {
            "Skip"
        });
        self.card.set_visible(true);
    }
}

#[derive(serde::Deserialize)]
struct Point {
    x: f64,
    y: f64,
}
impl Point {
    fn near(&self, p: &Self) -> bool {
        (self.x - p.x).hypot(self.y - p.y) <= 12.
    }
}

fn execute(
    target: LocalLookup,
    review: controls::Review,
    cancel: Cancellation,
) -> controls::Outcome {
    let Ok((socket, _)) = resolve_hyprland_sockets() else {
        return controls::Outcome::Stopped;
    };
    let cursor =
        || serde_json::from_str::<Point>(&send_socket_request(&socket, "j/cursorpos").ok()?).ok();
    let Some(origin) = cursor() else {
        return controls::Outcome::Stopped;
    };
    review.execute(&cancel, || {
        let current = query_live_desktop_context()
            .ok()
            .and_then(|ctx| LocalLookup::new(&ctx, &target.label));
        current.as_ref() == Some(&target)
            && cursor().is_some_and(|p| p.near(&origin))
            && send_socket_request(&socket, "j/activewindow")
                .ok()
                .and_then(|json| parse_active_window_json(&json).ok().flatten())
                .as_ref()
                == Some(&target.window)
    })
}

impl UiState {
    pub(super) fn control_proposal(&self) -> Option<Proposal> {
        if self.session.mode() != Mode::Manual
            || self.session.watching()
            || self.session.goal() != Some(self.entry.text().as_str())
        {
            return None;
        }
        let state = self.session.state();
        state
            .active_plan
            .as_ref()
            .and_then(|p| p.steps.get(state.current_step_idx))
            .and_then(|s| s.snapshot_target.as_ref())
            .and_then(|target| target.proposal.clone())
    }
    pub(in crate::app) fn cancel_navigation(&mut self) {
        if self
            .targets
            .search
            .as_ref()
            .is_some_and(|s| s.running || s.review.is_some())
        {
            self.targets.search = None;
            self.session.end_navigation();
            self.sync_widgets();
        }
    }
    pub(super) fn connect_navigation(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        let weak = Rc::downgrade(state);
        s.targets.nav.skip.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                st.borrow_mut().cancel_navigation();
            }
        });
        let weak = Rc::downgrade(state);
        s.targets.nav.approve.connect_clicked(move |_| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let mut s = state.borrow_mut();
            s.check_shield();
            let Some(target) = s.local_lookup() else {
                s.cancel_navigation();
                return;
            };
            let proposal = s.control_proposal();
            if proposal.is_none()
                || !s.targets.search.as_ref().is_some_and(|search| {
                    search.target == target && search.proposal == proposal && search.review.is_some()
                })
            {
                s.cancel_navigation();
                return;
            }
            let Some(search) = s.targets.search.as_mut() else {
                return;
            };
            let Some(ticket) = search.review.take() else {
                return;
            };
            search.running = true;
            let token = search.cancel.clone();
            if !s.session.begin_navigation(token.clone()) {
                s.cancel_navigation();
                return;
            }
            s.sync_widgets();
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                let worker = token.clone();
                let outcome = gio::spawn_blocking(move || execute(target, ticket, worker))
                    .await
                    .unwrap_or(controls::Outcome::Unverified);
                if token.check().is_err() {
                    return;
                }
                let Some(st) = weak.upgrade() else {
                    return;
                };
                let mut s = st.borrow_mut();
                s.targets.search = None;
                s.session.end_navigation();
                s.status_notice = Some(match outcome {
                    controls::Outcome::Checked(value)=>format!("Verified: checkbox is {}.",if value {"checked"} else {"unchecked"}),
                    controls::Outcome::ButtonChanged=>"Pressed once. The button is now disabled. Use Continue to check the result.".into(),
                    controls::Outcome::Menu(menus::Outcome::Opened(count)) => {
                        format!("Menus opened: {count}. Use Continue to check the new view.")
                    }
                    controls::Outcome::Menu(menus::Outcome::StoppedBeforeCommand(count)) => format!(
                        "Menus opened: {count}. Stopped before a command or unverified item."
                    ),
                    controls::Outcome::Stopped | controls::Outcome::Menu(menus::Outcome::Stopped) => {
                        "Stopped. The window, control state or focus may have changed.".into()
                    }
                    controls::Outcome::Unverified | controls::Outcome::Menu(menus::Outcome::Unverified) => {
                        "Result unconfirmed. No retry was sent. Use Continue to check the current view.".into()
                    }
                });
                s.sync_widgets();
            });
        });
    }
}

#[test]
fn navigation_yields_to_pointer_motion() {
    let start = Point { x: -10., y: 10. };
    assert!(start.near(&Point { x: 2., y: 10. }));
    assert!(!start.near(&Point { x: 2., y: 11. }));
}
