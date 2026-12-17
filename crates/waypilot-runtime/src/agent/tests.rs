use super::*;
use std::cell::Cell;
use waypilot_core::{
    annotations::{GuidancePlan, GuidanceStep},
    context::LogicalRect,
    demo::synthetic_desktop_context,
    snapshot::Thumbnail,
};

fn fixture(changes: &[(&str, Proposal)], goal: &str) -> (Runtime, DesktopContext) {
    let mut ctx = synthetic_desktop_context();
    ctx.demo_mode = false;
    let thumbnail = Thumbnail::new(vec![0; 300], (10, 10)).unwrap();
    let steps = changes
        .iter()
        .enumerate()
        .map(|(i, (label, proposal))| {
            let mut mark = thumbnail.target(
                (10, 10),
                LogicalRect::new(1., 1., 2., 2.),
                Some(label.to_string()),
            );
            mark.proposal = Some(proposal.clone());
            GuidanceStep {
                index: i as u32 + 1,
                instruction: "untrusted prose".into(),
                rationale: String::new(),
                annotations: vec![],
                snapshot_target: Some(mark),
            }
        })
        .collect();
    let mut rt = Runtime::default();
    rt.show_demo(GuidancePlan {
        summary: String::new(),
        provider_label: "test".into(),
        steps,
    });
    rt.walk = rt.prepare(crate::Prompt::New(goal.into()), "test".into());
    (rt, ctx)
}

#[test]
fn split_action_labels_require_unique_adjacent_whole_words() {
    use waypilot_core::policy::UntrustedObservation;
    use waypilot_grounding::{GroundedElement, GroundingSnapshot};
    let (mut rt, ctx) = fixture(
        &[("Blank document", Proposal::Press)],
        "create a new blank document",
    );
    rt.state.active_plan.as_mut().unwrap().steps[0]
        .snapshot_target
        .as_mut()
        .unwrap()
        .pointer_hint = true;
    let task = rt
        .suggested_task(&ctx, "create a new blank document")
        .unwrap();
    let word = |id, text: &str, x| GroundedElement {
        id,
        text: UntrustedObservation::new(text.into()),
        overlay_bounds: LogicalRect::new(x, 200., 40., 12.),
        confidence: 0.93,
        semantic: None,
    };
    let mut scan = GroundingSnapshot {
        window_app_id: task.target.window.app_id.clone(),
        window_title: task.target.window.title.clone(),
        buffer_size: (1600, 900),
        elapsed_ms: 0,
        cached_tiles: 0,
        total_tiles: 1,
        accessibility: None,
        elements: vec![word(1, "Blank", 400.), word(2, "document", 450.)],
    };
    let bounds = task
        .resolve_scan(&scan, Instant::now())
        .unwrap()
        .annotations()
        .next()
        .unwrap()
        .target_bounds;
    assert_eq!(bounds, LogicalRect::new(400., 200., 90., 12.));
    scan.elements.push(word(3, "Blank document", 600.));
    assert!(task.resolve_scan(&scan, Instant::now()).is_err());
    scan.elements.pop();
    scan.elements[1].confidence = 0.75;
    assert!(task.resolve_scan(&scan, Instant::now()).is_err());
    scan.elements[1] = word(2, "document", 560.);
    assert!(task.resolve_scan(&scan, Instant::now()).is_err());
    scan.elements = vec![word(1, "Delete Blank document", 400.)];
    assert!(task.resolve_scan(&scan, Instant::now()).is_err());
}

