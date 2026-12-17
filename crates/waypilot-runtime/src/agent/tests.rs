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
