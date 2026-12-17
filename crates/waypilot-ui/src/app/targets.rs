mod agent;
mod navigation;
use super::{SessionPhase, Share, UiState, query_live_desktop_context, truncate_str};
use gtk4::{gdk, gio, glib, prelude::*};
use std::{cell::RefCell, rc::Rc, time::Duration};
use waypilot_core::snapshot::Proposal;
use waypilot_core::{annotations::Annotation, worker::Cancellation};
use waypilot_runtime::LocalLookup;
use waypilot_runtime::controls;

pub(super) struct TargetPanel {
    picture: gtk4::Picture,
    find: gtk4::Button,
    scroll: gtk4::Button,
    step: Option<(u64, usize, bool)>,
    search: Option<Search>,
    agent: agent::Panel,
    nav: navigation::Controls,
}

struct Search {
    target: LocalLookup,
    cancel: Cancellation,
    result: Option<Option<Annotation>>,
    review: Option<controls::Review>,
    running: bool,
    proposal: Option<Proposal>,
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl TargetPanel {
    pub(super) fn busy(&self) -> bool {
        self.agent.busy()
            || self
                .search
                .as_ref()
                .is_some_and(|s| s.running || s.review.is_some() || s.result.is_none())
    }
    pub(super) fn new(parent: &gtk4::Box) -> Self {
        let picture = gtk4::Picture::builder()
            .can_shrink(true)
            .visible(false)
            .build();
        picture.set_tooltip_text(Some(
            "Shared snapshot, not live video. Teal: matched label. Amber: estimated region.",
        ));
        let find = gtk4::Button::new();
        find.set_visible(false);
        find.set_tooltip_text(Some("Check the named app locally. This never identifies the portal window. An action needs separate approval."));
        let agent = agent::Panel::new(parent);
        parent.append(&picture);
        let scroll = gtk4::Button::new();
        scroll.set_visible(false);
        scroll.set_tooltip_text(Some("Review the focused app’s vertical scrollbar locally. No screenshot or provider request."));
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        find.set_hexpand(true);
        row.append(&find);
        row.append(&scroll);
        parent.append(&row);
        let nav = navigation::Controls::new(parent);
        Self {
            agent,
            nav,
            picture,
            find,
            scroll,
            step: None,
            search: None,
        }
    }
}

impl UiState {
    fn local_lookup(&self, scroll: bool) -> Option<LocalLookup> {
        let state = self.session.state();
        if self.context_stale
            || state.phase != SessionPhase::Guiding
            || !matches!(self.share, Share::Active(..))
        {
            return None;
        }
        let step = state
            .active_plan
            .as_ref()?
            .steps
            .get(state.current_step_idx)?;
        let label = if scroll {
            controls::SCROLL_LABEL
        } else {
            step.snapshot_target.as_ref()?.label.as_deref()?
        };
        LocalLookup::new(&self.context, label)
    }

