use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use wayland_protocols_wlr::virtual_pointer::v1::server::{
    zwlr_virtual_pointer_manager_v1 as manager, zwlr_virtual_pointer_v1 as virtual_pointer,
};
use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New};
type ServerManager = manager::ZwlrVirtualPointerManagerV1;
type ServerPointer = virtual_pointer::ZwlrVirtualPointerV1;
#[derive(Default)]
struct Server(Vec<String>);
impl GlobalDispatch<ServerManager, ()> for Server {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ServerManager>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}
impl Dispatch<ServerManager, ()> for Server {
    fn request(
        s: &mut Self,
        _: &Client,
        _: &ServerManager,
        req: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let manager::Request::CreateVirtualPointer { id, .. } = req {
            init.init(id, ());
            s.0.push("create".into());
        }
    }
}
impl Dispatch<ServerPointer, ()> for Server {
    fn request(
        s: &mut Self,
        _: &Client,
        _: &ServerPointer,
        req: virtual_pointer::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use virtual_pointer::Request::*;
        s.0.push(match req {
            MotionAbsolute {
                x,
                y,
                x_extent,
                y_extent,
                ..
            } => format!("move {x} {y} {x_extent} {y_extent}"),
            Button { button, state, .. } => format!("button {button} {}", u32::from(state)),
            AxisDiscrete { discrete, .. } => format!("scroll {discrete}"),
            AxisSource { .. } => "source".into(),
            Frame => "frame".into(),
            Destroy => "destroy".into(),
            _ => panic!("unexpected input"),
        });
    }
}
fn isolated(advertise: bool, job: impl FnOnce(UnixStream)) -> Vec<String> {
    let (server, client) = UnixStream::pair().unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let handle = std::thread::spawn(move || {
        let mut display = Display::<Server>::new().unwrap();
        let mut dh = display.handle();
        if advertise {
            dh.create_global::<Server, ServerManager, _>(2, ());
        }
        let _client = dh.insert_client(server, Arc::new(())).unwrap();
        let mut state = Server::default();
        let start = Instant::now();
        while !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) {
            display.dispatch_clients(&mut state).unwrap();
            display.flush_clients().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        state.0
    });
    job(client);
    done.store(true, Ordering::Release);
    handle.join().unwrap()
}
#[test]
fn fractional_output_uses_logical_coordinates_and_fails_closed() {
    let desktop = waypilot_core::demo::synthetic_desktop_context();
    let mut win = desktop.active_window.unwrap();
    let mut mon = desktop.focused_monitor.unwrap();
    mon.x = -2048;
    mon.scale = 1.25;
    win.bounds = LogicalRect::new(-2000., 100., 1600., 800.);
    let rect = LogicalRect::new(100., 150., 60., 20.);
    assert_eq!(
        point(&win, &mon, rect),
        Some(Point {
            x: 130,
            y: 160,
            w: 2048,
            h: 1152
        })
    );
    let native = point(&win, &mon, rect);
    win.xwayland = true;
    assert_eq!(
        point(&win, &mon, rect),
        native,
        "XWayland also uses compositor logical units"
    );
    assert!(point(&win, &mon, LogicalRect::new(0., 0., 20., 20.)).is_none());
    assert!(point(&win, &mon, LogicalRect::new(f64::NAN, 150., 20., 20.)).is_none());
    mon.transform = 1;
    assert!(point(&win, &mon, rect).is_none());
    mon.transform = 0;
    win.app_id = "org.keepassxc.KeePassXC".into();
    assert!(point(&win, &mon, rect).is_none());
}
#[test]
fn xwayland_needs_one_matching_visible_client_on_each_check() {
    let desktop = waypilot_core::demo::synthetic_desktop_context();
    let mut win = desktop.active_window.unwrap();
    win.xwayland = true;
    win.bounds = LogicalRect::new(100., 100., 400., 300.);
    let mon = desktop.focused_monitor.unwrap();
    let at = Cursor { x: 200., y: 220. };
    let layers = serde_json::json!({&mon.name:{"levels":{"2":[],"3":[]}}}).to_string();
    let client = serde_json::json!({"at":[100,100],"size":[400,300],"workspace":{"id":win.workspace.id,"name":win.workspace.name},"mapped":true,"hidden":false,"pinned":false,"address":win.address,"xwayland":true,"class":win.app_id,"pid":win.pid,"title":win.title,"monitor":mon.id,"floating":win.floating,"fullscreen":win.fullscreen});
    let valid = |list: serde_json::Value| {
        check_surfaces(
            &layers,
            &list.to_string(),
            &mon,
            &win,
            &at,
            &[],
            &serde_json::Value::Null,
        )
        .is_ok()
    };
    assert!(valid(serde_json::json!([client])));
    for (key, value) in [
        ("xwayland", serde_json::json!(false)),
        ("monitor", serde_json::json!(999)),
        ("title", serde_json::json!("new")),
        ("class", serde_json::json!("other")),
        ("pid", serde_json::json!(null)),
        ("size", serde_json::json!([500, 300])),
        ("pinned", serde_json::json!(true)),
    ] {
        let mut drift = client.clone();
        drift[key] = value;
        assert!(!valid(serde_json::json!([drift])), "{key}");
    }
    let mut other = client.clone();
    other["address"] = "0xbeef".into();
    other["at"] = serde_json::json!([800, 100]);
    assert!(!valid(serde_json::json!([client, other])));
}
#[test]
fn rejects_another_window_layer_or_missing_surface_data() {
    let desktop = waypilot_core::demo::synthetic_desktop_context();
    let win = desktop.active_window.unwrap();
    let mon = desktop.focused_monitor.unwrap();
    let at = Cursor { x: 200., y: 220. };
    let mut layers = serde_json::json!({&mon.name:{"levels":{"2":[],"3":[]}}});
    let client = serde_json::json!({"at":[100,100],"size":[400,300],"workspace":{"id":win.workspace.id},"mapped":true,"hidden":false,"pinned":false,"address":win.address});
    let clients = serde_json::json!([client]);
    let check = |layers: &serde_json::Value, clients: &serde_json::Value| {
        check_surfaces(
            &layers.to_string(),
            &clients.to_string(),
            &mon,
            &win,
            &at,
            &[],
            &serde_json::Value::Null,
        )
        .is_ok()
    };
    assert!(check(&layers, &clients));
    assert!(!check(&layers, &serde_json::json!([])));
    assert!(!check(&layers, &serde_json::json!([{}])));
    let mut other = client.clone();
    other["address"] = "0x2".into();
    assert!(!check(&layers, &serde_json::json!([client, other])));
    let evidence = [LogicalRect::new(440., 370., 55., 24.)];
    let verify = |layers: &serde_json::Value| {
        check_surfaces(
            &layers.to_string(),
            &clients.to_string(),
            &mon,
            &win,
            &at,
            &evidence,
            &serde_json::Value::Null,
        )
        .is_ok()
    };
    assert!(verify(&layers));
    layers[&mon.name]["levels"]["3"] = serde_json::json!([{"x":480,"y":375,"w":130,"h":100}]);
    assert!(!verify(&layers));
    assert!(check(&layers, &clients));
    layers[&mon.name]["levels"]["3"] = serde_json::json!([{"x":140,"y":180,"w":130,"h":100}]);
    assert!(!check(&layers, &clients));
}

