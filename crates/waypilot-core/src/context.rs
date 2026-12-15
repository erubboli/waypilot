use serde::{Deserialize, Serialize};

/// Logical rectangle in Wayland compositor coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
    }
}

/// Active workspace summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub id: i32,
    pub name: String,
}

/// Active or target application window metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub address: String,
    pub app_id: String,
    pub title: String,
    pub pid: Option<i32>,
    pub workspace: WorkspaceInfo,
    pub monitor_id: Option<i32>,
    pub floating: bool,
    pub fullscreen: bool,
    pub xwayland: bool,
    pub bounds: LogicalRect,
}

/// Display / output geometry and scale metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: i32,
    pub name: String,
    pub description: String,
    pub x: i32,
    pub y: i32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub scale: f64,
    pub transform: i32,
    pub focused: bool,
    pub active_workspace: WorkspaceInfo,
}

impl MonitorInfo {
    /// Effective logical dimensions accounting for scale and 90/270-degree rotation transforms.
    pub fn logical_bounds(&self) -> LogicalRect {
        let safe_scale = if self.scale > 0.05 { self.scale } else { 1.0 };
        let rotated = matches!(self.transform % 4, 1 | 3);
        let (pw, ph) = if rotated {
            (f64::from(self.pixel_height), f64::from(self.pixel_width))
        } else {
            (f64::from(self.pixel_width), f64::from(self.pixel_height))
        };
        LogicalRect::new(
            f64::from(self.x),
            f64::from(self.y),
            pw / safe_scale,
            ph / safe_scale,
        )
    }
}

/// Snapshot of the desktop environment around a guidance request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopContext {
    pub compositor: String,
    pub demo_mode: bool,
    pub corner_rounding: u32,
    pub active_window: Option<WindowInfo>,
    pub focused_monitor: Option<MonitorInfo>,
    pub monitors: Vec<MonitorInfo>,
    #[serde(default)]
    pub workspace_windows: Vec<WindowInfo>,
}

/// Maps a PipeWire window-frame pixel rectangle `(px, py, pw, ph)` from a captured buffer
/// of `(buffer_w, buffer_h)` into monitor-local logical `layer-shell` surface coordinates.
pub fn map_window_buffer_to_monitor_overlay(
    buffer_rect: (f64, f64, f64, f64),
    buffer_size: (u32, u32),
    window_bounds: LogicalRect,
    monitor: &MonitorInfo,
) -> Option<LogicalRect> {
    if buffer_size.0 == 0
        || buffer_size.1 == 0
        || window_bounds.width <= 0.0
        || window_bounds.height <= 0.0
    {
        return None;
    }

    let scale_x = window_bounds.width / f64::from(buffer_size.0);
    let scale_y = window_bounds.height / f64::from(buffer_size.1);

    let global_x = window_bounds.x + buffer_rect.0 * scale_x;
    let global_y = window_bounds.y + buffer_rect.1 * scale_y;
    let logical_w = (buffer_rect.2 * scale_x).max(1.0);
    let logical_h = (buffer_rect.3 * scale_y).max(1.0);

    // Layer-shell overlay anchored to `monitor` uses monitor-local logical coordinates.
    let mon_bounds = monitor.logical_bounds();
    let local_x = (global_x - mon_bounds.x).clamp(0.0, (mon_bounds.width - 1.0).max(0.0));
    let local_y = (global_y - mon_bounds.y).clamp(0.0, (mon_bounds.height - 1.0).max(0.0));

    Some(LogicalRect::new(local_x, local_y, logical_w, logical_h))
}

/// Maps normalized `[0.0 .. 1000.0]` vision model coordinates within `window_bounds`
/// to monitor-local `layer-shell` logical coordinates.
pub fn map_normalized_1000_to_monitor_overlay(
    norm_box: (f64, f64, f64, f64),
    window_bounds: LogicalRect,
    monitor: &MonitorInfo,
) -> Option<LogicalRect> {
    let (xmin, ymin, xmax, ymax) = norm_box;
    if xmax < xmin || ymax < ymin {
        return None;
    }
    let clamped_xmin = xmin.clamp(0.0, 1000.0) / 1000.0;
    let clamped_ymin = ymin.clamp(0.0, 1000.0) / 1000.0;
    let clamped_xmax = xmax.clamp(0.0, 1000.0) / 1000.0;
    let clamped_ymax = ymax.clamp(0.0, 1000.0) / 1000.0;

    let global_x = window_bounds.x + clamped_xmin * window_bounds.width;
    let global_y = window_bounds.y + clamped_ymin * window_bounds.height;
    let w = ((clamped_xmax - clamped_xmin) * window_bounds.width).max(8.0);
    let h = ((clamped_ymax - clamped_ymin) * window_bounds.height).max(8.0);

    let mon_bounds = monitor.logical_bounds();
    Some(LogicalRect::new(
        global_x - mon_bounds.x,
        global_y - mon_bounds.y,
        w,
        h,
    ))
}
