pub mod doctor;
pub mod events;
pub mod ipc;
pub mod pointer;

#[cfg(test)]
mod tests {
    use crate::ipc::{
        HyprlandEvent, parse_active_window_json, parse_event_line, parse_monitors_json,
        parse_rounding_option_json,
    };

    #[test]
    fn parses_hyprland_056_active_window_json() {
        let json = r#"{
            "address": "0x55d8f01a2b30",
            "mapped": true,
            "hidden": false,
            "at": [12, 44],
            "size": [1896, 1024],
            "workspace": {
                "id": 1,
                "name": "1"
            },
            "floating": false,
            "pseudo": false,
            "monitor": 0,
            "class": "com.mitchellh.ghostty",
            "title": "cargo test --workspace",
            "initialClass": "com.mitchellh.ghostty",
            "initialTitle": "Ghostty",
            "pid": 18421,
            "xwayland": false,
            "pinned": false,
            "fullscreen": 0,
            "fullscreenClient": 0
        }"#;

        let win = parse_active_window_json(json)
            .expect("valid json")
            .expect("window present");
        assert_eq!(win.address, "0x55d8f01a2b30");
        assert_eq!(win.app_id, "com.mitchellh.ghostty");
        assert_eq!(win.title, "cargo test --workspace");
        assert_eq!(win.pid, Some(18421));
        assert_eq!(win.workspace.id, 1);
        assert_eq!(win.monitor_id, Some(0));
        assert!(!win.fullscreen);
        assert_eq!(win.bounds.x, 12.0);
        assert_eq!(win.bounds.width, 1896.0);
    }

    #[test]
    fn handles_empty_workspace_active_window_gracefully() {
        assert_eq!(parse_active_window_json("{}").unwrap(), None);
        assert_eq!(parse_active_window_json("   ").unwrap(), None);
        assert_eq!(
            parse_active_window_json(r#"{"address": "0x0"}"#).unwrap(),
            None
        );
    }

    #[test]
    fn rejects_malformed_json_cleanly() {
        assert!(parse_active_window_json("{broken").is_err());
        assert!(parse_monitors_json("not-an-array").is_err());
    }

    #[test]
    fn parses_monitors_and_zero_scale_guard() {
        let json = r#"[
            {
                "id": 0,
                "name": "eDP-1",
                "description": "Built-in Retina Display",
                "width": 2880,
                "height": 1800,
                "x": 0,
                "y": 0,
                "scale": 1.5,
                "transform": 0,
                "focused": true,
                "activeWorkspace": { "id": 2, "name": "2" }
            },
            {
                "id": 1,
                "name": "HDMI-A-1",
                "width": 1920,
                "height": 1080,
                "x": 1920,
                "y": 0,
                "scale": 0.0,
                "transform": 1,
                "focused": false
            }
        ]"#;

        let monitors = parse_monitors_json(json).expect("valid monitors");
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].logical_bounds().width, 1920.0);
        assert_eq!(monitors[0].logical_bounds().height, 1200.0);
        // Zero scale guarded to 1.0, and transform=1 (90 deg) swaps logical width/height.
        assert_eq!(monitors[1].scale, 1.0);
        assert_eq!(monitors[1].logical_bounds().width, 1080.0);
        assert_eq!(monitors[1].logical_bounds().height, 1920.0);
    }

    #[test]
    fn parses_rounding_and_socket2_events() {
        assert_eq!(
            parse_rounding_option_json(r#"{"option": "decoration:rounding", "int": 0}"#),
            0
        );
        assert_eq!(
            parse_rounding_option_json(r#"{"option": "decoration:rounding", "int": 8}"#),
            8
        );

        assert_eq!(
            parse_event_line("activewindow>>org.gimp.GIMP,hero.xcf - GIMP\n"),
            Some(HyprlandEvent::ActiveWindow {
                app_id: "org.gimp.GIMP".into(),
                title: "hero.xcf - GIMP".into(),
            })
        );
        assert_eq!(
            parse_event_line("activewindowv2>>55d8f01a2b30\n"),
            Some(HyprlandEvent::ActiveWindowAddress {
                address: "0x55d8f01a2b30".into(),
            })
        );
        assert_eq!(
            parse_event_line("closewindow>>55d8f01a2b30"),
            Some(HyprlandEvent::WindowClosed {
                address: "0x55d8f01a2b30".into(),
            })
        );
    }
}
