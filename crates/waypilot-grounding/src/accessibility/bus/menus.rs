//! Single-use, short-lived navigation. No coordinates, arbitrary action names,
//! menu commands, keystrokes, or fallback to a different input backend.
use super::{
    CacheProperties, Connection, LogicalRect, MAX_DEPTH, MAX_NODES, MonitorInfo, ObjectRefExt,
    ObjectRefOwned, Role, State, WindowInfo, connect, extents, project, resolve, visible,
};
use crate::Cancellation;
use atspi::proxy::action::ActionProxy;
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};
use waypilot_core::policy::SensitiveShield;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Opened(usize),
    StoppedBeforeCommand(usize),
    Stopped,
    Unverified,
}

/// Only the original peer and menu bar, never an object supplied by a model.
pub struct Review {
    bus: Connection,
    window: WindowInfo,
    monitor: MonitorInfo,
    root: ObjectRefOwned,
    bar: ObjectRefOwned,
    first: ObjectRefOwned,
    bounds: LogicalRect,
    route: Vec<String>,
    created: Instant,
}

pub(super) async fn children(
    bus: &Connection,
    node: &ObjectRefOwned,
) -> Option<Vec<ObjectRefOwned>> {
    let items = node
        .as_accessible_proxy(bus)
        .await
        .ok()?
        .get_children()
        .await
        .ok()?;
    (items.len() <= MAX_NODES && items.iter().all(|item| item.name() == node.name()))
        .then_some(items)
}

async fn menu_bar(bus: &Connection, root: &ObjectRefOwned) -> Option<ObjectRefOwned> {
    let mut pending = VecDeque::from([(root.clone(), 0)]);
    let mut seen = HashSet::new();
    let mut found = None;
    while let Some((node, depth)) = pending.pop_front() {
        if !seen.insert(node.path_as_str().to_owned())
            || seen.len() > MAX_NODES
            || depth >= MAX_DEPTH
        {
            return None;
        }
        let proxy = node.as_accessible_proxy(bus).await.ok()?;
        let role = proxy.get_role().await.ok()?;
        if role == Role::MenuBar {
            if found.is_some() || !visible(proxy.get_state().await.ok()?) {
                return None;
            }
            found = Some(node);
        } else if matches!(
            role,
            Role::Frame
                | Role::Window
                | Role::Panel
                | Role::Filler
                | Role::RootPane
                | Role::LayeredPane
                | Role::Section
                | Role::SplitPane
        ) {
            for child in children(bus, &node).await? {
                pending.push_back((child, depth + 1));
            }
            if pending.len() > MAX_NODES {
                return None;
            }
        }
    }
    found
}

async fn named(bus: &Connection, parent: &ObjectRefOwned, label: &str) -> Option<ObjectRefOwned> {
    let mut hit = None;
    for item in children(bus, parent).await? {
        let proxy = item.as_accessible_proxy(bus).await.ok()?;
        if proxy.name().await.ok()?.trim().eq_ignore_ascii_case(label) {
            if hit.is_some() || !visible(proxy.get_state().await.ok()?) {
                return None;
            }
            hit = Some(item);
        }
    }
    hit
}

pub(super) async fn single_action<'a>(
    bus: &'a Connection,
    node: &'a ObjectRefOwned,
) -> Option<(ActionProxy<'a>, String)> {
    let proxy = ActionProxy::builder(bus)
        .destination(node.name()?.clone())
        .ok()?
        .path(node.path())
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;
    let list = proxy.get_actions().await.ok()?;
    let [only] = list.as_slice() else {
        return None;
    };
    Some((proxy, only.name.to_ascii_lowercase()))
}

async fn actions<'a>(bus: &'a Connection, node: &'a ObjectRefOwned) -> Option<ActionProxy<'a>> {
    let (proxy, name) = single_action(bus, node).await?;
    matches!(
        name.as_str(),
        "click" | "open" | "expand" | "press" | "showmenu" | "activate"
    )
    .then_some(proxy)
}

async fn branch(bus: &Connection, node: &ObjectRefOwned, label: &str) -> Option<bool> {
    let proxy = node.as_accessible_proxy(bus).await.ok()?;
    if proxy.get_role().await.ok()? != Role::Menu
        || !proxy.name().await.ok()?.trim().eq_ignore_ascii_case(label)
    {
        return None;
    }
    let state = proxy.get_state().await.ok()?;
    if !visible(state) || !state.contains(State::Enabled) {
        return None;
    }
    // Never treat a leaf as a navigation action, even if it is named like a menu.
    let mut has_items = false;
    for item in children(bus, node).await? {
        let child = item.as_accessible_proxy(bus).await.ok()?;
        let role = child.get_role().await.ok()?;
        if matches!(
            role,
            Role::Menu | Role::MenuItem | Role::CheckMenuItem | Role::RadioMenuItem
        ) {
            has_items = true;
            // GTK3 exposes Showing on the children rather than Expanded on
            // their parent. The same check before dispatch avoids toggling shut.
            if state.contains(State::Expanded) || visible(child.get_state().await.ok()?) {
                return Some(true);
            }
        }
    }
    has_items.then_some(false)
}

