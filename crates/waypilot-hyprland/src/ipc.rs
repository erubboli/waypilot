use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;
use waypilot_core::context::{DesktopContext, LogicalRect, MonitorInfo, WindowInfo, WorkspaceInfo};

#[derive(Debug, Error)]
pub enum HyprlandError {
    #[error("HYPRLAND_INSTANCE_SIGNATURE is not set in environment")]
    NotInHyprland,
    #[error("Hyprland IPC socket not found at {0}")]
    SocketMissing(PathBuf),
    #[error("Hyprland socket I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid Hyprland JSON payload: {0}")]
    InvalidJson(#[from] serde_json::Error),
}

/// Resolves Hyprland's request (`.socket.sock`) and event (`.socket2.sock`) UNIX socket paths.
pub fn resolve_hyprland_sockets() -> Result<(PathBuf, PathBuf), HyprlandError> {
    let sig = env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or(HyprlandError::NotInHyprland)?;

    let mut candidates = Vec::new();
    if let Ok(runtime_dir) = env::var("XDG_RUNTIME_DIR")
        && !runtime_dir.trim().is_empty()
    {
        candidates.push(PathBuf::from(runtime_dir).join("hypr").join(&sig));
    }
    candidates.push(PathBuf::from("/tmp/hypr").join(&sig));

    for dir in &candidates {
        let req = dir.join(".socket.sock");
        let evt = dir.join(".socket2.sock");
        if req.exists() {
            return Ok((req, evt));
        }
    }

    let fallback = candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("/tmp/hypr"))
        .join(".socket.sock");
    Err(HyprlandError::SocketMissing(fallback))
}

/// Sends a raw command (e.g. `j/activewindow`) directly over Hyprland's `.socket.sock`.
pub fn send_socket_request(socket_path: &Path, command: &str) -> Result<String, HyprlandError> {
    let mut stream = UnixStream::connect(socket_path)?;
    let timeout = Some(Duration::from_millis(600));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;

    stream.write_all(command.as_bytes())?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf)?;
    Ok(buf)
}

#[derive(Debug, Deserialize)]
struct RawWorkspace {
    #[serde(default)]
    id: i32,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct RawActiveWindow {
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    mapped: Option<bool>,
    #[serde(default)]
    hidden: Option<bool>,
    #[serde(default)]
    class: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    pid: Option<i32>,
    #[serde(default)]
    at: Option<[f64; 2]>,
    #[serde(default)]
    size: Option<[f64; 2]>,
    #[serde(default)]
    workspace: Option<RawWorkspace>,
    #[serde(default)]
    monitor: Option<i32>,
    #[serde(default)]
    floating: Option<bool>,
    #[serde(default)]
    fullscreen: Option<serde_json::Value>,
    #[serde(default)]
    xwayland: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawMonitor {
    id: i32,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default = "default_scale")]
    scale: f64,
    #[serde(default)]
    transform: i32,
    #[serde(default)]
    focused: bool,
    #[serde(default, rename = "activeWorkspace")]
    active_workspace: Option<RawWorkspace>,
}

const fn default_scale() -> f64 {
    1.0
}

#[derive(Debug, Deserialize)]
struct RawOptionResponse {
    #[serde(default)]
    int: Option<i64>,
}

fn raw_to_window_info(parsed: RawActiveWindow) -> Option<WindowInfo> {
    if parsed.mapped == Some(false) || parsed.hidden == Some(true) {
        return None;
    }
    let address = parsed.address.filter(|a| !a.is_empty() && a != "0x0")?;

    let [x, y] = parsed.at.unwrap_or([0.0, 0.0]);
    let [w, h] = parsed.size.unwrap_or([0.0, 0.0]);
    if w < 8.0 || h < 8.0 {
        return None;
    }
    let ws = parsed.workspace.unwrap_or(RawWorkspace {
        id: 1,
        name: "1".into(),
    });
    if ws.id < 0 {
        // Ignore hidden/minimized special negative scratchpads unless explicitly focused.
        return None;
    }
    let fullscreen = match parsed.fullscreen {
        Some(serde_json::Value::Bool(b)) => b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) > 0,
        _ => false,
    };

    let app_id = parsed.class.unwrap_or_else(|| "unknown".into());
    if app_id.eq_ignore_ascii_case("waypilot") || app_id.contains("waypilot") {
        return None;
    }

    Some(WindowInfo {
        address,
        app_id,
        title: parsed.title.unwrap_or_default(),
        pid: parsed.pid.filter(|&p| p > 0),
        workspace: WorkspaceInfo {
            id: ws.id,
            name: if ws.name.is_empty() {
                ws.id.to_string()
            } else {
                ws.name
            },
        },
        monitor_id: parsed.monitor,
        floating: parsed.floating.unwrap_or(false),
        fullscreen,
        xwayland: parsed.xwayland.unwrap_or(false),
        bounds: LogicalRect::new(x, y, w.max(0.0), h.max(0.0)),
    })
}

/// Parses `j/activewindow` JSON. Returns `Ok(None)` when an empty workspace returns `{}`.
pub fn parse_active_window_json(raw: &str) -> Result<Option<WindowInfo>, HyprlandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(None);
    }
    let parsed: RawActiveWindow = serde_json::from_str(trimmed)?;
    Ok(raw_to_window_info(parsed))
}

