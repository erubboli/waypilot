//! One approved gesture, one native output. Never accepts normalized model boxes.
mod omarchy;
#[cfg(test)]
mod tests;
mod wire;
use crate::ipc::{
    parse_active_window_json, parse_monitors_json, resolve_hyprland_sockets, send_socket_request,
};
use rustix::net::sockopt::socket_peercred;
use serde::Deserialize;
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use waypilot_core::{
    context::{LogicalRect, MonitorInfo, WindowInfo},
    policy::SensitiveShield,
    worker::Cancellation,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Click,
    Up,
    Down,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Virtual pointer unavailable or refused. No alternative input method was used.")]
    Unavailable,
    #[error("Stopped: focus, cursor, label, output or surface changed. Locate the control again.")]
    Changed,
    #[error(
        "A window or overlay may cover the target or readout. Uncover the app and locate the control again."
    )]
    Covered,
    #[error(
        "Cannot verify the Omarchy bar’s input area. Finish any bar drag and locate the control again."
    )]
    Bar,
    #[error(
        "Cannot confirm the notification area is empty. Wait for notifications to clear, then locate the control again."
    )]
    Notifications,
    #[error(
        "Cannot verify one matching foreground window. Unpin it, close duplicate windows and locate again."
    )]
    Identity,
    #[error("The focused window changed or Hyprland did not confirm focus within 2 ms.")]
    Focus,
    #[error("The cursor moved or the compositor did not position it on the target.")]
    Cursor,
    #[error("The compositor did not confirm delivery. Check the window; no retry was sent.")]
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

fn socket(ipc: &Path) -> Result<UnixStream, Error> {
    let display = PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").ok_or(Error::Unavailable)?);
    let path = if display.is_absolute() {
        display
    } else {
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or(Error::Unavailable)?).join(display)
    };
    let stream = UnixStream::connect(path).map_err(|_| Error::Unavailable)?;
    let control = UnixStream::connect(ipc).map_err(|_| Error::Unavailable)?;
    let display_peer = socket_peercred(&stream).map_err(|_| Error::Unavailable)?;
    let ipc_peer = socket_peercred(&control).map_err(|_| Error::Unavailable)?;
    if display_peer.pid != ipc_peer.pid || display_peer.uid != ipc_peer.uid {
        return Err(Error::Unavailable);
    }
    Ok(stream)
}
/// Advertisement is not permission. No virtual device is created by this test.
pub fn advertised() -> bool {
    resolve_hyprland_sockets()
        .ok()
        .and_then(|(path, _)| socket(&path).ok())
        .is_some_and(wire::available)
}

fn point(win: &WindowInfo, mon: &MonitorInfo, rect: LogicalRect) -> Option<Point> {
    let screen = mon.logical_bounds();
    // The pixels are from a compositor region, not an X11 client buffer.
    // Applying output scale again here would move the pointer off the label.
    if win.address.is_empty()
        || win.app_id.trim().is_empty()
        || win.app_id.eq_ignore_ascii_case("unknown")
        || win.pid.is_none_or(|id| id <= 0)
        || win.title.trim().is_empty()
        || !SensitiveShield::default().evaluate_window(win).is_allowed()
        || win.monitor_id != Some(mon.id)
        || !mon.focused
        || mon.transform != 0
        || mon.active_workspace.id != win.workspace.id
        || win.workspace.id <= 0
        || !mon.scale.is_finite()
        || mon.scale < 0.5
        || rect.width < 4.
        || rect.height < 4.
    {
        return None;
    }
    for (x, y) in [
        (rect.x, rect.y),
        (rect.x + rect.width, rect.y + rect.height),
    ] {
        if !screen.contains(screen.x + x, screen.y + y)
            || !win.bounds.contains(screen.x + x, screen.y + y)
        {
            return None;
        }
    }
    let (x, y) = rect.center();
    Some(Point {
        x: x.round() as u32,
        y: y.round() as u32,
        w: screen.width.round() as u32,
        h: screen.height.round() as u32,
    })
}

