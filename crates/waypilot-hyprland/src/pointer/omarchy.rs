//! Hyprland reports layer buffers, not input masks. Omarchy keeps the bar
//! and notification deck mapped even where they accept no input. Only use
//! live layout data from the QuickShell process that owns the exact layer.
use super::{
    Duration, Error, Instant, Layer, LogicalRect, MonitorInfo, UnixStream, socket_peercred,
};
use serde_json::Value;
use std::{
    env, fs,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(super) enum Query {
    Bar,
    Notifications,
}
fn decode(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes.strip_prefix(b"OK\x1f")?.strip_suffix(b"\x1e")?).ok()
}

pub(super) fn probe(pid: u64, query: Query) -> Option<Value> {
    // Match /usr/bin/omarchy-shell's filename convention. The checksum is
    // only for discovery; use kernel peer credentials for the identity check.
    let display = env::var("WAYLAND_DISPLAY").ok()?;
    let key = format!(
        "{:x}",
        md5::compute(format!("/usr/share/omarchy/shell\n{display}"))
    );
    let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
    let mut stream =
        UnixStream::connect(dir.join(format!("omarchy-shell-{}.sock", &key[..16]))).ok()?;
    let peer = socket_peercred(&stream).ok()?;
    if peer.pid.as_raw_nonzero().get() as u64 != pid
        || peer.uid.as_raw() != fs::metadata(&dir).ok()?.uid()
        || fs::read_link(format!("/proc/{pid}/exe")).ok()? != Path::new("/usr/bin/quickshell")
    {
        return None;
    }
    let request: &[u8] = match query {
        Query::Bar => b"shell\x1fdebugBarGeometry\x1e",
        Query::Notifications => b"notifications\x1fprobe\x1e",
    };
    let budget = Duration::from_millis(80);
    let deadline = Instant::now() + budget;
    stream.set_write_timeout(Some(budget)).ok()?;
    stream.write_all(request).ok()?;
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    while bytes.len() < 32768 {
        stream
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.last() == Some(&0x1e) {
            return decode(&bytes);
        }
    }
    None
}

fn bar_strip(screen: LogicalRect, reserved: &Value, widgets: &Value) -> Option<LogicalRect> {
    let [left, top, right, bottom]: [u32; 4] = serde_json::from_value(reserved.clone()).ok()?;
    // Support a single reserved edge. Refuse ambiguous reservations or a
    // layout in transition instead of guessing the strip from the theme.
    let (w, h) = (screen.width, screen.height);
    let local = match [left, top, right, bottom] {
        [0, t @ 1..=128, 0, 0] => LogicalRect::new(0., 0., w, t.into()),
        [0, 0, 0, b @ 1..=128] => LogicalRect::new(0., h - f64::from(b), w, b.into()),
        [l @ 1..=128, 0, 0, 0] => LogicalRect::new(0., 0., l.into(), h),
        [0, 0, r @ 1..=128, 0] => LogicalRect::new(w - f64::from(r), 0., r.into(), h),
        _ => return None,
    };
    let mut visible = false;
    for widget in widgets.as_array()? {
        if !widget["visible"].as_bool()? {
            continue;
        }
        let x = widget["x"].as_f64()?;
        let y = widget["y"].as_f64()?;
        let width = widget["width"].as_f64()?;
        let height = widget["height"].as_f64()?;
        if width <= 0.
            || height <= 0.
            || !local.contains(x, y)
            || !local.contains(x + width, y + height)
        {
            return None;
        }
        visible = true;
    }
    visible.then_some(LogicalRect::new(
        screen.x + local.x,
        screen.y + local.y,
        local.width,
        local.height,
    ))
}
fn idle(state: &Value, name: &str) -> bool {
    let Some([row]) = state["surfaces"].as_array().map(Vec::as_slice) else {
        return false;
    };
    state["toasts"] == 0
        && state["expanded"] == false
        && state["keyboardMode"] == false
        && row["display"] == name
        && row["mapped"] == true
        && row["stepAside"] == false
}
pub(super) fn check_layers(
    levels: &Value,
    mon: &MonitorInfo,
    reserved: &Value,
    obstructs: impl Fn(LogicalRect) -> bool,
    query: impl Fn(u64, Query) -> Option<Value>,
) -> Result<(), Error> {
    let screen = mon.logical_bounds();
    for level in ["2", "3"] {
        for layer in levels[level].as_array().ok_or(Error::Covered)? {
            let name = layer["namespace"].as_str().unwrap_or_default();
            if matches!(name, "omarchy-bar-drag-ghost" | "omarchy-bar-move-ghost") {
                return Err(Error::Bar);
            }
            let l: Layer = serde_json::from_value(layer.clone()).map_err(|_| Error::Covered)?;
            let area = LogicalRect::new(l.x, l.y, l.w, l.h);
            if !obstructs(area) {
                continue;
            }
            let pid = layer["pid"].as_u64();
            match (level, name) {
                ("2", "omarchy-bar") if area == screen => {
                    let strip = pid
                        .and_then(|p| query(p, Query::Bar))
                        .and_then(|widgets| bar_strip(screen, reserved, &widgets))
                        .ok_or(Error::Bar)?;
                    if obstructs(strip) {
                        return Err(Error::Bar);
                    }
                }
                ("3", "omarchy-notifications")
                    if l.y == screen.y
                        && l.h == screen.height
                        && l.x + l.w == screen.x + screen.width
                        && l.w > 0.
                        && l.w < screen.width =>
                {
                    if !pid
                        .and_then(|p| query(p, Query::Notifications))
                        .is_some_and(|state| idle(&state, &mon.name))
                    {
                        return Err(Error::Notifications);
                    }
                }
                _ => return Err(Error::Covered),
            }
        }
    }
    Ok(())
}
