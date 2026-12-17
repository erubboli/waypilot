//! Wordcraft's English ribbon. A label in the document is not a tab. The only
//! batch task is a fixed display change, not an interpreter for model output.
use super::{LocalLookup, LogicalRect, same_label_bounds};
use waypilot_core::diagnostics::{Code, Event, emit};
use waypilot_grounding::{GroundedElement, GroundingSnapshot};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Ribbon {
    pub(super) tab: LogicalRect,
    percent: Option<u16>,
    zoom_in: Option<LogicalRect>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Step {
    View,
    Increase,
}

fn exact(s: &GroundingSnapshot, label: &str) -> Option<LogicalRect> {
    let mut found = s
        .elements
        .iter()
        .filter(|el| el.text.as_untrusted().trim().eq_ignore_ascii_case(label));
    let item = found.next()?;
    (found.next().is_none() && confident(item)).then_some(item.overlay_bounds)
}
fn confident(item: &GroundedElement) -> bool {
    (0.85..=1.).contains(&item.confidence) && item.semantic.is_none()
}
fn status(s: &GroundingSnapshot, right: f64, bottom: f64) -> Option<u16> {
    let mut candidates = s.elements.iter().filter(|e| {
        let (x, y) = e.overlay_bounds.center();
        (0.0..=110.).contains(&(right - x))
            && (0.0..=36.).contains(&(bottom - y))
            && e.text.as_untrusted().contains('%')
    });
    let first = candidates.next();
    let count = usize::from(first.is_some()) + candidates.count();
    let result = first.filter(|e| count == 1 && confident(e)).and_then(|e| {
        let digits = e.text.as_untrusted().trim().strip_suffix('%')?;
        if digits.len() != 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok()
    });
    let state = match first {
        None => Code::MissingTarget,
        Some(_) if count > 1 => Code::Ambiguous,
        Some(e) if !confident(e) => Code::LowConfidence,
        Some(_) if result.is_none() => Code::Malformed,
        _ => Code::Verified,
    };
    emit(Event::Readout {
        candidates: count,
        confidence: first.map(|e| e.confidence),
        state,
    });
    result
}
fn zoom_button(s: &GroundingSnapshot, tab: LogicalRect) -> Option<LogicalRect> {
    let plus = exact(s, "Zoom In")?;
    let minus = exact(s, "Zoom Out")?;
    let dy = plus.y - tab.y;
    ((14.0..=110.).contains(&dy)
        && (10.0..=45.).contains(&(minus.y - plus.y))
        && (plus.x - minus.x).abs() < 15.)
        .then_some(plus)
}
// Hovering shows a tooltip that repeats “Zoom In” below the button and
// obscures Zoom Out. Only an already established pair may use this path.
// Require the exact same hit plus two independent group landmarks.
fn locked_label(s: &GroundingSnapshot, locked: LogicalRect, label: &str) -> Option<LogicalRect> {
    let mut hits = s.elements.iter().filter(|e| {
        let (x, y) = e.overlay_bounds.center();
        locked.contains(x, y)
    });
    let hit = hits.next()?;
    if hits.next().is_some()
        || !confident(hit)
        || !hit.text.as_untrusted().eq_ignore_ascii_case(label)
        || !same_label_bounds(locked, hit.overlay_bounds)
    {
        return None;
    }
    Some(hit.overlay_bounds)
}
fn locked_zoom(s: &GroundingSnapshot, locked: LogicalRect) -> Option<LogicalRect> {
    let hit = locked_label(s, locked, "Zoom In")?;
    let (x, y) = locked.center();
    let landmark = |name: &str, dx: f64, dy: f64| {
        s.elements.iter().any(|e| {
            let (a, b) = e.overlay_bounds.center();
            confident(e)
                && e.text.as_untrusted() == name
                && (a - x - dx).abs() < 16.
                && (b - y - dy).abs() < 12.
        })
    };
    (landmark("Zoom", 0., 70.) && landmark("100%", -75., 38.)).then_some(hit)
}

pub(crate) fn observe(t: &LocalLookup, s: &GroundingSnapshot) -> Option<Ribbon> {
    observe_locked(t, s, None)
}
pub(super) fn observe_locked(
    t: &LocalLookup,
    s: &GroundingSnapshot,
    prior: Option<Ribbon>,
) -> Option<Ribbon> {
    if !waypilot_grounding::is_wordcraft(&t.window.app_id)
        || t.window.app_id != s.window_app_id
        || t.window.title != s.window_title
        || !waypilot_core::snapshot::ribbon_tab(&t.label)
    {
        return None;
    }
    let bounds = t.window.bounds;
    let left = bounds.x - f64::from(t.monitor.x);
    let top = bounds.y - f64::from(t.monitor.y);
    let tab = if let Some(prior) = prior {
        // Hover text can repeat the tab name on a different row. A prior
        // observation only permits a match inside the original tab itself.
        locked_label(s, prior.tab, &t.label)?
    } else {
        exact(s, &t.label)?
    };
    let (cx, cy) = tab.center();
    if !(0.0..=110.).contains(&(cy - top))
        || cy - top > bounds.height * 0.25
        || !(0.0..=bounds.width).contains(&(cx - left))
        || tab.height > 30.
        || tab.width > 145.
    {
        return None;
    }
    let peers = [
        "Home",
        "Insert",
        "Draw",
        "Design",
        "Layout",
        "References",
        "Mailings",
        "Review",
        "View",
        "Help",
    ]
    .into_iter()
    .filter_map(|name| exact(s, name))
    .filter(|rect| {
        let (x, y) = rect.center();
        (y - cy).abs() <= 6. && (x - cx).abs() > 20. && (x - cx).abs() < 640.
    })
    .count();
    if peers < 2 {
        return None;
    }
    Some(Ribbon {
        tab,
        percent: status(s, left + bounds.width, top + bounds.height),
        zoom_in: zoom_button(s, tab).or_else(|| locked_zoom(s, prior?.zoom_in?)),
    })
}
impl Ribbon {
    pub(super) fn zoom_visible(self) -> bool {
        self.zoom_in.is_some()
    }
    pub(super) fn zoom_blocker(self, goal: u16) -> (Code, &'static str) {
        match self.percent {
            Some(current) if current == goal => (
                Code::AtGoal,
                "Wordcraft is already at the requested zoom. No action needed.",
            ),
            Some(current) if current > goal => (
                Code::AboveGoal,
                "The current zoom is higher than requested. This task only increases zoom.",
            ),
            Some(_) => (
                Code::UnexpectedState,
                "Start at 100%, 110%, 120%, 130% or 140%, then locate View again.",
            ),
            None => (
                Code::MissingReadout,
                "Cannot verify the bottom-right zoom percentage. Check the status bar and review again.",
            ),
        }
    }
    pub(super) fn start(self, goal: u16) -> Option<u16> {
        self.percent.filter(|p| {
            crate::LocalRequest::valid_zoom(goal) && (100..goal).contains(p) && p % 10 == 0
        })
    }
    pub(super) fn bounds(self, step: Step) -> Option<LogicalRect> {
        match step {
            Step::View => Some(self.tab),
            Step::Increase => self.zoom_in,
        }
    }
    pub(super) fn unchanged(self, now: Self) -> bool {
        same_label_bounds(self.tab, now.tab)
            && self.percent == now.percent
            && match (self.zoom_in, now.zoom_in) {
                (Some(a), Some(b)) => same_label_bounds(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}
/// No retries: each successful increase must produce the next exact readout.
pub(super) fn run(
    mut state: Ribbon,
    goal: u16,
    mut gesture: impl FnMut(Ribbon, Step) -> Option<Ribbon>,
) -> bool {
    let Some(start) = state.start(goal) else {
        return false;
    };
    if state.zoom_in.is_none() {
        let Some(open) = gesture(state, Step::View) else {
            return false;
        };
        emit(Event::Action {
            action: Code::View,
            state: if open.zoom_in.is_none() {
                Code::MissingTarget
            } else if open.percent != Some(start) || !same_label_bounds(state.tab, open.tab) {
                Code::Changed
            } else {
                Code::Verified
            },
        });
        if !same_label_bounds(state.tab, open.tab)
            || open.percent != Some(start)
            || open.zoom_in.is_none()
        {
            return false;
        }
        state = open;
    }
    let locked = state;
    for expected in ((start + 10)..=goal).step_by(10) {
        let Some(next) = gesture(state, Step::Increase) else {
            return false;
        };
        emit(Event::Action {
            action: Code::Increase,
            state: if next.percent == Some(expected) {
                Code::Verified
            } else if next.percent == state.percent {
                Code::Unchanged
            } else {
                Code::UnexpectedState
            },
        });
        if next.percent != Some(expected)
            || !locked.unchanged(Ribbon {
                percent: locked.percent,
                ..next
            })
        {
            return false;
        }
        state = next;
    }
    true
}
