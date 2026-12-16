use super::{
    GroundedElement, LogicalRect, MonitorInfo, Role, SemanticInfo, State, Status,
    UntrustedObservation, WindowInfo, interactive, project, visible,
};
use atspi::{
    CoordType, ObjectRefOwned,
    proxy::{
        accessible::{AccessibleProxy, ObjectRefExt},
        bus::BusProxy,
        component::ComponentProxy,
    },
    zbus::{self, Connection, fdo::DBusProxy, proxy::CacheProperties},
};
use futures_util::{StreamExt, stream};
use std::collections::HashSet;

pub mod controls;
pub mod menus;
#[cfg(test)]
mod tests;

const MAX_NODES: usize = 256;
const MAX_DEPTH: usize = 12;
const BATCH: usize = 8;

pub(super) async fn scan(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
) -> zbus::Result<(Status, Vec<GroundedElement>)> {
    let bus = connect().await?;
    scan_bus(&bus, window, monitor, exclusion).await
}

async fn connect() -> zbus::Result<Connection> {
    let session = Connection::session().await?;
    let address = BusProxy::new(&session).await?.get_address().await?;
    zbus::connection::Builder::address(address.as_str())?
        .build()
        .await
}

async fn scan_bus(
    bus: &Connection,
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
) -> zbus::Result<(Status, Vec<GroundedElement>)> {
    let Some(target) = resolve(bus, window).await? else {
        return Ok((Status::Unmatched, vec![]));
    };
    let result = walk(bus, &target, window, monitor, exclusion).await;
    // A title change during traversal invalidates the identity check.
    if accessible_name(bus, &target).await.as_deref() != Some(window.title.as_str()) {
        return Ok((Status::Unmatched, vec![]));
    }
    Ok(result)
}

async fn resolve(bus: &Connection, window: &WindowInfo) -> zbus::Result<Option<ObjectRefOwned>> {
    let root = AccessibleProxy::builder(bus)
        .destination("org.a11y.atspi.Registry")?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let dbus = DBusProxy::new(bus).await?;
    let apps = root.get_children().await?;
    if apps.len() > MAX_NODES {
        return Ok(None);
    }
    Ok(find_window(bus, &dbus, apps, window).await)
}

async fn accessible_name(bus: &Connection, node: &ObjectRefOwned) -> Option<String> {
    node.as_accessible_proxy(bus).await.ok()?.name().await.ok()
}

async fn find_window(
    bus: &Connection,
    dbus: &DBusProxy<'_>,
    apps: Vec<ObjectRefOwned>,
    window: &WindowInfo,
) -> Option<ObjectRefOwned> {
    let pid = u32::try_from(window.pid?).ok()?;
    let mut matched = None;
    // Ask the bus daemon for the peer PID before querying any application's tree.
    let mut peers = stream::iter(apps)
        .map(|app| async move {
            let peer = app.name()?.clone();
            let owner = dbus
                .get_connection_unix_process_id(peer.into())
                .await
                .ok()?;
            (owner == pid).then_some(app)
        })
        .buffered(BATCH);
    while let Some(candidate) = peers.next().await {
        let Some(app) = candidate else {
            continue;
        };
        let peer = app.name()?;
        let roots = app
            .as_accessible_proxy(bus)
            .await
            .ok()?
            .get_children()
            .await
            .ok()?;
        if roots.len() > MAX_NODES {
            return None;
        }
        for node in roots {
            if node.name() != Some(peer) {
                continue;
            }
            let proxy = node.as_accessible_proxy(bus).await.ok()?;
            if !matches!(
                proxy.get_role().await.ok()?,
                Role::Frame | Role::Dialog | Role::Window
            ) || proxy.name().await.ok()? != window.title
            {
                continue;
            }
            if matched.is_some() || !visible(proxy.get_state().await.ok()?) {
                return None;
            }
            matched = Some(node.clone());
        }
    }
    matched
}

async fn walk(
    bus: &Connection,
    root: &ObjectRefOwned,
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
) -> (Status, Vec<GroundedElement>) {
    let mut controls = vec![];
    let mut seen = HashSet::new();
    let mut level = vec![root.clone()];
    seen.insert(root.path_as_str().to_owned());
    let mut truncated = false;
    for _ in 0..MAX_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut batch = stream::iter(std::mem::take(&mut level))
            .map(|node| read_node(bus, node, window, monitor, exclusion))
            .buffered(BATCH);
        while let Some((control, children)) = batch.next().await {
            if let Some(control) = control {
                controls.push(control);
            }
            for child in children {
                if seen.len() >= MAX_NODES {
                    truncated = true;
                    break;
                }
                // Embedded foreign applications and cycles are not part of the grant.
                if child.name() == root.name() && seen.insert(child.path_as_str().to_owned()) {
                    level.push(child);
                }
            }
        }
    }
    let status = if truncated || !level.is_empty() {
        Status::Truncated
    } else if controls.is_empty() {
        Status::Empty
    } else {
        Status::Ready
    };
    (status, controls)
}

async fn read_node(
    bus: &Connection,
    node: ObjectRefOwned,
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
) -> (Option<GroundedElement>, Vec<ObjectRefOwned>) {
    let Ok(proxy) = node.as_accessible_proxy(bus).await else {
        return Default::default();
    };
    let (Ok(role), Ok(states)) = futures_util::join!(proxy.get_role(), proxy.get_state()) else {
        return Default::default();
    };
    if role == Role::PasswordText || states.contains(State::Defunct) {
        return Default::default();
    }
    let mut children = proxy.get_children().await.unwrap_or_default();
    children.truncate(MAX_NODES);
    if !interactive(role) || !visible(states) {
        return (None, children);
    }
    let Some(bounds) = extents(bus, &node)
        .await
        .and_then(|rect| project(rect, window, monitor, exclusion))
    else {
        return (None, children);
    };
    let (name, description) = futures_util::join!(proxy.name(), proxy.description());
    let name = name.unwrap_or_default();
    let description = description.unwrap_or_default();
    let label = if name.trim().is_empty() {
        description.trim()
    } else {
        name.trim()
    };
    if label.is_empty() || label.len() > 512 {
        return (None, children);
    }
    let semantic = SemanticInfo {
        role: role.name().to_owned(),
        description: (!description.is_empty()
            && description.len() <= 512
            && description.trim() != label)
            .then(|| UntrustedObservation::new(description.clone())),
        enabled: states.contains(State::Enabled),
        focused: states.contains(State::Focused),
        checked: states.contains(State::Checked),
        expanded: states.contains(State::Expanded),
        ocr_confirmed: false,
    };
    (
        Some(GroundedElement {
            id: 0,
            text: UntrustedObservation::new(label.to_owned()),
            overlay_bounds: bounds,
            confidence: 1.,
            semantic: Some(semantic),
        }),
        children,
    )
}

async fn extents(bus: &Connection, node: &ObjectRefOwned) -> Option<(i32, i32, i32, i32)> {
    let component = ComponentProxy::builder(bus)
        .destination(node.name()?.clone())
        .ok()?
        .path(node.path())
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;
    component.get_extents(CoordType::Window).await.ok()
}