    pub(super) fn render_targets(&mut self) -> Option<Annotation> {
        let scrolling = self
            .targets
            .search
            .as_ref()
            .is_some_and(|s| s.proposal == Some(Proposal::Scroll));
        let normal = self.local_lookup(false);
        let scroll_window = self.local_lookup(true);
        let lookup = if scrolling {
            scroll_window.as_ref()
        } else {
            normal.as_ref()
        };
        let state = self.session.state();
        let target = state
            .active_plan
            .as_ref()
            .filter(|_| {
                state.phase == SessionPhase::Guiding && matches!(self.share, Share::Active(..))
            })
            .and_then(|plan| plan.steps.get(state.current_step_idx))
            .and_then(|step| step.snapshot_target.as_ref());
        let key = (state.phase == SessionPhase::Guiding && matches!(self.share, Share::Active(..)))
            .then(|| (state.generation(), state.current_step_idx, target.is_some()));
        let proposed = target.and_then(|t| t.proposal.as_ref()).map(|p| match p {
            Proposal::Menus(_) => "Review menu navigation",
            Proposal::Press => "Review button",
            Proposal::Fill => "Review text entry",
            Proposal::Select => "Review selection",
            Proposal::Scroll => "Review scroll",
            Proposal::SetChecked(_) => "Review checkbox",
        });
        let more = self.layout.more.is_active();
        let eligible = self.actions_requested()
            && self.session.mode() == waypilot_runtime::Mode::Manual
            && !self.session.watching()
            && self.session.goal() == Some(self.entry.text().as_str());
        let panel = &mut self.targets;
        if panel.step != key {
            panel.step = key;
            panel.search = None;
            panel.picture.set_visible(target.is_some());
            if let Some(target) = target {
                let (w, h) = target.size();
                let bytes = glib::Bytes::from_owned(target.highlighted_rgb());
                let texture = gdk::MemoryTexture::new(
                    w as i32,
                    h as i32,
                    gdk::MemoryFormat::R8g8b8,
                    &bytes,
                    3 * w as usize,
                );
                panel.picture.set_paintable(Some(&texture));
            } else {
                panel.picture.set_paintable(None::<&gdk::Texture>);
            }
        }
        if panel
            .search
            .as_ref()
            .is_some_and(|s| s.cancel.check().is_err())
            || panel.search.as_ref().map(|s| &s.target) != lookup
            || (!eligible && panel.search.as_ref().is_some_and(|s| s.proposal.is_some()))
        {
            panel.search = None;
        }
        if !panel.agent.running() && !panel.search.as_ref().is_some_and(|s| s.running) {
            self.session.end_navigation();
        }
        panel.nav.render(panel.search.as_ref());
        panel.scroll.set_visible(
            more && eligible
                && self.session.goal().is_some()
                && scroll_window.is_some()
                && panel.search.is_none(),
        );
        if let Some(local) = &scroll_window {
            panel.scroll.set_label(&format!(
                "Scroll in {}…",
                truncate_str(&local.window.app_id, 18)
            ));
        }
        let lookup = if panel.search.is_none() {
            normal.as_ref()
        } else {
            lookup
        };
        panel.find.set_visible(
            lookup.is_some()
                && (panel.search.is_some() || more || (eligible && proposed.is_some())),
        );
        let target = lookup?;
        let action = format!(
            "Find “{}” in {} · {}",
            truncate_str(&target.label, 24),
            truncate_str(&target.window.app_id, 22),
            truncate_str(&target.window.title, 25)
        );
        let Some(search) = &panel.search else {
            if eligible && let Some(kind) = proposed {
                panel.find.set_label(&format!("{kind} · {action}"));
            } else {
                panel.find.set_label(&action);
            }
            panel.find.set_sensitive(true);
            return None;
        };
        panel.find.set_sensitive(false);
        if search.running {
            panel.find.set_label("Checking action · Esc stops");
            return None;
        }
        if search.review.is_some() {
            panel.find.set_label("Verified control · approval required");
            return search.result.clone().flatten();
        }
        match &search.result {
            None => panel
                .find
                .set_label("Checking accessible controls locally…"),
            Some(None) => panel.find.set_label(if scrolling {
                "No unique, visible vertical scrollbar"
            } else {
                "No unique accessible match · snapshot only"
            }),
            Some(Some(cue)) => {
                panel.find.set_label(if search.proposal.is_none() {
                    "Local accessibility match · highlighted for 3 seconds"
                } else {
                    "No eligible change · highlight only"
                });
                return Some(cue.clone());
            }
        }
        None
    }

