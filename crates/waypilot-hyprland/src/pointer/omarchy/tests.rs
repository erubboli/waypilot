use super::*;
use serde_json::json;

fn shell() -> Value {
    json!({"2":[{"namespace":"omarchy-bar","pid":42,"x":0,"y":0,"w":2048,"h":1152}],"3":[{"namespace":"omarchy-notifications","pid":42,"x":1649,"y":0,"w":399,"h":1152}]})
}
fn check(layers: &Value, y: f64, toasts: usize) -> Result<(), Error> {
    let mut mon = waypilot_core::demo::synthetic_desktop_context()
        .monitors
        .remove(0);
    mon.x = 0;
    mon.y = 0;
    mon.pixel_width = 2560;
    mon.pixel_height = 1440;
    mon.scale = 1.25;
    mon.transform = 0;
    check_layers(
        layers,
        &mon,
        &json!([0, 26, 0, 0]),
        |area| area.contains(1800., y),
        |pid, request| {
            if pid != 42 {
                return None;
            }
            Some(match request {
                Query::Bar => json!([{"visible":true,"x":8,"y":0,"width":27,"height":26}]),
                Query::Notifications => {
                    json!({"toasts":toasts,"expanded":false,"keyboardMode":false,"surfaces":[{"display":mon.name,"mapped":true,"stepAside":false}]})
                }
            })
        },
    )
}
#[test]
fn transparent_extents_are_not_the_bar_input_strip() {
    assert!(check(&shell(), 84., 0).is_ok());
    assert!(check(&shell(), 12., 0).is_err());
    assert!(matches!(check(&shell(), 84., 1), Err(Error::Notifications)));
}
#[test]
fn unknown_layers_dragging_and_unverified_owners_stop_dispatch() {
    for path in ["/2/0/pid", "/3/0/pid", "/2/0/w", "/3/0/h"] {
        let mut layers = shell();
        // Keep the test point inside the altered buffer.
        *layers.pointer_mut(path).unwrap() = json!(1900);
        assert!(check(&layers, 84., 0).is_err(), "{path}");
    }
    for name in [
        "omarchy-bar-drag-ghost",
        "omarchy-bar-move-ghost",
        "foreign",
    ] {
        let mut layers = shell();
        layers["3"].as_array_mut().unwrap().push(
            json!({"namespace":name,"x":if name=="foreign"{1780}else{0},"y":55,"w":40,"h":90}),
        );
        assert!(check(&layers, 84., 0).is_err());
    }
    let mut layers = shell();
    layers["2"][0]["namespace"] = json!("other");
    assert!(check(&layers, 84., 0).is_err());
}
#[test]
fn reservations_must_match_the_live_widgets() {
    let screen = LogicalRect::new(0., 0., 2048., 1152.);
    let widgets = json!([{"visible":true,"x":8,"y":0,"width":30,"height":26}]);
    for reserved in [
        json!([0, 0, 0, 0]),
        json!([0, 25, 0, 0]),
        json!([0, 26, 12, 0]),
        json!([0, 0, 0, 26]),
        Value::Null,
    ] {
        assert!(bar_strip(screen, &reserved, &widgets).is_none());
    }
    assert!(bar_strip(screen, &json!([0, 26, 0, 0]), &json!([])).is_none());
    assert!(!idle(&json!({"toasts":0}), "test"));
}
#[test]
fn incomplete_shell_replies_are_not_proof_of_clear_space() {
    assert!(decode(b"OK\x1f[]\x1e").is_some());
    for data in [b"OK\x1f[]".as_slice(), b"SKIP\x1f[]\x1e", b"OK\x1f{}{}\x1e"] {
        assert!(decode(data).is_none());
    }
}
#[test]
#[ignore = "read-only metadata probe for an idle single-output Omarchy shell"]
fn idle_omarchy_masks_match_the_live_output() {
    let (ipc, _) = crate::ipc::resolve_hyprland_sockets().unwrap();
    let monitors = crate::ipc::send_socket_request(&ipc, "j/monitors").unwrap();
    let mon = &crate::ipc::parse_monitors_json(&monitors).unwrap()[0];
    let raw: Value = serde_json::from_str(&monitors).unwrap();
    let layers: Value =
        serde_json::from_str(&crate::ipc::send_socket_request(&ipc, "j/layers").unwrap()).unwrap();
    let levels = &layers[&mon.name]["levels"];
    let screen = mon.logical_bounds();
    assert!(
        levels["2"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["namespace"] == "omarchy-bar")
    );
    // Use only live shell layout metadata. No foreground window, pixels,
    // pointer device or application state is needed for this check.
    let win = waypilot_core::demo::synthetic_desktop_context()
        .active_window
        .unwrap();
    let clients = json!([{"at":[screen.x,screen.y],"size":[screen.width,screen.height],"workspace":{"id":win.workspace.id},"mapped":true,"hidden":false,"pinned":false,"address":win.address}]);
    let at = super::super::Cursor {
        x: screen.x + 565.,
        y: screen.y + 84.,
    };
    let evidence = [
        LogicalRect::new(screen.x + 320., screen.y + 68., 800., 126.),
        LogicalRect::new(
            screen.x + screen.width - 110.,
            screen.y + screen.height - 36.,
            110.,
            36.,
        ),
    ];
    super::super::check_surfaces(
        &layers.to_string(),
        &clients.to_string(),
        mon,
        &win,
        &at,
        &evidence,
        &raw[0]["reserved"],
    )
    .unwrap();
}