#[test]
fn cancellation_during_a_recheck_fences_the_click() {
    let desktop = waypilot_core::demo::synthetic_desktop_context();
    let cancel = Cancellation::default();
    let guard = Guard {
        ipc: Path::new("/nonexistent/waypilot-test"),
        win: desktop.active_window.as_ref().unwrap(),
        mon: &desktop.monitors[0],
        at: Cursor { x: 20., y: 20. },
        cancel: &cancel,
        deadline: Instant::now() + Duration::from_secs(5),
        evidence: &[],
    };
    let events = isolated(true, |socket| {
        let result = wire::perform(
            socket,
            Point {
                x: 20,
                y: 20,
                w: 100,
                h: 100,
            },
            Gesture::Click,
            |moved| {
                if moved {
                    guard.verify(&guard.at, true, || {
                        cancel.cancel();
                        Some(true)
                    })
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(result, Err(Error::Changed)));
    });
    assert!(events.iter().any(|e| e.starts_with("move")));
    assert!(!events.iter().any(|e| e.starts_with("button")));
}
#[test]
fn discovery_does_not_create_an_input_device() {
    for advertised in [false, true] {
        assert!(
            isolated(advertised, |socket| assert_eq!(
                wire::available(socket),
                advertised
            ))
            .is_empty()
        );
    }
}
#[test]
fn one_shot_gestures_are_framed_and_destroyed() {
    let point = Point {
        x: 500,
        y: 250,
        w: 1920,
        h: 1080,
    };
    for gesture in [Gesture::Click, Gesture::Up, Gesture::Down] {
        let events = isolated(true, |socket| {
            wire::perform(socket, point, gesture, |_| Ok(())).unwrap()
        });
        assert_eq!(&events[..3], ["create", "move 500 250 1920 1080", "frame"]);
        match gesture {
            Gesture::Click => assert_eq!(
                &events[3..],
                ["button 272 1", "frame", "button 272 0", "frame", "destroy"]
            ),
            Gesture::Up => assert_eq!(&events[3..], ["source", "scroll -1", "frame", "destroy"]),
            Gesture::Down => assert_eq!(&events[3..], ["source", "scroll 1", "frame", "destroy"]),
        }
    }
}
#[test]
fn refusal_or_drift_never_clicks() {
    let point = Point {
        x: 500,
        y: 250,
        w: 1920,
        h: 1080,
    };
    assert!(
        isolated(false, |socket| assert!(
            wire::perform(socket, point, Gesture::Click, |_| Ok(())).is_err()
        ))
        .is_empty()
    );
    let events = isolated(true, |socket| {
        assert!(
            wire::perform(socket, point, Gesture::Click, |moved| if moved {
                Err(Error::Changed)
            } else {
                Ok(())
            })
            .is_err()
        )
    });
    assert!(!events.iter().any(|e| e.starts_with("button")));
}
