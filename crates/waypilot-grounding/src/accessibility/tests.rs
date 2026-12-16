use super::*;
use waypilot_core::demo::synthetic_desktop_context;

#[test]
fn accessibility_only_never_falls_back_to_pixel_capture() {
    let ctx = synthetic_desktop_context();
    let mut win = ctx.active_window.unwrap();
    win.pid = None;
    win.app_id = "chromium".into();
    let snap = crate::inspect_accessible_window(&win, &ctx.focused_monitor.unwrap()).unwrap();
    assert_eq!(snap.buffer_size, (0, 0));
    assert_eq!(snap.total_tiles, 0);
    let plan = crate::build_grounded_guidance("Settings", &snap);
    assert_eq!(plan.provider_label, "local/atspi");
    assert!(plan.summary.contains("--force-renderer-accessibility"));
    assert!(plan.steps.is_empty());
}

#[test]
fn cancelled_scan_returns_no_labels() {
    let ctx = synthetic_desktop_context();
    let token = Cancellation::default();
    token.cancel();
    let result = discover(
        &ctx.active_window.unwrap(),
        &ctx.focused_monitor.unwrap(),
        None,
        &token,
    );
    assert_eq!(result.report.status, Status::Cancelled);
    assert!(result.elements.is_empty());
}

#[test]
fn neighboring_semantic_controls_do_not_form_one_phrase() {
    let mut snap = crate::semantic_snapshot(&synthetic_desktop_context().active_window.unwrap());
    fuse(
        &mut snap.elements,
        vec![control("File", 10.), control("Edit", 102.)],
    );
    assert!(
        crate::build_grounded_guidance("\"File Edit\"", &snap)
            .steps
            .is_empty()
    );
    let plan = crate::build_grounded_guidance("Edit", &snap);
    assert_eq!(plan.steps.len(), 1);
    assert!(plan.steps[0].rationale.contains("AT-SPI2"));
}

fn control(label: &str, x: f64) -> GroundedElement {
    GroundedElement {
        id: 0,
        text: UntrustedObservation::new(label.into()),
        overlay_bounds: LogicalRect::new(x, 20., 90., 30.),
        confidence: 1.,
        semantic: Some(SemanticInfo {
            role: "button".into(),
            description: None,
            enabled: true,
            focused: false,
            checked: false,
            expanded: false,
            ocr_confirmed: false,
        }),
    }
}

#[test]
fn local_search_requires_one_enabled_exact_match_and_complete_scan() {
    let mut controls = vec![control("Export", 20.)];
    assert_eq!(
        unique_control(Status::Ready, &controls, "Export"),
        Some(controls[0].overlay_bounds)
    );
    for label in ["", "port", "Export as PDF"] {
        assert_eq!(unique_control(Status::Ready, &controls, label), None);
    }
    assert_eq!(unique_control(Status::Truncated, &controls, "Export"), None);
    controls.push(control("Export", 60.));
    assert_eq!(unique_control(Status::Ready, &controls, "Export"), None);
    controls.pop();
    controls[0].semantic.as_mut().unwrap().enabled = false;
    assert_eq!(unique_control(Status::Ready, &controls, "Export"), None);
}

#[test]
fn semantic_bounds_win_without_erasing_other_ocr_or_repeated_controls() {
    let mut word = control("export", 10.);
    word.semantic = None;
    word.overlay_bounds = LogicalRect::new(24., 24., 50., 16.);
    let mut canvas = word.clone();
    canvas.text = UntrustedObservation::new("drawing".into());
    canvas.overlay_bounds.y = 120.;
    let mut elements = vec![word, canvas];
    fuse(
        &mut elements,
        vec![
            control("Export", 10.),
            control("Export", 200.),
            control("Settings", 320.),
        ],
    );
    assert_eq!(elements.len(), 4);
    assert_eq!(elements[0].overlay_bounds.width, 90.);
    assert!(elements[0].semantic.as_ref().unwrap().ocr_confirmed);
    assert!(!elements[1].semantic.as_ref().unwrap().ocr_confirmed);
    assert_eq!(elements[2].text.as_untrusted(), "Settings");
    assert!(elements[3].semantic.is_none());
    assert_eq!(
        elements.iter().map(|e| e.id).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
}

#[test]
fn password_and_hidden_nodes_are_not_candidates() {
    assert!(!interactive(Role::PasswordText));
    assert!(interactive(Role::Button));
    assert!(!visible(StateSet::new(State::Visible)));
    assert!(!visible(StateSet::new(
        State::Visible | State::Showing | State::Defunct
    )));
    assert!(visible(StateSet::new(State::Visible | State::Showing)));
}

#[test]
fn projects_window_local_coordinates_and_rejects_off_surface_rectangles() {
    let ctx = synthetic_desktop_context();
    let mut win = ctx.active_window.unwrap();
    let mut mon = ctx.focused_monitor.unwrap();
    mon.x = -1200;
    mon.y = 20;
    mon.scale = 1.5;
    win.bounds = LogicalRect::new(-1150., 100., 600., 400.);
    assert_eq!(
        project((10, 20, 80, 25), &win, &mon, None),
        Some(LogicalRect::new(60., 100., 80., 25.))
    );
    for rect in [
        (0, 0, 0, 1),
        (590, 20, 30, 20),
        (i32::MIN, 0, 1, 1),
        (0, i32::MAX, 20, 5),
    ] {
        assert!(project(rect, &win, &mon, None).is_none());
    }
    assert!(
        project(
            (10, 20, 80, 25),
            &win,
            &mon,
            Some(LogicalRect::new(55., 90., 110., 45.))
        )
        .is_none()
    );
}

#[test]
fn refuses_protected_or_unidentifiable_targets_before_connecting() {
    let ctx = synthetic_desktop_context();
    let mut window = ctx.active_window.unwrap();
    let monitor = ctx.focused_monitor.unwrap();
    window.pid = None;
    assert_eq!(
        discover(&window, &monitor, None, &Cancellation::default())
            .report
            .status,
        Status::Unmatched
    );
    window.pid = Some(123);
    window.app_id = "Bitwarden".into();
    assert_eq!(
        discover(&window, &monitor, None, &Cancellation::default())
            .report
            .status,
        Status::Protected
    );
}