#[test]
fn visual_press_requires_a_hint_and_fresh_local_evidence_before_approval() {
    use waypilot_core::policy::UntrustedObservation;
    use waypilot_grounding::{GroundedElement, GroundingSnapshot};
    for xwayland in [true, false] {
        let goal = "show me how the document will look";
        let (mut rt, mut ctx) = fixture(&[("Preview", Proposal::Press)], goal);
        ctx.active_window.as_mut().unwrap().xwayland = xwayland;
        ctx.workspace_windows = vec![ctx.active_window.clone().unwrap()];
        assert!(rt.suggested_task(&ctx, goal).is_none());
        rt.state.active_plan.as_mut().unwrap().steps[0]
            .snapshot_target
            .as_mut()
            .unwrap()
            .pointer_hint = true;
        let task = rt.suggested_task(&ctx, goal).unwrap();
        assert!(task.visual());
        assert!(task.review(&Cancellation::default(), || true).is_err());
        let bounds = LogicalRect::new(400., 200., 45., 18.);
        let mut snapshot = GroundingSnapshot {
            window_app_id: task.target.window.app_id.clone(),
            window_title: task.target.window.title.clone(),
            buffer_size: (1600, 900),
            elapsed_ms: 0,
            cached_tiles: 0,
            total_tiles: 1,
            accessibility: None,
            elements: vec![GroundedElement {
                id: 42,
                text: UntrustedObservation::new("Preview".to_string()),
                overlay_bounds: bounds,
                confidence: 0.96,
                semantic: None,
            }],
        };
        let review = task.resolve_scan(&snapshot, Instant::now()).unwrap();
        assert_eq!(review.annotations().next().unwrap().target_bounds, bounds);
        assert!(
            rt.approve_task(&ctx, "edited", review, Cancellation::default())
                .is_none()
        );
        snapshot.elements.push(snapshot.elements[0].clone());
        assert!(task.resolve_scan(&snapshot, Instant::now()).is_err());
        snapshot.elements.pop();
        snapshot.elements[0].confidence = 0.84;
        assert!(task.resolve_scan(&snapshot, Instant::now()).is_err());
        snapshot.elements[0].confidence = 0.96;
        let review = task.resolve_scan(&snapshot, Instant::now()).unwrap();
        let grant = rt
            .approve_task(&ctx, goal, review, Cancellation::default())
            .unwrap();
        rt.end_navigation();
        assert_eq!(
            grant.run(|| true, |_| panic!("cancelled")),
            Report::Stopped { actions: 0 }
        );
        assert!(rt.suggested_task(&ctx, goal).is_none());
    }
}

#[test]
#[ignore = "requires a private 2560x1440 headless Wayland display with the blank document fixture"]
fn visual_hint_to_real_window_scan_and_guarded_dispatch() {
    assert_eq!(
        std::env::var("XDG_RUNTIME_DIR").as_deref(),
        Ok("/run/fixture")
    );
    assert_eq!(std::env::var("HOME").as_deref(), Ok("/home/fixture"));
    assert!(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none());
    let goal = "increase zoom to 150%";
    let (mut rt, mut ctx) = fixture(&[("View", Proposal::Press)], goal);
    let mark = rt.state.active_plan.as_mut().unwrap().steps[0]
        .snapshot_target
        .as_mut()
        .unwrap();
    mark.pointer_hint = true;
    mark.proposal = None;
    let w = ctx.active_window.as_mut().unwrap();
    w.xwayland = true;
    w.title = "test - WordCraft".into();
    w.app_id = "ai.storyteller.wordcraft".into();
    w.bounds = LogicalRect::new(0., 0., 2048., 1152.);
    ctx.workspace_windows = vec![w.clone()];
    let mon = &mut ctx.monitors[0];
    mon.x = 0;
    mon.y = 0;
    mon.scale = 1.25;
    mon.pixel_width = 2560;
    mon.pixel_height = 1440;
    mon.name = "HEADLESS-1".into();
    ctx.focused_monitor = Some(mon.clone());
    let task = rt.suggested_task(&ctx, goal).unwrap();
    let token = Cancellation::default();
    let review = task
        .review_click(&token, || true, LogicalRect::new(680., 900., 640., 240.))
        .unwrap();
    assert!(review.annotations().next().unwrap().target_bounds.x > 300.);
    let approved = rt.approve_task(&ctx, goal, review, token).unwrap();
    assert_eq!(
        approved.run(|| true, |_| {}),
        Report::Click(Err(waypilot_hyprland::pointer::Error::Unavailable))
    );
    rt.end_navigation();
    assert_eq!(rt.goal(), Some(goal));
    assert!(rt.visual_attempted());
}

