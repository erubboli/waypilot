//! Foreground, single-use semantic actions. A proposal only identifies a candidate;
//! the live application must independently expose the exact role, state and name.
use super::{
    Connection, LogicalRect, MAX_DEPTH, MAX_NODES, MonitorInfo, ObjectRefExt, ObjectRefOwned, Role,
    State, WindowInfo, connect, extents, menus, project, resolve, visible,
};
mod entry;
use crate::Cancellation;
pub use entry::valid_input;
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};
use waypilot_core::{policy::SensitiveShield, snapshot::Proposal};

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Menu(menus::Outcome),
    Checked(bool),
    ButtonChanged,
    Inserted(i32),
    Stopped,
    Unverified,
}

// Closed list for the initial native-control backend. Never match substrings or
// infer safety from the model's description of a control.
pub fn allowed_control(label: &str, proposal: &Proposal) -> bool {
    let name = label.to_ascii_lowercase();
    match proposal {
        Proposal::Press => matches!(
            name.as_str(),
            "preview"
                | "print preview"
                | "zoom in"
                | "zoom out"
                | "actual size"
                | "fit to window"
                | "find"
                | "find next"
                | "search"
                | "preferences"
                | "settings"
                | "show details"
                | "hide details"
                | "help"
        ),
        Proposal::SetChecked(_) => matches!(
            name.as_str(),
            "word wrap"
                | "wrap text"
                | "wrap lines"
                | "show line numbers"
                | "line numbers"
                | "show grid"
                | "snap to grid"
                | "show ruler"
                | "show rulers"
                | "show status bar"
                | "show toolbar"
                | "show sidebar"
                | "match case"
                | "case sensitive"
                | "whole words only"
        ),
        Proposal::Fill => matches!(
            name.as_str(),
            "find" | "filter" | "search" | "find text" | "search text" | "filter text"
        ),
        Proposal::Menus(_) => false,
    }
}

#[derive(PartialEq)]
struct Match {
    root: ObjectRefOwned,
    node: ObjectRefOwned,
    bounds: LogicalRect,
    action: Option<String>,
    role: Role,
}

struct Single {
    bus: Connection,
    win: WindowInfo,
    mon: MonitorInfo,
    label: String,
    proposal: Proposal,
    verified: Match,
    created: Instant,
}

enum Ticket {
    Menu(menus::Review),
    Single(Single),
}
pub struct Review(Ticket);

