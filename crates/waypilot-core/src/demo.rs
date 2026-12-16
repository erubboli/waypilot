use crate::annotations::{Annotation, AnnotationKind, GuidancePlan, GuidanceStep};
use crate::context::{DesktopContext, LogicalRect, MonitorInfo, WindowInfo, WorkspaceInfo};

/// Synthetic desktop context for offline Demo Mode and headless CI tests.
pub fn synthetic_desktop_context() -> DesktopContext {
    let workspace = WorkspaceInfo {
        id: 2,
        name: "2".into(),
    };
    let monitor = MonitorInfo {
        id: 0,
        name: "DP-1".into(),
        description: "Synthetic Omarchy Reference Display".into(),
        x: 0,
        y: 0,
        pixel_width: 2560,
        pixel_height: 1440,
        scale: 1.0,
        transform: 0,
        focused: true,
        active_workspace: workspace.clone(),
    };
    let window = WindowInfo {
        address: "0x55d8f0demo01".into(),
        app_id: "org.gimp.GIMP".into(),
        title: "banner-hero.xcf - GNU Image Manipulation Program".into(),
        pid: Some(4242),
        workspace,
        monitor_id: Some(0),
        floating: false,
        fullscreen: false,
        xwayland: false,
        bounds: LogicalRect::new(24.0, 48.0, 2512.0, 1368.0),
    };

    DesktopContext {
        compositor: "Hyprland (Demo Fixture)".into(),
        demo_mode: true,
        corner_rounding: 0,
        active_window: Some(window.clone()),
        focused_monitor: Some(monitor.clone()),
        monitors: vec![monitor],
        workspace_windows: vec![window],
    }
}

/// Generates an interactive 3-step visual guidance walkthrough adapted to the
/// focused monitor geometry so users can verify click-through rings, arrows, and step badges
/// offline with zero API keys.
pub fn synthetic_guidance_plan(question: &str, monitor_size: (f64, f64)) -> GuidancePlan {
    let (mw, mh) = (monitor_size.0.max(640.0), monitor_size.1.max(480.0));
    let prompt_note = if question.trim().is_empty() {
        "How do I export the current canvas as a lossless PNG?"
    } else {
        question.trim()
    };

    GuidancePlan {
        summary: format!(
            "Offline Demo Guidance for: \"{prompt_note}\" (100% click-through overlay — try clicking behind the rings!)"
        ),
        provider_label: "demo/offline-fixture".into(),
        steps: vec![
            GuidanceStep {
                index: 1,
                snapshot_target: None,
                instruction: "Open the File menu in the top-left application toolbar.".into(),
                rationale:
                    "Export actions live under File -> Export As (Shift+Ctrl+E) rather than Save."
                        .into(),
                annotations: vec![
                    Annotation {
                        id: "demo-step-1-ring".into(),
                        label: "1 · File Menu".into(),
                        target_bounds: LogicalRect::new(48.0, 64.0, 96.0, 36.0),
                        confidence: 0.98,
                        kind: AnnotationKind::Ring,
                    },
                    Annotation {
                        id: "demo-step-1-arrow".into(),
                        label: "Click straight through this ring".into(),
                        target_bounds: LogicalRect::new(48.0, 64.0, 96.0, 36.0),
                        confidence: 0.98,
                        kind: AnnotationKind::Arrow {
                            from_offset: (110.0, 75.0),
                        },
                    },
                ],
            },
            GuidanceStep {
                index: 2,
                snapshot_target: None,
                instruction: "Choose 'Export As…' and set the filename extension to `.png`.".into(),
                rationale: "Appending `.png` selects the lossless PNG encoder automatically."
                    .into(),
                annotations: vec![
                    Annotation {
                        id: "demo-step-2-ring".into(),
                        label: "2 · Filename (.png)".into(),
                        target_bounds: LogicalRect::new(mw * 0.30, mh * 0.28, 320.0, 42.0),
                        confidence: 0.95,
                        kind: AnnotationKind::Ring,
                    },
                    Annotation {
                        id: "demo-step-2-badge".into(),
                        label: "Type name ending in .png".into(),
                        target_bounds: LogicalRect::new(mw * 0.30, mh * 0.28, 320.0, 42.0),
                        confidence: 0.95,
                        kind: AnnotationKind::StepBadge { step_number: 2 },
                    },
                ],
            },
            GuidanceStep {
                index: 3,
                snapshot_target: None,
                instruction: "Confirm Export in the bottom-right dialog action bar.".into(),
                rationale:
                    "Waypilot stays in Guidance-Only mode; you stay in control of the final save."
                        .into(),
                annotations: vec![
                    Annotation {
                        id: "demo-step-3-ring".into(),
                        label: "3 · Confirm Export".into(),
                        target_bounds: LogicalRect::new(mw * 0.62, mh * 0.68, 130.0, 40.0),
                        confidence: 0.94,
                        kind: AnnotationKind::Ring,
                    },
                    Annotation {
                        id: "demo-step-3-arrow".into(),
                        label: "Press Enter or click Export".into(),
                        target_bounds: LogicalRect::new(mw * 0.62, mh * 0.68, 130.0, 40.0),
                        confidence: 0.94,
                        kind: AnnotationKind::Arrow {
                            from_offset: (-120.0, -70.0),
                        },
                    },
                ],
            },
        ],
    }
}