#[test]
#[ignore = "requires a private headless XWayland start window with no Hyprland IPC"]
fn blank_template_fixture() {
    assert_eq!(
        std::env::var("XDG_RUNTIME_DIR").as_deref(),
        Ok("/run/fixture")
    );
    assert_eq!(std::env::var("HOME").as_deref(), Ok("/home/fixture"));
    assert!(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none());
    let goal = "create a new document blank";
    let (mut rt, mut ctx) = fixture(&[("Blank document", Proposal::Press)], goal);
    let win = ctx.active_window.as_mut().unwrap();
    win.xwayland = true;
    win.title = "WordCraft".into();
    win.app_id = "ai.storyteller.wordcraft".into();
    win.bounds = LogicalRect::new(0., 0., 984., 1102.);
    ctx.workspace_windows = vec![win.clone()];
    let mon = &mut ctx.monitors[0];
    mon.x = 0;
    mon.y = 0;
    mon.scale = 1.25;
    mon.pixel_width = 1230;
    mon.pixel_height = 1378;
    mon.name = "HEADLESS-1".into();
    ctx.focused_monitor = Some(mon.clone());
    let cancel = Cancellation::default();
    rt.state.active_plan.as_mut().unwrap().steps[0]
        .snapshot_target
        .as_mut()
        .unwrap()
        .pointer_hint = true;
    let task = rt
        .suggested_task(&ctx, goal)
        .expect("blank template eligible");
    let grant = rt.authorize_click(&ctx, goal, &task, cancel).unwrap();
    let result = grant
        .run(
            LogicalRect::new(200., 880., 580., 200.),
            || true,
            |cue| {
                assert!(cue.target_bounds.contains(310., 269.));
                true
            },
        )
        .unwrap();
    assert_eq!(
        result,
        Report::Click(Err(waypilot_hyprland::pointer::Error::Unavailable))
    );
    rt.end_navigation();
    assert!(rt.suggested_task(&ctx, goal).is_none());
}

