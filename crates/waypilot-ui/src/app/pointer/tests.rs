use super::*;
use gtk4::{gio, glib};
use std::time::{Duration, Instant};
use waypilot_core::{context::LogicalRect, demo::synthetic_desktop_context};

fn wait_until(mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(12);
    let ctx = glib::MainContext::default();
    while !ready() {
        assert!(Instant::now() < until, "timed out waiting for HUD");
        ctx.iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "private headless Wayland session with a maximized Wordcraft fixture, no Hyprland IPC"]
fn zoom_prompt_reaches_a_visible_run_button_then_reports_refusal() {
    // Require the isolated fixture display; the missing Hyprland socket
    // makes dispatch fail before a virtual device can be created.
    assert!(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none());
    assert_eq!(std::env::var("XDG_RUNTIME_DIR").unwrap(), "/run/fixture");
    gtk4::init().unwrap();
    let monitor = gtk4::gdk::Display::default()
        .unwrap()
        .monitors()
        .item(0)
        .unwrap()
        .downcast::<gtk4::gdk::Monitor>()
        .unwrap();
    assert_eq!(monitor.connector().as_deref(), Some("HEADLESS-1"));
    let app = gtk4::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let st = super::super::build_ui(
        &app,
        super::super::GuiLaunchOptions {
            force_demo: true,
            ..Default::default()
        },
    );
    let (entry, run) = {
        let mut s = st.borrow_mut();
        let mut ctx = synthetic_desktop_context();
        ctx.demo_mode = false;
        let mut win = ctx.active_window.clone().unwrap();
        win.app_id = "ai.storyteller.wordcraft".into();
        win.title = "test - WordCraft".into();
        win.xwayland = true;
        let g = monitor.geometry();
        win.bounds = LogicalRect::new(0., 0., g.width().into(), g.height().into());
        ctx.workspace_windows = vec![win.clone()];
        ctx.active_window = Some(win);
        let mon = &mut ctx.monitors[0];
        mon.name = "HEADLESS-1".into();
        mon.scale = 1.25;
        mon.pixel_width = (f64::from(g.width()) * mon.scale).round() as u32;
        mon.pixel_height = (f64::from(g.height()) * mon.scale).round() as u32;
        ctx.focused_monitor = Some(mon.clone());
        s.context = ctx;
        s.force_demo = false;
        s.refresh = super::super::Refresh::Running;
        s.dock.clear_top();
        let panel = Panel::new(
            &s.drawer_revealer_box,
            &gtk4::Box::new(gtk4::Orientation::Vertical, 0),
            true,
        );
        let run = panel.zoom.clone();
        s.pointer = Some(panel);
        s.sync_widgets();
        (s.entry.clone(), run)
    };
    UiState::connect_pointer(&st);
    let trace = (std::env::var("XDG_STATE_HOME").as_deref() == Ok("/run/fixture/state"))
        .then(|| waypilot_core::diagnostics::start().unwrap());
    let verify_trace = |expected: &str| {
        if let Some(session) = trace {
            session.finish().unwrap();
            let log = std::fs::read_to_string("/run/fixture/state/waypilot/diagnostics/last.jsonl")
                .unwrap();
            assert!(log.contains(expected), "{log}");
            assert!(log.contains("\"control\":\"enter\""));
            assert!(log.contains("\"route\":\"local_pointer\""));
            assert!(log.contains("\"text\":\"increase zoom to 150%\""));
            if expected.contains("unavailable") {
                assert!(log.contains("\"control\":\"approve_zoom\""));
            }
            for private in [
                "unsubmitted draft",
                "test - WordCraft",
                "ai.storyteller",
                "gesture_queued",
            ] {
                assert!(!log.contains(private));
            }
        }
    };
    entry.set_text("unsubmitted draft");
    entry.set_text("increase zoom to 150%");
    entry.emit_activate();
    wait_until(|| run.is_mapped());
    if monitor.geometry().width() == 984 {
        let s = st.borrow();
        assert_eq!(s.phase_chip.text(), "BLOCKED");
        assert!(!run.is_sensitive());
        assert!(!s.session.pointer_pending());
        let reason = s.pointer.as_ref().unwrap().description.text();
        assert!(reason.contains("wider"), "{reason}");
        verify_trace("\"blocked\"");
        return;
    }
    assert_eq!(st.borrow().phase_chip.text(), "AWAITING APPROVAL");
    assert!(!st.borrow().session.pointer_pending());
    assert!(
        run.is_sensitive(),
        "{}",
        st.borrow().pointer.as_ref().unwrap().description.text()
    );
    assert_eq!(run.label().as_deref(), Some("Approve & run · zoom to 150%"));
    assert!(st.borrow().step_detail_label.text().is_empty());
    run.emit_clicked();
    assert_eq!(st.borrow().phase_chip.text(), "RUNNING");
    wait_until(|| !st.borrow().session.pointer_pending());
    let s = st.borrow();
    assert_eq!(s.phase_chip.text(), "TASK ENDED");
    assert!(
        s.guidance_summary.text().contains("unavailable"),
        "{}",
        s.guidance_summary.text()
    );
    assert!(!run.is_mapped());
    verify_trace("\"unavailable\"");
}