/// Parses `j/clients` JSON into visible non-Waypilot windows across open workspaces.
pub fn parse_clients_json(raw: &str) -> Result<Vec<WindowInfo>, HyprlandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Vec<RawActiveWindow> = serde_json::from_str(trimmed)?;
    Ok(parsed.into_iter().filter_map(raw_to_window_info).collect())
}

/// Parses `j/monitors` JSON payload into normalized `MonitorInfo` records.
pub fn parse_monitors_json(raw: &str) -> Result<Vec<MonitorInfo>, HyprlandError> {
    let raw_list: Vec<RawMonitor> = serde_json::from_str(raw.trim())?;
    Ok(raw_list
        .into_iter()
        .map(|m| {
            let ws = m.active_workspace.unwrap_or(RawWorkspace {
                id: 1,
                name: "1".into(),
            });
            MonitorInfo {
                id: m.id,
                name: m.name,
                description: m.description,
                x: m.x,
                y: m.y,
                pixel_width: m.width,
                pixel_height: m.height,
                scale: if m.scale > 0.05 { m.scale } else { 1.0 },
                transform: m.transform,
                focused: m.focused,
                active_workspace: WorkspaceInfo {
                    id: ws.id,
                    name: if ws.name.is_empty() {
                        ws.id.to_string()
                    } else {
                        ws.name
                    },
                },
            }
        })
        .collect())
}

/// Parses `j/getoption decoration:rounding` JSON into an unsigned pixel radius (default `0` on Omarchy).
pub fn parse_rounding_option_json(raw: &str) -> u32 {
    serde_json::from_str::<RawOptionResponse>(raw.trim())
        .ok()
        .and_then(|r| r.int)
        .and_then(|v| u32::try_from(v.max(0)).ok())
        .unwrap_or(0)
}

/// Queries live Hyprland desktop state directly over `.socket.sock`.
pub fn query_live_desktop_context() -> Result<DesktopContext, HyprlandError> {
    let (req_socket, _) = resolve_hyprland_sockets()?;
    let active_raw = send_socket_request(&req_socket, "j/activewindow")?;
    let monitors_raw = send_socket_request(&req_socket, "j/monitors")?;
    let clients_raw = send_socket_request(&req_socket, "j/clients").unwrap_or_default();
    let rounding_raw =
        send_socket_request(&req_socket, "j/getoption decoration:rounding").unwrap_or_default();

    let active_window = parse_active_window_json(&active_raw)?;
    let monitors = parse_monitors_json(&monitors_raw)?;
    let all_clients = parse_clients_json(&clients_raw).unwrap_or_default();
    let focused_monitor = monitors
        .iter()
        .find(|m| m.focused)
        .cloned()
        .or_else(|| monitors.first().cloned());
    let corner_rounding = parse_rounding_option_json(&rounding_raw);

    // Prioritize windows on currently visible workspaces across monitors first.
    let active_ws_ids: Vec<i32> = monitors.iter().map(|m| m.active_workspace.id).collect();
    let mut workspace_windows: Vec<WindowInfo> = all_clients
        .iter()
        .filter(|w| active_ws_ids.contains(&w.workspace.id))
        .cloned()
        .collect();
    if workspace_windows.is_empty() {
        workspace_windows = all_clients;
    }

    Ok(DesktopContext {
        compositor: "Hyprland".into(),
        demo_mode: false,
        corner_rounding,
        active_window: active_window.or_else(|| workspace_windows.first().cloned()),
        focused_monitor,
        monitors,
        workspace_windows,
    })
}

/// Typed representation of `.socket2.sock` streaming events used for instant
/// overlay invalidation and focus-steal aborts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HyprlandEvent {
    ActiveWindow { app_id: String, title: String },
    ActiveWindowAddress { address: String },
    Workspace { name: String },
    FocusedMonitor { monitor: String, workspace: String },
    WindowClosed { address: String },
    Other { event: String, payload: String },
}

/// Parses a single line from Hyprland's `.socket2.sock` (`EVENT>>DATA`).
pub fn parse_event_line(line: &str) -> Option<HyprlandEvent> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let (event, payload) = trimmed.split_once(">>")?;
    Some(match event {
        "activewindow" => {
            let (app_id, title) = payload.split_once(',').unwrap_or((payload, ""));
            HyprlandEvent::ActiveWindow {
                app_id: app_id.to_string(),
                title: title.to_string(),
            }
        }
        "activewindowv2" => HyprlandEvent::ActiveWindowAddress {
            address: format!("0x{}", payload.trim_start_matches("0x")),
        },
        "workspace" => HyprlandEvent::Workspace {
            name: payload.to_string(),
        },
        "focusedmon" => {
            let (mon, ws) = payload.split_once(',').unwrap_or((payload, ""));
            HyprlandEvent::FocusedMonitor {
                monitor: mon.to_string(),
                workspace: ws.to_string(),
            }
        }
        "closewindow" => HyprlandEvent::WindowClosed {
            address: format!("0x{}", payload.trim_start_matches("0x")),
        },
        _ => HyprlandEvent::Other {
            event: event.to_string(),
            payload: payload.to_string(),
        },
    })
}