#[derive(Deserialize)]
struct Cursor {
    x: f64,
    y: f64,
}
impl Cursor {
    fn near(&self, other: &Self, limit: f64) -> bool {
        (self.x - other.x).hypot(self.y - other.y) <= limit
    }
}
#[derive(Deserialize)]
struct Layer {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
#[derive(Deserialize)]
struct Client {
    address: String,
    mapped: bool,
    hidden: bool,
    at: [f64; 2],
    size: [f64; 2],
    workspace: Workspace,
    pinned: bool,
    xwayland: Option<bool>,
    pid: Option<i32>,
    monitor: Option<i32>,
    class: Option<String>,
    title: Option<String>,
}

// X11 clients can supply their own class, title and PID. Never take those
// as authority: bind the review to the same mapped Hyprland surface too.
fn check_xwayland_client(clients: &[Client], window: &WindowInfo) -> Result<(), Error> {
    let mut peers = clients.iter().filter(|c| {
        c.address == window.address
            || (c.mapped
                && !c.hidden
                && c.workspace.id == window.workspace.id
                && c.pid == window.pid
                && c.title.as_deref() == Some(&window.title))
    });
    let client = peers.next().ok_or(Error::Identity)?;
    if peers.next().is_some()
        || client.address != window.address
        || client.xwayland != Some(true)
        || !client.mapped
        || client.hidden
        || client.pinned
        || client.workspace.id != window.workspace.id
        || client.monitor != window.monitor_id
        || client.pid != window.pid
        || client.class.as_deref() != Some(&window.app_id)
        || client.title.as_deref() != Some(&window.title)
        || client.at != [window.bounds.x, window.bounds.y]
        || client.size != [window.bounds.width, window.bounds.height]
    {
        return Err(Error::Identity);
    }
    Ok(())
}
#[derive(Deserialize)]
struct Workspace {
    id: i32,
}
/// Screen-space evidence that must remain visible throughout a bounded task.
pub struct TaskStep {
    pub previous: Option<LogicalRect>,
    pub deadline: Instant,
    pub evidence: [LogicalRect; 2],
}
fn check_surfaces(
    layers: &str,
    clients: &str,
    mon: &MonitorInfo,
    win: &WindowInfo,
    at: &Cursor,
    evidence: &[LogicalRect],
    reserved: &serde_json::Value,
) -> Result<(), Error> {
    let obstructs = |area: LogicalRect| {
        area.contains(at.x, at.y)
            || evidence.iter().any(|rect| {
                area.x < rect.x + rect.width
                    && area.x + area.width > rect.x
                    && area.y < rect.y + rect.height
                    && area.y + area.height > rect.y
            })
    };
    let all: serde_json::Value = serde_json::from_str(layers).map_err(|_| Error::Covered)?;
    omarchy::check_layers(
        &all[&mon.name]["levels"],
        mon,
        reserved,
        obstructs,
        omarchy::probe,
    )?;
    let clients = serde_json::from_str::<Vec<Client>>(clients).map_err(|_| Error::Covered)?;
    if win.xwayland {
        check_xwayland_client(&clients, win)?;
    }
    let mut seen = false;
    for client in clients {
        if client.hidden
            || !client.mapped
            || (client.workspace.id != win.workspace.id && !client.pinned)
        {
            continue;
        }
        let [x, y] = client.at;
        let [w, h] = client.size;
        let area = LogicalRect::new(x, y, w, h);
        if obstructs(area) {
            if seen
                || client.address != win.address
                || !area.contains(at.x, at.y)
                || evidence
                    .iter()
                    .any(|r| r.x < x || r.y < y || r.x + r.width > x + w || r.y + r.height > y + h)
            {
                return Err(Error::Covered);
            }
            seen = true;
        }
    }
    if seen { Ok(()) } else { Err(Error::Covered) }
}

struct Guard<'a> {
    ipc: &'a Path,
    win: &'a WindowInfo,
    mon: &'a MonitorInfo,
    at: Cursor,
    cancel: &'a Cancellation,
    deadline: Instant,
    evidence: &'a [LogicalRect],
}
impl Guard<'_> {
    fn read(&self, cmd: &str) -> Result<String, Error> {
        if self.cancel.check().is_err() || Instant::now() >= self.deadline {
            return Err(Error::Changed);
        }
        send_socket_request(self.ipc, cmd).map_err(|_| Error::Changed)
    }
    fn cursor(&self) -> Result<Cursor, Error> {
        serde_json::from_str(&self.read("j/cursorpos")?).map_err(|_| Error::Changed)
    }
    fn still(&self, origin: &Cursor, moved: bool) -> bool {
        self.cursor().is_ok_and(|cursor| {
            if moved {
                cursor.near(&self.at, 1.5)
            } else {
                cursor.near(origin, 12.)
            }
        })
    }
    // A user can move away and back during a slow OCR pass. Poll only for the
    // lifetime of that pass; no input monitor remains after the one-shot action.
    fn verify(
        &self,
        origin: &Cursor,
        moved: bool,
        verify: impl FnOnce() -> Option<bool>,
    ) -> Result<(), Error> {
        let unchanged = std::thread::scope(|scope| {
            let (finish, rx) = std::sync::mpsc::channel::<()>();
            scope.spawn(move || {
                while matches!(
                    rx.recv_timeout(Duration::from_millis(35)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    if !self.still(origin, moved) {
                        self.cancel.cancel();
                        break;
                    }
                }
            });
            let result = verify();
            drop(finish);
            result
        });
        if unchanged == Some(true) && self.cancel.check().is_ok() {
            Ok(())
        } else {
            Err(Error::Changed)
        }
    }
    fn check(&self, origin: &Cursor, moved: bool) -> Result<Option<LogicalRect>, Error> {
        let layers = self.read("j/layers")?;
        let hud = hud_bounds(&layers, self.mon);
        let monitors = self.read("j/monitors")?;
        let raw: serde_json::Value = serde_json::from_str(&monitors).map_err(|_| Error::Changed)?;
        if raw[0]["specialWorkspace"]["id"].as_i64() != Some(0)
            || raw[0]["dpmsStatus"].as_bool() != Some(true)
            || parse_monitors_json(&monitors)
                .map_err(|_| Error::Changed)?
                .as_slice()
                != std::slice::from_ref(self.mon)
        {
            return Err(Error::Changed);
        }
        check_surfaces(
            &layers,
            &self.read("j/clients")?,
            self.mon,
            self.win,
            &self.at,
            self.evidence,
            &raw[0]["reserved"],
        )?;
        if !self.still(origin, moved) {
            return Err(Error::Cursor);
        }
        // Never use query_live_desktop_context's first-window fallback here.
        let focus_start = Instant::now();
        let focused =
            parse_active_window_json(&self.read("j/activewindow")?).map_err(|_| Error::Changed)?;
        if focused.as_ref() != Some(self.win)
            || focus_start.elapsed() > Duration::from_millis(2)
            || self.cancel.check().is_err()
            || Instant::now() >= self.deadline
        {
            return Err(Error::Focus);
        }
        Ok(hud)
    }
}