pub(super) async fn review_on(
    bus: &Connection,
    win: &WindowInfo,
    mon: &MonitorInfo,
    route: &[String],
) -> Option<Review> {
    if !(1..=3).contains(&route.len())
        || route.iter().any(|s| {
            s.trim() != s
                || s.is_empty()
                || s.chars().count() > 48
                || !s
                    .chars()
                    .all(|c| c.is_alphanumeric() || " -_&…./".contains(c))
        })
        || win.xwayland
        || win.pid.is_none_or(|p| p <= 0)
        || win.title.trim().is_empty()
        || win.address.is_empty()
        || win.monitor_id != Some(mon.id)
        || !SensitiveShield::default().evaluate_window(win).is_allowed()
    {
        return None;
    }
    let root = resolve(bus, win).await.ok()??;
    let bar = menu_bar(bus, &root).await?;
    let first = named(bus, &bar, &route[0]).await?;
    if branch(bus, &first, &route[0]).await? {
        return None;
    }
    actions(bus, &first).await?;
    let bounds = project(extents(bus, &first).await?, win, mon, None)?;
    Some(Review {
        bus: bus.clone(),
        window: win.clone(),
        monitor: mon.clone(),
        root,
        bar,
        first,
        bounds,
        route: route.to_vec(),
        created: Instant::now(),
    })
}

pub fn review(
    win: &WindowInfo,
    mon: &MonitorInfo,
    route: &[String],
    cancel: &Cancellation,
) -> Option<Review> {
    cancel.check().ok()?;
    async_io::block_on(async {
        let task = async { review_on(&connect().await.ok()?, win, mon, route).await };
        match futures_util::future::select(
            std::pin::pin!(task),
            async_io::Timer::after(Duration::from_secs(2)),
        )
        .await
        {
            futures_util::future::Either::Left((value, _)) if cancel.check().is_ok() => value,
            _ => None,
        }
    })
}

impl Review {
    pub fn bounds(&self) -> LogicalRect {
        self.bounds
    }
    pub fn execute(self, cancel: &Cancellation, focused: impl Fn() -> bool) -> Outcome {
        async_io::block_on(async {
            let started = Instant::now();
            let guard = || {
                cancel.check().is_ok()
                    && focused()
                    && cancel.check().is_ok()
                    && started.elapsed() < Duration::from_secs(3)
                    && self.created.elapsed() < Duration::from_secs(20)
            };
            let task = self.run(&guard);
            match futures_util::future::select(
                std::pin::pin!(task),
                async_io::Timer::after(Duration::from_secs(3)),
            )
            .await
            {
                futures_util::future::Either::Left((outcome, _)) => outcome,
                _ => Outcome::Unverified,
            }
        })
    }

    pub(super) async fn run(&self, guard: &impl Fn() -> bool) -> Outcome {
        let bus = &self.bus;
        let mut parent = self.bar.clone();
        for (index, label) in self.route.iter().enumerate() {
            if self.created.elapsed() > Duration::from_secs(20)
                || !guard()
                || resolve(bus, &self.window).await.ok().flatten().as_ref() != Some(&self.root)
                || menu_bar(bus, &self.root).await.as_ref() != Some(&self.bar)
            {
                return Outcome::Stopped;
            }
            let Some(node) = named(bus, &parent, label).await else {
                return Outcome::Stopped;
            };
            if index == 0
                && (node != self.first
                    || extents(bus, &node)
                        .await
                        .and_then(|r| project(r, &self.window, &self.monitor, None))
                        != Some(self.bounds))
            {
                return Outcome::Stopped;
            }
            let Some(action) = actions(bus, &node).await else {
                return Outcome::Stopped;
            };
            let Some(expanded) = branch(bus, &node, label).await else {
                return Outcome::StoppedBeforeCommand(index);
            };
            if expanded || !guard() {
                return Outcome::Stopped;
            }
            if action.do_action(0).await != Ok(true) {
                return Outcome::Unverified;
            }
            // Poll only state, never repeat a dispatch whose result is uncertain.
            let mut confirmed = false;
            for _ in 0..6 {
                async_io::Timer::after(Duration::from_millis(40)).await;
                if !guard() {
                    return Outcome::Stopped;
                }
                if branch(bus, &node, label).await == Some(true) {
                    confirmed = true;
                    break;
                }
            }
            if !confirmed {
                return Outcome::Unverified;
            }
            parent = node;
        }
        Outcome::Opened(self.route.len())
    }
}