    pub(super) fn connect_lookup(state: &Rc<RefCell<Self>>) {
        Self::connect_navigation(state);
        Self::connect_agent(state);
        let panel = &state.borrow().targets;
        use super::{Hud, trace_button};
        trace_button(&panel.find, Hud::Lookup);
        trace_button(&panel.scroll, Hud::Scroll);
        for (button, scrolling) in [(&panel.find, false), (&panel.scroll, true)] {
            let weak = Rc::downgrade(state);
            button.connect_clicked(move |_| {
                let Some(state) = weak.upgrade() else { return };
                let mut s = state.borrow_mut();
                s.check_shield();
                if s.targets.agent.busy() {
                    return;
                }
                let Some(target) = s.local_lookup(scrolling) else {
                    return;
                };
                let proposal = s.control_proposal(scrolling);
                if scrolling && proposal.is_none() {
                    return;
                }
                let cancel = Cancellation::default();
                s.status_notice = None;
                s.targets.search = Some(Search {
                    proposal: proposal.clone(),
                    review: None,
                    running: false,
                    target: target.clone(),
                    cancel: cancel.clone(),
                    result: None,
                });
                s.sync_widgets();
                let weak = weak.clone();
                glib::spawn_future_local(async move {
                    let worker = cancel.clone();
                    let result = gio::spawn_blocking(move || {
                        let current =
                            || LocalLookup::new(&query_live_desktop_context().ok()?, &target.label);
                        if current().as_ref() != Some(&target) {
                            return None;
                        }
                        let review = proposal.as_ref().and_then(|intent| {
                            controls::review(
                                &target.window,
                                &target.monitor,
                                &target.label,
                                intent,
                                &worker,
                            )
                        });
                        let cue = if let Some(ticket) = &review {
                            Annotation {
                                id: "action-preview".into(),
                                label: target.label.clone(),
                                target_bounds: ticket.bounds(),
                                confidence: 1.,
                                kind: waypilot_core::annotations::AnnotationKind::ActionPreview,
                            }
                        } else if scrolling {
                            return None;
                        } else {
                            target.search(&worker)?
                        };
                        (current().as_ref() == Some(&target)).then_some((cue, review))
                    })
                    .await
                    .ok()
                    .flatten();
                    {
                        let Some(state) = weak.upgrade() else { return };
                        let mut s = state.borrow_mut();
                        if cancel.check().is_err() {
                            return;
                        }
                        let Some(target) = s.local_lookup(scrolling) else {
                            return;
                        };
                        let (cue, review) = match result
                            .filter(|_| s.overlay.pin_to_monitor(&target.monitor.name))
                        {
                            Some((hit, review)) => (Some(hit), review),
                            None => (None, None),
                        };
                        if let Some(hit) = &cue {
                            s.dock.avoid_control(&target.monitor, hit.target_bounds);
                        }
                        if review.is_some()
                            && s.targets
                                .search
                                .as_ref()
                                .is_some_and(|s| s.proposal == Some(Proposal::Fill))
                        {
                            s.targets
                                .nav
                                .prepare_text(s.session.goal().unwrap_or_default());
                        }
                        if let Some(ticket) = &review
                            && !ticket.options().is_empty()
                        {
                            s.targets.nav.prepare_choices(
                                &ticket.options(),
                                s.session.goal().unwrap_or_default(),
                            );
                        }
                        if let Some(search) = &mut s.targets.search {
                            search.result = Some(cue);
                            search.review = review;
                        }
                        s.sync_widgets();
                    }
                    let reviewing = weak.upgrade().is_some_and(|st| {
                        st.borrow()
                            .targets
                            .search
                            .as_ref()
                            .is_some_and(|s| s.review.is_some())
                    });
                    glib::timeout_future(Duration::from_secs(if reviewing { 18 } else { 3 })).await;
                    if cancel.check().is_ok()
                        && let Some(state) = weak.upgrade()
                    {
                        let mut s = state.borrow_mut();
                        if !s
                            .targets
                            .search
                            .as_ref()
                            .is_some_and(|search| search.running)
                        {
                            s.targets.search = None;
                            s.sync_widgets();
                        }
                    }
                });
            });
        }
    }
}