#[test]
fn scope_survives_only_the_exact_preview_and_matching_model_suggestion() {
    let goal = "create a new document blank";
    let (mut rt, ctx) = fixture(&[("Blank document", Proposal::Press)], goal);
    let mut plan = rt.state.active_plan.take().unwrap();
    plan.steps[0].snapshot_target.as_mut().unwrap().pointer_hint = true;
    let (tx, rx) = std::sync::mpsc::channel();
    rt.start(move |_| {
        let mut info = crate::PreviewInfo::new(crate::FrameStamp::default(), false);
        info.click_label = Some("Blank document".into());
        crate::await_consent(tx, b"frame", info)?;
        Ok(plan)
    });
    rt.walk = rt.prepare(crate::Prompt::New(goal.into()), "codex".into());
    rt.pending.as_mut().unwrap().preview = Some(rx);
    let start = Instant::now();
    while rt.take_preview().is_none() {
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    }
    assert!(rt.preview_click(&ctx, "different").is_none());
    let scope = rt.preview_click(&ctx, goal).unwrap();
    rt.approve_preview();
    assert!(rt.preview_click(&ctx, goal).is_none());
    loop {
        if let Some(result) = rt.poll() {
            result.unwrap();
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::yield_now();
    }
    assert!(rt.navigation.is_none());
    let mut task = rt.suggested_task(&ctx, goal).unwrap();
    assert!(scope.matches(&task));
    task.generation += 1;
    assert!(!scope.matches(&task));
    task.generation -= 1;
    task.target.label = "Preview".into();
    assert!(!scope.matches(&task));
    task.target.label = "Blank document".into();
    task.target.window.address.push('1');
    assert!(!scope.matches(&task));
}

#[test]
fn preview_only_offers_one_user_named_control_and_never_a_guess() {
    let candidate = |goal: &str, targets: &[&str]| named_control(goal, targets.iter().copied());
    assert_eq!(
        candidate("create a new document blank", &["Recent", "Blank document"]).as_deref(),
        Some("Blank document")
    );
    assert_eq!(candidate("make the page larger", &["Zoom In"]), None);
    assert_eq!(
        candidate("blank document", &["Blank document", "Blank document"]),
        None
    );
    assert_eq!(
        candidate("open settings and zoom in", &["Settings", "Zoom In"]),
        None
    );
    assert_eq!(candidate("delete file", &["Delete file"]), None);
}

#[test]
fn run_click_requires_the_reviewed_goal_window_and_unused_turn() {
    let (mut rt, mut ctx) = fixture(&[("Blank document", Proposal::Press)], "start fresh");
    rt.state.active_plan.as_mut().unwrap().steps[0]
        .snapshot_target
        .as_mut()
        .unwrap()
        .pointer_hint = true;
    let task = rt.suggested_task(&ctx, "start fresh").unwrap();
    assert!(
        rt.authorize_click(&ctx, "changed", &task, Cancellation::default())
            .is_none()
    );
    let win = ctx.active_window.clone();
    ctx.active_window = None;
    assert!(
        rt.authorize_click(&ctx, "start fresh", &task, Cancellation::default())
            .is_none()
    );
    ctx.active_window = win;
    let grant = rt
        .authorize_click(&ctx, "start fresh", &task, Cancellation::default())
        .unwrap();
    rt.emergency_stop();
    assert!(
        grant
            .run(
                LogicalRect::new(0., 0., 1., 1.),
                || panic!("cancelled"),
                |_| panic!("cancelled")
            )
            .is_err()
    );
    assert!(
        rt.authorize_click(&ctx, "start fresh", &task, Cancellation::default())
            .is_none()
    );
}

#[test]
fn reject_partial_plans_changed_goals_and_mixed_authority() {
    let a = ("Show grid", Proposal::SetChecked(true));
    let b = ("Theme", Proposal::Select);
    for extra in [
        ("show grid", Proposal::SetChecked(false)),
        ("Delete", Proposal::SetChecked(true)),
        ("Find", Proposal::Fill),
        ("Preview", Proposal::Press),
        ("File", Proposal::Menus(vec!["File".into()])),
    ] {
        let (rt, ctx) = fixture(&[a.clone(), extra], "example");
        assert!(rt.suggested_task(&ctx, "example").is_none());
    }
    let (mut rt, mut ctx) = fixture(&[a, b], "example");
    assert!(rt.suggested_task(&ctx, "example").is_some());
    assert!(rt.suggested_task(&ctx, "edited").is_none());
    ctx.active_window.as_mut().unwrap().xwayland = true;
    assert!(rt.suggested_task(&ctx, "example").is_none());
    ctx.active_window.as_mut().unwrap().xwayland = false;
    rt.state.active_plan.as_mut().unwrap().steps[1].snapshot_target = None;
    assert!(rt.suggested_task(&ctx, "example").is_none());
}

#[test]
#[ignore = "requires private GTK3 Broadway display and accessibility bus"]
fn native_tasks_recheck_real_widgets_and_stop_on_external_changes() {
    use std::process::{Child, Command};
    assert_eq!(std::env::var("GDK_BACKEND").as_deref(), Ok("broadway"));
    struct App(Child);
    impl Drop for App {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    // Two independent UI configurations, with no application identifiers in policy.
    for (check, label, from, to) in [
        ("Show grid", "Zoom", "100%", "150%"),
        ("Word wrap", "Theme", "Light", "Dark"),
    ] {
        let app = App(Command::new("python3")
            .args([
                "-c",
                r#"
import gi,os,sys
gi.require_version('Gtk','3.0')
from gi.repository import Gtk
win=Gtk.Window(title='Task fixture '+str(os.getpid()))
win.set_default_size(400,200)
box=Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
check=Gtk.CheckButton(label=sys.argv[1]); box.pack_start(check,False,False,0)
combo=Gtk.ComboBoxText(); combo.get_accessible().set_name(sys.argv[2])
for value in sys.argv[3:]: combo.append_text(value)
combo.set_active(0); box.pack_start(combo,False,False,0)
win.add(box);win.show_all();Gtk.main()
"#,
                check,
                label,
                from,
                to,
            ])
            .spawn()
            .unwrap());
        let goal = format!("Enable {check} and set {label} to {to}");
        let (mut rt, mut ctx) = fixture(
            &[
                (check, Proposal::SetChecked(true)),
                (label, Proposal::Select),
            ],
            &goal,
        );
        let win = ctx.active_window.as_mut().unwrap();
        win.pid = Some(app.0.id() as i32);
        win.title = format!("Task fixture {}", app.0.id());
        ctx.workspace_windows = vec![win.clone()];
        let task = rt.suggested_task(&ctx, &goal).unwrap();
        let token = Cancellation::default();
        let start = Instant::now();
        let review = loop {
            if let Ok(ticket) = task.review(&token, || true) {
                break ticket;
            }
            assert!(
                start.elapsed() < Duration::from_secs(7),
                "cannot review {label}"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        let stale = task.review(&token, || true).unwrap();
        assert_eq!(review.annotations().count(), 2);
        let mut attempts = vec![];
        let wrong = task.review(&token, || true).unwrap();
        assert!(
            rt.approve_task(&ctx, "edited", wrong, token.clone())
                .is_none()
        );
        let revoked = task.review(&token, || true).unwrap();
        let grant = rt
            .approve_task(&ctx, &goal, revoked, Cancellation::default())
            .unwrap();
        rt.end_navigation();
        assert_eq!(
            grant.run(|| true, |_| panic!("revoked")),
            Report::Stopped { actions: 0 }
        );
        let grant = rt
            .approve_task(&ctx, &goal, review, Cancellation::default())
            .unwrap();
        let result = grant.run(|| true, |step| attempts.push(step.to_string()));
        rt.end_navigation();
        assert_eq!(
            result,
            Report::Verified {
                changes: 2,
                actions: 2
            },
            "{attempts:?}"
        );
        assert_eq!(
            rt.approve_task(&ctx, &goal, stale, Cancellation::default())
                .unwrap()
                .run(|| true, |_| panic!("replay")),
            Report::Verified {
                changes: 2,
                actions: 0
            }
        );
        assert!(task.review(&token, || true).is_err());
    }
}

#[test]
fn reobserves_and_skips_effects_already_satisfied_without_replaying() {
    let state = Cell::new([false, false, false]);
    let mut sent = vec![];
    let result = drive(
        3,
        || true,
        |i| {
            if state.get()[i] {
                Observation::Satisfied
            } else {
                Observation::Ready(i)
            }
        },
        |i| {
            sent.push(i);
            let mut next = state.get();
            next[i] = true;
            next[1] = true;
            state.set(next);
            true
        },
    );
    assert_eq!(
        result,
        Report::Verified {
            changes: 3,
            actions: 2
        }
    );
    assert_eq!(sent, [0, 2]);
}

#[test]
fn no_retries_or_scope_expansion_on_uncertainty_drift_or_interruption() {
    for confirmed in [false, true] {
        let mut sent = 0;
        let result = drive(
            2,
            || true,
            Observation::Ready,
            |_| {
                sent += 1;
                confirmed
            },
        );
        assert_eq!(sent, 1);
        assert!(matches!(result, Report::Stopped { .. }));
    }
    let mut sent = 0;
    let result = drive(
        2,
        || true,
        |i| {
            if i == 1 {
                Observation::Unknown
            } else {
                Observation::Ready(i)
            }
        },
        |_| {
            sent += 1;
            true
        },
    );
    assert_eq!(sent, 0);
    assert!(matches!(result, Report::Stopped { .. }));
    let active = Cell::new(true);
    let result = drive(
        1,
        || active.get(),
        |i| {
            active.set(false);
            Observation::Ready(i)
        },
        |_| panic!("cancelled"),
    );
    assert!(matches!(result, Report::Stopped { .. }));
}

#[test]
fn values_must_match_one_entire_live_option_in_the_user_goal() {
    assert_eq!(option("make it 150%", &["100%", "150%"]), Some("150%"));
    assert_eq!(option("set to 1150%", &["150%"]), None);
    assert_eq!(option("use large or small", &["Large", "Small"]), None);
    assert_eq!(
        option("use landscape", &["Landscape", "Portrait"]),
        Some("Landscape")
    );
    assert_eq!(option("set 12.5", &["12", "5"]), None);
}