fn hud_bounds(layers: &str, mon: &MonitorInfo) -> Option<LogicalRect> {
    let all: serde_json::Value = serde_json::from_str(layers).ok()?;
    let layer = all.get(&mon.name)?["levels"]["2"]
        .as_array()?
        .iter()
        .find(|l| l["namespace"] == "waypilot-pill" && l["pid"] == std::process::id())?;
    let l: Layer = serde_json::from_value(layer.clone()).ok()?;
    Some(LogicalRect::new(
        l.x - f64::from(mon.x),
        l.y - f64::from(mon.y),
        l.w,
        l.h,
    ))
}

/// The caller must verify the local label against fresh pixels. The pointer is
/// dropped on every exit; a moved cursor is never followed by an unchecked click.
pub fn dispatch(
    win: &WindowInfo,
    mon: &MonitorInfo,
    rect: LogicalRect,
    gesture: Gesture,
    cancel: &Cancellation,
    task: Option<TaskStep>,
    verify: impl FnMut(Option<LogicalRect>, bool) -> Option<bool>,
) -> Result<Option<bool>, Error> {
    use waypilot_core::diagnostics::{Code, Event, emit};
    let action = match gesture {
        Gesture::Click => Code::Click,
        Gesture::Up => Code::WheelUp,
        Gesture::Down => Code::WheelDown,
    };
    emit(Event::Action {
        action,
        state: Code::Started,
    });
    let result = dispatch_checked(win, mon, rect, gesture, cancel, task, verify);
    let state = match result {
        Ok(Some(true)) => Code::Ended,
        Ok(Some(false)) => Code::Changed,
        Ok(None) => Code::Unverified,
        Err(error) => match error {
            Error::Unavailable => Code::Unavailable,
            Error::Changed => Code::Changed,
            Error::Covered => Code::Covered,
            Error::Bar => Code::Bar,
            Error::Notifications => Code::Notifications,
            Error::Identity => Code::Identity,
            Error::Focus => Code::Focus,
            Error::Cursor => Code::Cursor,
            Error::Unconfirmed => Code::Unconfirmed,
        },
    };
    emit(Event::Action { action, state });
    result
}
fn dispatch_checked(
    win: &WindowInfo,
    mon: &MonitorInfo,
    rect: LogicalRect,
    gesture: Gesture,
    cancel: &Cancellation,
    task: Option<TaskStep>,
    mut verify: impl FnMut(Option<LogicalRect>, bool) -> Option<bool>,
) -> Result<Option<bool>, Error> {
    let point = point(win, mon, rect).ok_or(Error::Changed)?;
    let (ipc, _) = resolve_hyprland_sockets().map_err(|_| Error::Unavailable)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let guard = Guard {
        ipc: &ipc,
        win,
        mon,
        at: Cursor {
            x: mon.x as f64 + point.x as f64,
            y: mon.y as f64 + point.y as f64,
        },
        cancel,
        deadline: task.as_ref().map_or(deadline, |s| deadline.min(s.deadline)),
        evidence: task.as_ref().map_or(&[], |s| s.evidence.as_slice()),
    };
    let origin = guard.cursor()?;
    if let Some(last) = task.as_ref().and_then(|s| s.previous) {
        let (x, y) = last.center();
        let expected = Cursor {
            x: f64::from(mon.x) + x.round(),
            y: f64::from(mon.y) + y.round(),
        };
        if !origin.near(&expected, 1.5) {
            return Err(Error::Cursor);
        }
    }
    std::thread::sleep(Duration::from_millis(70));
    guard.check(&origin, false)?;
    wire::perform(socket(&ipc)?, point, gesture, |moved| {
        if moved {
            std::thread::sleep(Duration::from_millis(80));
        }
        let hud = guard.check(&origin, moved)?;
        guard.verify(&origin, moved, || verify(hud, false))?;
        guard.check(&origin, moved).map(|_| ())
    })?;
    // Document reflow may leave the pre-click percentage visible for a few
    // frames. Wait for presentation without sending another input event.
    let settle_ms = if task.is_some() { 500 } else { 160 };
    for _ in 0..(settle_ms / 20) {
        std::thread::sleep(Duration::from_millis(20));
        if !guard.still(&origin, true) {
            return Ok(None);
        }
    }
    let Ok(hud) = guard.check(&origin, true) else {
        return Ok(None);
    };
    let mut result = None;
    // Keep checking for user input during post-click OCR as well. Never
    // allow a stale observation to serve as the next gesture's precondition.
    if guard
        .verify(&origin, true, || {
            result = verify(hud, true);
            Some(result.is_some())
        })
        .is_err()
        || guard.check(&origin, true).is_err()
    {
        return Ok(None);
    }
    Ok(result)
}
