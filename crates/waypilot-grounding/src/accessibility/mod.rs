//! Read-only AT-SPI discovery and a separate, opt-in menu navigation capability.
mod bus;
pub use bus::{controls, menus};
#[cfg(test)]
mod tests;

use super::{Cancellation, GroundedElement};
use atspi::{Role, State, StateSet};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use waypilot_core::{
    context::{LogicalRect, MonitorInfo, WindowInfo},
    policy::{SensitiveShield, UntrustedObservation},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SemanticInfo {
    pub role: String,
    pub description: Option<UntrustedObservation<String>>,
    pub enabled: bool,
    pub focused: bool,
    pub checked: bool,
    pub expanded: bool,
    pub ocr_confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ready,
    Empty,
    Unmatched,
    Unavailable,
    TimedOut,
    Protected,
    Cancelled,
    Truncated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub status: Status,
    pub elapsed_ms: u64,
    pub controls: usize,
    pub hint: Option<String>,
}

pub(crate) struct Scan {
    pub report: Report,
    pub elements: Vec<GroundedElement>,
}

pub(crate) fn discover(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
    cancel: &Cancellation,
) -> Scan {
    let start = Instant::now();
    let (status, elements) = if !SensitiveShield::default()
        .evaluate_window(window)
        .is_allowed()
    {
        (Status::Protected, vec![])
    } else if window.pid.is_none_or(|pid| pid <= 0) || window.title.trim().is_empty() {
        (Status::Unmatched, vec![])
    } else if cancel.check().is_err() {
        (Status::Cancelled, vec![])
    } else {
        async_io::block_on(async {
            let scan = bus::scan(window, monitor, exclusion);
            let deadline = async {
                while start.elapsed() < Duration::from_millis(350) {
                    if cancel.check().is_err() {
                        return Status::Cancelled;
                    }
                    async_io::Timer::after(Duration::from_millis(10)).await;
                }
                Status::TimedOut
            };
            match futures_util::future::select(std::pin::pin!(scan), std::pin::pin!(deadline)).await
            {
                futures_util::future::Either::Left((result, _)) => {
                    result.unwrap_or((Status::Unavailable, vec![]))
                }
                futures_util::future::Either::Right((status, _)) => (status, vec![]),
            }
        })
    };
    let id = window.app_id.to_ascii_lowercase();
    let hint = (elements.is_empty()
        && matches!(status, Status::Empty | Status::Unmatched)
        && [
            "chrome", "chromium", "electron", "brave", "vivaldi", "code-oss",
        ]
        .iter()
        .any(|name| id.contains(name)))
    .then(|| {
        "No accessible controls. Try restarting the app with --force-renderer-accessibility."
            .to_owned()
    });
    Scan {
        report: Report {
            status,
            controls: elements.len(),
            elapsed_ms: start.elapsed().as_millis() as u64,
            hint,
        },
        elements,
    }
}

/// Independent local label search. No video, model coordinates or OCR fallback.
pub fn locate_control(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    label: &str,
    cancel: &Cancellation,
) -> Option<LogicalRect> {
    let scan = discover(window, monitor, None, cancel);
    cancel.check().ok()?;
    unique_control(scan.report.status, &scan.elements, label)
}

fn unique_control(
    status: Status,
    controls: &[GroundedElement],
    label: &str,
) -> Option<LogicalRect> {
    let label = label.trim();
    if status != Status::Ready || label.is_empty() {
        return None;
    }
    let mut matches = controls
        .iter()
        .filter(|el| el.text.as_untrusted().trim().eq_ignore_ascii_case(label));
    let el = matches.next()?;
    (matches.next().is_none() && el.semantic.as_ref()?.enabled).then_some(el.overlay_bounds)
}

fn interactive(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::PushButtonMenu
            | Role::MenuItem
            | Role::Menu
            | Role::PageTab
            | Role::Text
            | Role::Entry
            | Role::CheckBox
            | Role::ComboBox
            | Role::Slider
            | Role::Link
            | Role::ToggleButton
            | Role::RadioButton
            | Role::CheckMenuItem
            | Role::RadioMenuItem
            | Role::SpinButton
    )
}

fn visible(states: StateSet) -> bool {
    states.contains(State::Showing)
        && states.contains(State::Visible)
        && !states.contains(State::Defunct)
}

fn project(
    extents: (i32, i32, i32, i32),
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
) -> Option<LogicalRect> {
    let (x, y, w, h) = extents;
    if x < 0
        || y < 0
        || w <= 0
        || h <= 0
        || f64::from(x.checked_add(w)?) > window.bounds.width
        || f64::from(y.checked_add(h)?) > window.bounds.height
    {
        return None;
    }
    let output = monitor.logical_bounds();
    let rect = LogicalRect::new(
        window.bounds.x - output.x + f64::from(x),
        window.bounds.y - output.y + f64::from(y),
        w.into(),
        h.into(),
    );
    if rect.x < 0.
        || rect.y < 0.
        || rect.x + rect.width > output.width
        || rect.y + rect.height > output.height
        || exclusion.is_some_and(|hud| intersection(hud, rect) > 0.)
    {
        return None;
    }
    Some(rect)
}

fn intersection(a: LogicalRect, b: LogicalRect) -> f64 {
    let w = ((a.x + a.width).min(b.x + b.width) - a.x.max(b.x)).max(0.);
    let h = ((a.y + a.height).min(b.y + b.height) - a.y.max(b.y)).max(0.);
    w * h
}

fn overlaps(a: LogicalRect, b: LogicalRect) -> bool {
    let area = intersection(a, b);
    let iou = area / (a.width * a.height + b.width * b.height - area);
    // Small OCR labels can sit entirely within a padded button.
    iou >= 0.4 || area >= 0.9 * a.width * a.height
}

pub(crate) fn fuse(elements: &mut Vec<GroundedElement>, controls: Vec<GroundedElement>) {
    for mut control in controls {
        let same = |el: &GroundedElement| {
            el.text
                .as_untrusted()
                .trim()
                .eq_ignore_ascii_case(control.text.as_untrusted().trim())
                && overlaps(el.overlay_bounds, control.overlay_bounds)
        };
        if elements.iter().any(|el| el.semantic.is_some() && same(el)) {
            continue;
        }
        let before = elements.len();
        elements.retain(|el| el.semantic.is_some() || !same(el));
        if let Some(meta) = &mut control.semantic {
            meta.ocr_confirmed = elements.len() != before;
        }
        elements.push(control);
    }
    super::reading_order(elements, |el| el.overlay_bounds);
    for (i, el) in elements.iter_mut().enumerate() {
        el.id = i + 1;
    }
}
