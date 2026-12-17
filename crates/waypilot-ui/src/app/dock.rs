//! HUD placement is independent of the capture session and walkthrough.
use super::{Edge, LogicalRect, UiState, layer_shell};
use gtk4::{gdk, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

#[cfg(test)]
mod tests;

const SIDE: i32 = 16;
const TOP: i32 = 36;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Position {
    bottom: bool,
    align: Align,
}

impl Position {
    fn bounds(self, screen: LogicalRect, width: f64, height: f64) -> LogicalRect {
        let x = match self.align {
            Align::Left => f64::from(SIDE),
            Align::Center => (screen.width - width) / 2.,
            Align::Right => screen.width - width - f64::from(SIDE),
        };
        let y = if self.bottom {
            screen.height - height - f64::from(SIDE)
        } else {
            f64::from(TOP)
        };
        LogicalRect::new(x, y, width, height)
    }

    fn apply(self, window: &gtk4::ApplicationWindow) {
        layer_shell::set_anchor(window, Edge::Top, !self.bottom);
        layer_shell::set_anchor(window, Edge::Bottom, self.bottom);
        layer_shell::set_anchor(window, Edge::Left, self.align == Align::Left);
        layer_shell::set_anchor(window, Edge::Right, self.align == Align::Right);
        layer_shell::set_margin(window, Edge::Top, if self.bottom { 0 } else { TOP });
        layer_shell::set_margin(window, Edge::Bottom, if self.bottom { SIDE } else { 0 });
        layer_shell::set_margin(
            window,
            Edge::Left,
            if self.align == Align::Left { SIDE } else { 0 },
        );
        layer_shell::set_margin(
            window,
            Edge::Right,
            if self.align == Align::Right { SIDE } else { 0 },
        );
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Dock {
    expanded: Position,
    strip: Option<Position>,
}
impl Dock {
    fn position(self) -> Position {
        self.strip.unwrap_or(self.expanded)
    }
    fn tucked(self) -> bool {
        self.strip.is_some()
    }
    fn toggle(&mut self) {
        self.strip = if self.tucked() {
            None
        } else {
            Some(Position {
                bottom: !self.expanded.bottom,
                align: Align::Right,
            })
        };
    }
    fn avoid(&mut self, screen: LogicalRect, size: (f64, f64), target: LogicalRect) -> bool {
        let current = self.position();
        let overlaps = |p: Position| {
            let hud = p.bounds(screen, size.0, size.1);
            let padding = 16.;
            hud.x < target.x + target.width + padding
                && hud.x + hud.width + padding > target.x
                && hud.y < target.y + target.height + padding
                && hud.y + hud.height + padding > target.y
        };
        if !overlaps(current) {
            return false;
        }
        let opposite = Position {
            bottom: !current.bottom,
            ..current
        };
        for next in [opposite, current].into_iter().flat_map(|p| {
            [p.align, Align::Right, Align::Left, Align::Center].map(|align| Position { align, ..p })
        }) {
            if (self.tucked() && next.align != Align::Right) || overlaps(next) {
                continue;
            }
            if self.tucked() {
                self.strip = Some(next);
            } else {
                self.expanded = next;
            }
            return true;
        }
        false
    }
    fn move_hud(&mut self) {
        if let Some(strip) = &mut self.strip {
            strip.bottom = !strip.bottom;
            return;
        }
        // First move always clears the default top-center footprint.
        self.expanded.bottom = !self.expanded.bottom;
        if !self.expanded.bottom {
            self.expanded.align = if self.expanded.align == Align::Center {
                Align::Right
            } else {
                Align::Center
            };
        }
    }
}

pub(super) struct Controls {
    dock: Dock,
    window: glib::WeakRef<gtk4::ApplicationWindow>,
    expanded: Vec<gtk4::Widget>,
    wordmark: gtk4::Label,
    tuck: gtk4::Button,
    pub(super) watch: gtk4::Button,
    move_btn: gtk4::Button,
    anchored: bool,
}
impl Controls {
    pub(super) fn new(
        window: &gtk4::ApplicationWindow,
        anchored: bool,
        top: &gtk4::Box,
        wordmark: &gtk4::Label,
        expanded: Vec<gtk4::Widget>,
    ) -> Self {
        let move_btn = gtk4::Button::with_label("Move");
        move_btn.set_tooltip_text(Some("Move Waypilot to another edge (Ctrl+Shift+M)"));
        move_btn.set_visible(anchored);
        let tuck = gtk4::Button::with_label("Tuck");
        tuck.set_tooltip_text(Some(
            "Shrink or restore Waypilot without losing this step (Ctrl+M)",
        ));
        let watch = gtk4::Button::with_label("Watch once");
        watch.set_visible(false);
        watch.set_tooltip_text(Some(
            "Watch for one change in the shared window. No automatic cloud upload.",
        ));
        for button in [&watch, &move_btn, &tuck] {
            button.add_css_class("wp-ghost-btn");
            top.append(button);
        }
        if anchored {
            Position::default().apply(window);
        }
        Self {
            dock: Dock::default(),
            window: window.downgrade(),
            expanded,
            wordmark: wordmark.clone(),
            tuck,
            watch,
            move_btn,
            anchored,
        }
    }

    pub(super) fn sharing(&self, active: bool) {
        self.wordmark.set_text(if self.dock.tucked() && active {
            "SHARING"
        } else if waypilot_core::diagnostics::enabled() {
            "DEBUG · logs questions"
        } else {
            "WAYPILOT"
        });
    }

    pub(super) fn task(&self, ready: bool, enabled: bool, watching: bool, review: bool) {
        self.watch.set_visible(self.dock.tucked() && ready);
        self.watch.set_sensitive(enabled || watching);
        self.watch
            .set_label(if watching { "Stop watch" } else { "Watch once" });
        if self.dock.tucked() {
            self.tuck
                .set_label(if review { "Review frame" } else { "Restore" });
        }
    }

    pub(super) fn show_auto_stop(&self) {
        self.watch.set_visible(self.dock.tucked());
        self.watch.set_sensitive(true);
        self.watch.set_label("Stop auto");
    }

    pub(super) fn exclusion(&self, screen: LogicalRect) -> Option<LogicalRect> {
        let window = self.window.upgrade()?;
        let (w, h) = (window.width(), window.height());
        (self.anchored && w > 0 && h > 0)
            .then(|| self.dock.position().bounds(screen, w.into(), h.into()))
    }

    /// Only an independently verified, monitor-local accessibility rectangle
    /// can reach this path. Portal pixels cannot determine desktop placement.
    pub(super) fn avoid_control(&mut self, monitor: &super::MonitorInfo, rect: LogicalRect) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if !self.anchored || window.width() <= 0 || window.height() <= 0 {
            return;
        }
        let Some(output) = window
            .surface()
            .and_then(|surface| surface.display().monitor_at_surface(&surface))
        else {
            return;
        };
        if output.connector().as_deref() != Some(monitor.name.as_str()) {
            return;
        }
        if self.dock.avoid(
            monitor.logical_bounds(),
            (window.width().into(), window.height().into()),
            rect,
        ) {
            self.dock.position().apply(&window);
        }
    }
    pub(super) fn clear_top(&mut self) {
        if !self.dock.position().bottom {
            self.change(true, false);
        }
    }
    pub(super) fn change(&mut self, move_only: bool, sharing: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if move_only {
            self.dock.move_hud();
        } else {
            self.dock.toggle();
            let tucked = self.dock.tucked();
            self.tuck.grab_focus();
            for widget in &self.expanded {
                widget.set_visible(!tucked);
            }
            self.tuck.set_label(if tucked { "Restore" } else { "Tuck" });
            self.sharing(sharing);
            window.set_default_size(if tucked { 1 } else { 580 }, 1);
        }
        if self.anchored {
            self.dock.position().apply(&window);
        }
    }
}

pub(super) fn connect(state: &Rc<RefCell<UiState>>, window: &gtk4::ApplicationWindow) {
    let s = state.borrow();
    use super::{Hud, trace_button};
    trace_button(&s.dock.tuck, Hud::TuckRestore);
    trace_button(&s.dock.move_btn, Hud::Move);
    for (button, move_only) in [(&s.dock.tuck, false), (&s.dock.move_btn, true)] {
        let weak = Rc::downgrade(state);
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                let mut s = state.borrow_mut();
                let sharing = s.share.running();
                s.dock.change(move_only, sharing);
                s.render_walkthrough();
            }
        });
    }
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let tuck = s.dock.tuck.clone();
    let move_btn = s.dock.move_btn.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if mods.contains(gdk::ModifierType::CONTROL_MASK)
            && matches!(key, gdk::Key::m | gdk::Key::M)
        {
            if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                if move_btn.is_visible() {
                    move_btn.emit_clicked();
                }
            } else {
                tuck.emit_clicked();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
}
