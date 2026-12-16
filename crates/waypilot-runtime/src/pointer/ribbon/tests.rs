use super::*;
use waypilot_core::{demo::synthetic_desktop_context, policy::UntrustedObservation};
use waypilot_grounding::GroundedElement;

fn fixture() -> (LocalLookup, GroundingSnapshot) {
    let mut ctx = synthetic_desktop_context();
    ctx.demo_mode = false;
    let mut t = LocalLookup::new(&ctx, "View").unwrap();
    t.window.app_id = "ai.storyteller.wordcraft".into();
    t.window.bounds = LogicalRect::new(100., 50., 1000., 720.);
    t.monitor.x = 0;
    t.monitor.y = 0;
    let labels = [
        ("Home", 170., 100.),
        ("Review", 590., 100.),
        ("View", 660., 100.),
        ("100%", 1040., 745.),
    ];
    let elements = labels
        .into_iter()
        .enumerate()
        .map(|(id, (name, x, y))| GroundedElement {
            id,
            text: UntrustedObservation::new(name.to_string()),
            confidence: 0.96,
            overlay_bounds: LogicalRect::new(x, y, 40., 12.),
            semantic: None,
        })
        .collect();
    let snap = GroundingSnapshot {
        window_app_id: t.window.app_id.clone(),
        window_title: t.window.title.clone(),
        buffer_size: (1000, 720),
        elapsed_ms: 0,
        cached_tiles: 0,
        total_tiles: 1,
        elements,
        accessibility: None,
    };
    (t, snap)
}
#[test]
fn stale_approval_cannot_start_a_zoom_task() {
    for xwayland in [false, true] {
        check_approval(xwayland);
    }
}
fn check_approval(xwayland: bool) {
    use crate::{LiveTarget, Runtime};
    let (mut t, mut s) = fixture();
    t.window.bounds.width = 1500.;
    s.elements[3].overlay_bounds.x += 500.;
    t.window.xwayland = xwayland;
    let mut ctx = synthetic_desktop_context();
    ctx.demo_mode = false;
    ctx.active_window = Some(t.window.clone());
    ctx.workspace_windows = vec![t.window.clone()];
    ctx.monitors = vec![t.monitor.clone()];
    ctx.focused_monitor = Some(t.monitor.clone());
    let mut runtime = Runtime::default();
    runtime.show_demo(waypilot_grounding::build_grounded_guidance("View", &s));
    let live = LiveTarget {
        ribbon: Default::default(),
        pointer_scope: Some((t.window.clone(), t.monitor.clone())),
        started: std::time::Instant::now(),
        address: t.window.address.clone(),
        pid: t.window.pid,
        app_id: t.window.app_id.clone(),
        query: "View".into(),
    };
    runtime.live_target = Some(live);
    assert!(
        runtime
            .zoom_blocker(&ctx, "View")
            .unwrap()
            .contains("ribbon")
    );
    assert!(runtime.zoom_blocker(&ctx, "Review").is_none());
    let unverified = runtime.pointer_review(&ctx, "View").unwrap();
    assert!(!unverified.can_click());
    assert_eq!(unverified.zoom_start(), None);
    runtime
        .live_target
        .as_ref()
        .unwrap()
        .ribbon
        .set(observe(&t, &s).unwrap())
        .unwrap();
    let review = runtime.pointer_review(&ctx, "View").unwrap();
    assert!(review.can_click());
    assert_eq!(review.zoom_start(), Some(100));
    assert_eq!(runtime.zoom_blocker(&ctx, "View"), None);
    // The entry keeps the goal verbatim. Only grounding uses the tab name.
    let goal = "increase zoom to 150%";
    runtime.live_target.as_mut().unwrap().query = goal.into();
    let task = runtime.pointer_review(&ctx, goal).unwrap();
    assert_eq!(task.zoom_start(), Some(100));
    assert_eq!(task.zoom_target(), Some(150));
    assert!(task.task_only());
    let mut narrow = runtime.pointer_review(&ctx, goal).unwrap();
    narrow.target.window.bounds.width = 984.;
    assert_eq!(narrow.zoom_start(), None);
    assert!(narrow.zoom_blocker().unwrap().contains("wider"));
    assert!(task.zoom_blocker().is_none());
    assert!(runtime.zoom_blocker(&ctx, goal).is_none());
    assert!(runtime.pointer_review(&ctx, "View").is_none());
    assert!(
        runtime
            .pointer_review(&ctx, "increase zoom to 120%")
            .is_none()
    );
    assert!(
        runtime
            .approve_pointer(task, &ctx, goal, waypilot_hyprland::pointer::Gesture::Click)
            .is_err()
    );
    assert!(!runtime.pointer_pending());
    runtime.live_target.as_mut().unwrap().query = "View".into();
    let mut switched = ctx.clone();
    switched.active_window.as_mut().unwrap().xwayland = !xwayland;
    switched.workspace_windows[0].xwayland = !xwayland;
    assert!(runtime.pointer_review(&switched, "View").is_none());
    assert_eq!(LocalLookup::new(&ctx, "View").is_some(), !xwayland);
    runtime.emergency_stop();
    assert_eq!(runtime.zoom_blocker(&ctx, "View"), None);
    assert!(
        runtime
            .approve_wordcraft_zoom(review, &ctx, "View")
            .is_err()
    );
    assert!(!runtime.pointer_pending());
}
#[test]
fn tabs_require_a_named_native_ribbon_not_document_text() {
    let (mut t, mut s) = fixture();
    let tab = observe(&t, &s).unwrap();
    assert_eq!(tab.percent, Some(100));
    assert!(tab.zoom_in.is_none());
    t.window.app_id = "other".into();
    assert!(observe(&t, &s).is_none());
    t.window.app_id = s.window_app_id.clone();
    s.elements[2].overlay_bounds.y = 350.;
    assert!(observe(&t, &s).is_none());
    s.elements[2].overlay_bounds.y = 100.;
    s.elements[0].confidence = 0.1;
    assert!(observe(&t, &s).is_none());
    s.elements[0].confidence = 1.;
    s.elements.push(s.elements[2].clone());
    assert!(observe(&t, &s).is_none());
}
#[test]
fn status_and_zoom_controls_are_not_guessed() {
    let (t, mut s) = fixture();
    for (label, y) in [("Zoom In", 145.), ("Zoom Out", 169.)] {
        let mut e = s.elements[2].clone();
        e.overlay_bounds.y = y;
        e.text = UntrustedObservation::new(label.to_string());
        s.elements.push(e);
    }
    assert!(observe(&t, &s).unwrap().zoom_in.is_some());
    s.elements[4].overlay_bounds.y = 300.;
    assert!(observe(&t, &s).unwrap().zoom_in.is_none());
    s.elements.push(s.elements[3].clone());
    assert_eq!(observe(&t, &s).unwrap().percent, None);
    s.elements.pop();
    s.elements[3].overlay_bounds.y = 480.;
    assert_eq!(observe(&t, &s).unwrap().percent, None);
}
#[test]
fn repeated_tooltip_text_is_not_a_new_control() {
    let (t, mut s) = fixture();
    for (label, x, y) in [
        ("Zoom In", 700., 130.),
        ("Zoom Out", 700., 156.),
        ("Zoom", 700., 200.),
        ("100%", 625., 168.),
    ] {
        let mut e = s.elements[2].clone();
        e.overlay_bounds = LogicalRect::new(x, y, 40., 12.);
        e.text = UntrustedObservation::new(label.to_string());
        s.elements.push(e);
    }
    let before = observe(&t, &s).unwrap();
    assert!(before.zoom_in.is_some());
    s.elements[5].text = UntrustedObservation::new("Zoom In".into());
    assert!(observe(&t, &s).unwrap().zoom_in.is_none());
    assert_eq!(observe_locked(&t, &s, Some(before)), Some(before));
    s.elements[4].overlay_bounds.x += 6.;
    assert!(
        observe_locked(&t, &s, Some(before))
            .unwrap()
            .zoom_in
            .is_none()
    );
    s.elements[4].overlay_bounds.x -= 6.;
    s.elements.pop();
    assert!(
        observe_locked(&t, &s, Some(before))
            .unwrap()
            .zoom_in
            .is_none()
    );
}
#[test]
fn verified_sequence_stops_at_goal_and_never_repeats_uncertain_steps() {
    let (t, s) = fixture();
    let initial = observe(&t, &s).unwrap();
    let opened = Ribbon {
        zoom_in: Some(LogicalRect::new(650., 140., 40., 14.)),
        ..initial
    };
    let mut log = vec![];
    let result = run(initial, 150, |before, action| {
        log.push(action);
        Some(match action {
            Step::View => opened,
            Step::Increase => Ribbon {
                percent: Some(before.percent? + 10),
                ..before
            },
        })
    });
    assert!(result);
    assert_eq!(
        log,
        [
            Step::View,
            Step::Increase,
            Step::Increase,
            Step::Increase,
            Step::Increase,
            Step::Increase
        ]
    );
    let mut steps = 0;
    assert!(run(opened, 120, |before, _| {
        steps += 1;
        Some(Ribbon {
            percent: Some(before.percent? + 10),
            ..before
        })
    }));
    assert_eq!(steps, 2);
    for requested in [100, 105, 151, 160, 65535] {
        assert!(!run(opened, requested, |_, _| panic!("invalid goal")));
    }
    for unexpected in [None, Some(100), Some(120), Some(150)] {
        let mut calls = 0;
        assert!(!run(opened, 150, |before, _| {
            calls += 1;
            Some(Ribbon {
                percent: unexpected,
                ..before
            })
        }));
        assert_eq!(calls, 1);
    }
    for percent in [None, Some(90), Some(103), Some(150), Some(160)] {
        assert!(!run(Ribbon { percent, ..initial }, 150, |_, _| panic!(
            "ineligible"
        )));
    }
    let mut calls = 0;
    assert!(!run(initial, 150, |_, _| {
        calls += 1;
        None
    }));
    assert_eq!(calls, 1);
}