async fn locate(
    bus: &Connection,
    win: &WindowInfo,
    mon: &MonitorInfo,
    label: &str,
    proposal: &Proposal,
) -> Option<Match> {
    if !allowed_control(label, proposal)
        || (matches!(proposal, Proposal::Fill) && !entry::permitted_app(&win.app_id))
        || win.xwayland
        || win.pid.is_none_or(|p| p <= 0)
        || win.address.is_empty()
        || win.title.trim().is_empty()
        || win.monitor_id != Some(mon.id)
        || !mon.focused
        || win.workspace.id != mon.active_workspace.id
        || !SensitiveShield::default().evaluate_window(win).is_allowed()
    {
        return None;
    }
    let root = resolve(bus, win).await.ok()??;
    let mut queue = VecDeque::from([(root.clone(), 0)]);
    let mut seen = HashSet::new();
    let mut found = None;
    while let Some((node, depth)) = queue.pop_front() {
        if depth >= MAX_DEPTH
            || !seen.insert(node.path_as_str().to_owned())
            || seen.len() > MAX_NODES
        {
            return None;
        }
        let p = node.as_accessible_proxy(bus).await.ok()?;
        let role = p.get_role().await.ok()?;
        // Do not traverse web content, menus, editable documents or other
        // embedded application subtrees to find something that happens to match.
        if matches!(
            role,
            Role::Frame
                | Role::Window
                | Role::Dialog
                | Role::Panel
                | Role::Filler
                | Role::RootPane
                | Role::LayeredPane
                | Role::Section
                | Role::SplitPane
                | Role::ToolBar
                | Role::ScrollPane
                | Role::Viewport
                | Role::PageTabList
                | Role::PageTab
                | Role::OptionPane
        ) {
            if !visible(p.get_state().await.ok()?) {
                continue;
            }
            for child in menus::children(bus, &node).await? {
                queue.push_back((child, depth + 1));
            }
            if seen.len() + queue.len() > MAX_NODES {
                return None;
            }
            continue;
        }
        if !matches!(
            role,
            Role::Button
                | Role::CheckBox
                | Role::ToggleButton
                | Role::RadioButton
                | Role::PushButtonMenu
                | Role::Entry
                | Role::Text
        ) || !p.name().await.ok()?.trim().eq_ignore_ascii_case(label)
        {
            continue;
        }
        let states = p.get_state().await.ok()?;
        if !visible(states) {
            continue;
        }
        if found.replace(node).is_some() {
            return None;
        }
    }
    // A scan may take hundreds of milliseconds. Read the candidate again only
    // after ruling out duplicates, not from the beginning of the traversal.
    let node = found?;
    let p = node.as_accessible_proxy(bus).await.ok()?;
    let (Ok(role), Ok(states), Ok(current)) =
        futures_util::join!(p.get_role(), p.get_state(), p.name())
    else {
        return None;
    };
    if !current.trim().eq_ignore_ascii_case(label)
        || !visible(states)
        || !states.contains(State::Enabled)
        || !states.contains(State::Sensitive)
        || states.contains(State::Indeterminate)
        || states.contains(State::HasPopup)
        || states.contains(State::Pressed)
    {
        return None;
    }
    let action = if matches!(proposal, Proposal::Fill) {
        if !entry::editable(role, states) || !entry::empty(bus, &node).await {
            return None;
        }
        None
    } else {
        let (_, action) = menus::single_action(bus, &node).await?;
        match proposal {
            Proposal::Press
                if role == Role::Button
                    && matches!(action.as_str(), "click" | "press" | "activate") => {}
            Proposal::SetChecked(desired)
                if role == Role::CheckBox
                    && states.contains(State::Checked) != *desired
                    && matches!(action.as_str(), "click" | "toggle" | "press") => {}
            _ => return None,
        }
        Some(action)
    };
    let bounds = project(extents(bus, &node).await?, win, mon, None)?;
    Some(Match {
        role,
        root,
        node,
        bounds,
        action,
    })
}

pub(super) async fn review_on(
    bus: &Connection,
    win: &WindowInfo,
    mon: &MonitorInfo,
    label: &str,
    proposal: &Proposal,
) -> Option<Review> {
    let verified = locate(bus, win, mon, label, proposal).await?;
    Some(Review(Ticket::Single(Single {
        bus: bus.clone(),
        win: win.clone(),
        mon: mon.clone(),
        label: label.into(),
        proposal: proposal.clone(),
        verified,
        created: Instant::now(),
    })))
}

pub fn review(
    win: &WindowInfo,
    mon: &MonitorInfo,
    label: &str,
    proposal: &Proposal,
    cancel: &Cancellation,
) -> Option<Review> {
    cancel.check().ok()?;
    if let Proposal::Menus(path) = proposal {
        if !path.first()?.eq_ignore_ascii_case(label) {
            return None;
        }
        return menus::review(win, mon, path, cancel).map(|m| Review(Ticket::Menu(m)));
    }
    if !allowed_control(label, proposal) {
        return None;
    }
    async_io::block_on(async {
        let inspect = async { review_on(&connect().await.ok()?, win, mon, label, proposal).await };
        match futures_util::future::select(
            std::pin::pin!(inspect),
            async_io::Timer::after(Duration::from_secs(2)),
        )
        .await
        {
            futures_util::future::Either::Left((ticket, _)) if cancel.check().is_ok() => ticket,
            _ => None,
        }
    })
}

