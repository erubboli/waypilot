//! Foreground, single-use semantic actions. A proposal only identifies a candidate;
//! the live application must independently expose the exact role, state and name.
use super::{
    Connection, LogicalRect, MAX_DEPTH, MAX_NODES, MonitorInfo, ObjectRefExt, ObjectRefOwned, Role,
    State, WindowInfo, connect, extents, menus, project, resolve, visible,
};
mod choice;
mod entry;
use choice::Choice;
pub const SCROLL_LABEL: &str = "Vertical scrollbar";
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
    Selected,
    Scrolled,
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
                | "blank document"
                | "blank spreadsheet"
                | "blank workbook"
                | "blank presentation"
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
        Proposal::Select => matches!(
            name.as_str(),
            "zoom"
                | "view"
                | "view mode"
                | "sort by"
                | "sort order"
                | "layout"
                | "orientation"
                | "font size"
                | "page size"
                | "paper size"
                | "units"
                | "display mode"
                | "theme"
        ),
        Proposal::Scroll => label == SCROLL_LABEL,
        Proposal::Menus(_) => false,
    }
}

#[derive(PartialEq)]
struct Match {
    root: ObjectRefOwned,
    node: ObjectRefOwned,
    bounds: LogicalRect,
    action: Option<String>,
    choice: Option<Choice>,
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
    let scrolling = matches!(proposal, Proposal::Scroll);
    let mut queue = VecDeque::from([(root.clone(), 0, false)]);
    let mut seen = HashSet::new();
    let mut found = None;
    while let Some((node, depth, in_pane)) = queue.pop_front() {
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
                queue.push_back((child, depth + 1, role == Role::ScrollPane));
            }
            if seen.len() + queue.len() > MAX_NODES {
                return None;
            }
            continue;
        }
        if scrolling {
            if !in_pane
                || role != Role::ScrollBar
                || !p.get_state().await.ok()?.contains(State::Vertical)
            {
                continue;
            }
        } else if !matches!(
            role,
            Role::ComboBox
                | Role::List
                | Role::ListBox
                | Role::Button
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
    if (!scrolling && !current.trim().eq_ignore_ascii_case(label))
        || !visible(states)
        || !states.contains(State::Enabled)
        || !states.contains(State::Sensitive)
        || states.contains(State::Indeterminate)
        || (states.contains(State::HasPopup) && role != Role::ComboBox)
        || states.contains(State::Pressed)
    {
        return None;
    }
    let choice = match proposal {
        Proposal::Select
            if matches!(role, Role::ComboBox | Role::ListBox | Role::List)
                && !states.contains(State::Multiselectable)
                && !states.contains(State::Editable)
                && !states.contains(State::Expanded) =>
        {
            Some(Choice::list(bus, &node, role).await?)
        }
        Proposal::Scroll
            if role == Role::ScrollBar
                && states.contains(State::Vertical)
                && !states.contains(State::Horizontal)
                && !states.contains(State::ReadOnly) =>
        {
            Some(Choice::scroll(bus, &node).await?)
        }
        Proposal::Select | Proposal::Scroll => return None,
        _ => None,
    };
    let action = if choice.is_some() {
        None
    } else if matches!(proposal, Proposal::Fill) {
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
        choice,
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

use waypilot_core::diagnostics::{Code, Event, emit};
fn action_code(proposal: &Proposal) -> Code {
    match proposal {
        Proposal::Menus(_) => Code::Menu,
        Proposal::Press => Code::Press,
        Proposal::SetChecked(true) => Code::Check,
        Proposal::SetChecked(false) => Code::Uncheck,
        Proposal::Select => Code::Select,
        Proposal::Scroll => Code::Scroll,
        Proposal::Fill => Code::Fill,
    }
}

pub fn review(
    win: &WindowInfo,
    mon: &MonitorInfo,
    label: &str,
    proposal: &Proposal,
    cancel: &Cancellation,
) -> Option<Review> {
    let result = review_control(win, mon, label, proposal, cancel);
    emit(Event::Review {
        action: action_code(proposal),
        state: if result.is_some() {
            Code::Prepared
        } else if cancel.check().is_err() {
            Code::Cancelled
        } else {
            Code::Blocked
        },
    });
    result
}
fn review_control(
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

/// Re-observe a reviewed display control, keeping its original bus, peer,
/// object identity, geometry and complete option list pinned.
pub enum Observation<T> {
    Ready(T),
    Satisfied,
    Unknown,
}

impl Review {
    pub fn observe_change(
        &self,
        value: Option<&str>,
        cancel: &Cancellation,
    ) -> Observation<Box<Review>> {
        let Ticket::Single(s) = &self.0 else {
            return Observation::Unknown;
        };
        if !matches!(
            (&s.proposal, value),
            (Proposal::SetChecked(_), None) | (Proposal::Select, Some(_))
        ) || value.is_some_and(|v| !self.options().contains(&v))
            || cancel.check().is_err()
            || s.created.elapsed() >= Duration::from_secs(20)
        {
            return Observation::Unknown;
        }
        let probe = async {
            let read = |p| review_on(&s.bus, &s.win, &s.mon, &s.label, p);
            if let Some(fresh) = read(&s.proposal).await {
                let Ticket::Single(now) = &fresh.0 else {
                    return Observation::Unknown;
                };
                if now.verified == s.verified {
                    return Observation::Ready(Box::new(fresh));
                }
                if let (
                    Some(want),
                    Some(Choice::List { items, .. }),
                    Some(Choice::List { items: current, .. }),
                ) = (
                    value,
                    s.verified.choice.as_ref(),
                    now.verified.choice.as_ref(),
                ) && s.proposal == Proposal::Select
                    && items == current
                    && fresh.current_choice() == Some(want)
                    && now.verified.node == s.verified.node
                    && now.verified.root == s.verified.root
                    && now.verified.bounds == s.verified.bounds
                    && now.verified.role == s.verified.role
                {
                    return Observation::Satisfied;
                }
            } else if let Proposal::SetChecked(want) = s.proposal
                && let Some(Review(Ticket::Single(now))) = read(&Proposal::SetChecked(!want)).await
                && now.verified == s.verified
            {
                // A ticket for the opposite transition proves the current state.
                return Observation::Satisfied;
            }
            Observation::Unknown
        };
        async_io::block_on(async {
            match futures_util::future::select(
                std::pin::pin!(probe),
                async_io::Timer::after(Duration::from_secs(2)),
            )
            .await
            {
                futures_util::future::Either::Left((result, _)) if cancel.check().is_ok() => result,
                _ => Observation::Unknown,
            }
        })
    }
    pub fn bounds(&self) -> LogicalRect {
        match &self.0 {
            Ticket::Menu(m) => m.bounds(),
            Ticket::Single(s) => s.verified.bounds,
        }
    }
    fn choice(&self) -> Option<&Choice> {
        let Ticket::Single(s) = &self.0 else {
            return None;
        };
        s.verified.choice.as_ref()
    }
    pub fn options(&self) -> Vec<&str> {
        self.choice().map_or_else(Vec::new, Choice::options)
    }
    pub fn current_choice(&self) -> Option<&str> {
        self.choice()?.current()
    }
    pub fn choose(self, name: &str, cancel: &Cancellation, focused: impl Fn() -> bool) -> Outcome {
        if !self.options().contains(&name) {
            return Outcome::Stopped;
        }
        self.dispatch(Some(name), cancel, focused)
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
        let action = match &self.0 {
            Ticket::Menu(_) => Code::Menu,
            Ticket::Single(s) => action_code(&s.proposal),
        };
        emit(Event::Action {
            action,
            state: Code::Started,
        });
        let result = match self.0 {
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
                        Some(name) if s.verified.choice.is_some() => s.choose(name, &guard).await,
                        Some(text) if s.proposal == Proposal::Fill => s.fill(text, &guard).await,
                        Some(_) => Outcome::Stopped,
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
        };
        let state = match &result {
            Outcome::Unverified | Outcome::Menu(menus::Outcome::Unverified) => Code::Unverified,
            Outcome::Stopped
            | Outcome::Menu(menus::Outcome::Stopped | menus::Outcome::StoppedBeforeCommand(_)) => {
                Code::Stopped
            }
            _ => Code::Verified,
        };
        emit(Event::Action { action, state });
        result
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
