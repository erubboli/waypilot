//! A separate, user-requested name search. No portal identity or pixel mapping.
use waypilot_core::{
    annotations::{Annotation, AnnotationKind},
    context::{DesktopContext, MonitorInfo, WindowInfo},
    policy::SensitiveShield,
    worker::Cancellation,
};
use waypilot_grounding::accessibility::locate_control;

#[derive(Clone, PartialEq)]
pub struct LocalLookup {
    pub label: String,
    pub window: WindowInfo,
    pub monitor: MonitorInfo,
}

impl LocalLookup {
    pub fn new(context: &DesktopContext, label: &str) -> Option<Self> {
        // AT-SPI geometry is not necessarily in compositor units on XWayland.
        Self::for_pointer(context, label).filter(|target| !target.window.xwayland)
    }

    /// Region OCR and virtual pointer motion use the same compositor space.
    pub(crate) fn for_pointer(context: &DesktopContext, label: &str) -> Option<Self> {
        let window = context.active_window.as_ref()?;
        let monitor = context
            .monitors
            .iter()
            .find(|m| Some(m.id) == window.monitor_id)?;
        if context.demo_mode
            || (window.xwayland && window.app_id.eq_ignore_ascii_case("unknown"))
            || window.address.is_empty()
            || window.app_id.is_empty()
            || window.pid.is_none_or(|id| id <= 0)
            || window.title.trim().is_empty()
            || !monitor.focused
            || monitor.name.is_empty()
            || monitor.transform != 0
            || monitor.active_workspace.id != window.workspace.id
            || !SensitiveShield::default()
                .evaluate_window(window)
                .is_allowed()
            || label.trim().is_empty()
            || label.chars().count() > 64
            || label.chars().any(char::is_control)
        {
            return None;
        }
        let mut peers = context
            .workspace_windows
            .iter()
            .filter(|w| w.pid == window.pid && w.title == window.title);
        if peers.next() != Some(window) || peers.next().is_some() {
            return None;
        }
        Some(Self {
            label: label.into(),
            window: window.clone(),
            monitor: monitor.clone(),
        })
    }

    pub fn still_focused(&self, context: &DesktopContext) -> bool {
        Self::for_pointer(context, &self.label).as_ref() == Some(self)
    }

    pub fn search(&self, cancel: &Cancellation) -> Option<Annotation> {
        if self.window.xwayland {
            return None;
        }
        let target_bounds = locate_control(&self.window, &self.monitor, &self.label, cancel)?;
        Some(Annotation {
            id: "accessible-control".into(),
            label: self.label.clone(),
            target_bounds,
            confidence: 1.,
            kind: AnnotationKind::Ring,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waypilot_core::demo::synthetic_desktop_context;
    #[test]
    fn requires_a_unique_live_identity_on_the_focused_output() {
        let mut ctx = synthetic_desktop_context();
        assert!(LocalLookup::new(&ctx, "Export").is_none());
        ctx.demo_mode = false;
        let initial = LocalLookup::new(&ctx, "Export").unwrap();
        ctx.workspace_windows.push(ctx.workspace_windows[0].clone());
        ctx.workspace_windows[1].address = "other".into();
        assert!(LocalLookup::new(&ctx, "Export").is_none());
        ctx.workspace_windows.pop();
        ctx.active_window.as_mut().unwrap().bounds.x += 1.;
        assert!(LocalLookup::new(&ctx, "Export").is_none());
        ctx.workspace_windows[0].bounds.x += 1.;
        assert!(LocalLookup::new(&ctx, "Export").unwrap() != initial);
        ctx.monitors[0].active_workspace.id += 1;
        assert!(LocalLookup::new(&ctx, "Export").is_none());
    }
}