impl Review {
    pub fn bounds(&self) -> LogicalRect {
        match &self.0 {
            Ticket::Menu(m) => m.bounds(),
            Ticket::Single(s) => s.verified.bounds,
        }
    }
    pub fn execute(self, cancel: &Cancellation, focused: impl Fn() -> bool) -> Outcome {
        self.dispatch(None, cancel, focused)
    }
    pub fn insert(self, value: &str, cancel: &Cancellation, focused: impl Fn() -> bool) -> Outcome {
        if !valid_input(value) || !matches!(&self.0,Ticket::Single(s) if s.proposal==Proposal::Fill)
        {
            return Outcome::Stopped;
        }
        self.dispatch(Some(value), cancel, focused)
    }
    fn dispatch(
        self,
        value: Option<&str>,
        cancel: &Cancellation,
        focused: impl Fn() -> bool,
    ) -> Outcome {
        match self.0 {
            Ticket::Menu(m) => Outcome::Menu(m.execute(cancel, focused)),
            Ticket::Single(s) => async_io::block_on(async {
                let started = Instant::now();
                let guard = || {
                    cancel.check().is_ok()
                        && focused()
                        && cancel.check().is_ok()
                        && started.elapsed() < Duration::from_secs(3)
                };
                let task = async {
                    match value {
                        Some(text) => s.fill(text, &guard).await,
                        None => s.run(&guard).await,
                    }
                };
                match futures_util::future::select(
                    std::pin::pin!(task),
                    async_io::Timer::after(Duration::from_secs(3)),
                )
                .await
                {
                    futures_util::future::Either::Left((result, _)) => result,
                    _ => Outcome::Unverified,
                }
            }),
        }
    }
    #[cfg(test)]
    pub(super) async fn run(self, guard: &impl Fn() -> bool) -> Outcome {
        let Ticket::Single(s) = self.0 else {
            unreachable!()
        };
        s.run(guard).await
    }
}

impl Single {
    async fn still_matches(&self) -> bool {
        locate(&self.bus, &self.win, &self.mon, &self.label, &self.proposal)
            .await
            .as_ref()
            == Some(&self.verified)
    }
    async fn run(&self, guard: &impl Fn() -> bool) -> Outcome {
        if self.verified.action.is_none()
            || self.created.elapsed() >= Duration::from_secs(20)
            || !guard()
        {
            return Outcome::Stopped;
        }
        let Some((action, name)) = menus::single_action(&self.bus, &self.verified.node).await
        else {
            return Outcome::Stopped;
        };
        if self.verified.action.as_ref() != Some(&name)
            || !self.still_matches().await
            || !guard()
            || self.created.elapsed() >= Duration::from_secs(20)
        {
            return Outcome::Stopped;
        }
        if action.do_action(0).await != Ok(true) {
            return Outcome::Unverified;
        }
        // Read back the same object; never repeat a click on uncertain results.
        for _ in 0..6 {
            async_io::Timer::after(Duration::from_millis(50)).await;
            if !guard() {
                break;
            }
            let Ok(p) = self.verified.node.as_accessible_proxy(&self.bus).await else {
                break;
            };
            let (Ok(role), Ok(states), Ok(name)) =
                futures_util::join!(p.get_role(), p.get_state(), p.name())
            else {
                break;
            };
            if !visible(states) || !name.trim().eq_ignore_ascii_case(&self.label) {
                break;
            }
            match self.proposal {
                Proposal::SetChecked(desired)
                    if role == Role::CheckBox
                        && !states.contains(State::Indeterminate)
                        && states.contains(State::Checked) == desired =>
                {
                    return Outcome::Checked(desired);
                }
                Proposal::Press if role == Role::Button && !states.contains(State::Enabled) => {
                    return Outcome::ButtonChanged;
                }
                _ => (),
            }
        }
        Outcome::Unverified
    }
}
