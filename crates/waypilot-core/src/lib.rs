pub mod annotations;
pub mod context;
pub mod demo;
pub mod diagnostics;
pub mod policy;
pub mod session;
pub mod snapshot;
pub mod theme;
pub mod worker;

#[cfg(test)]
mod tests {
    use crate::context::{
        LogicalRect, MonitorInfo, WindowInfo, WorkspaceInfo,
        map_normalized_1000_to_monitor_overlay, map_window_buffer_to_monitor_overlay,
    };
    use crate::demo::{synthetic_desktop_context, synthetic_guidance_plan};
    use crate::policy::{CloudConsentGate, ProviderLocality, SensitiveShield};
    use crate::session::{OperatingMode, SessionCoordinator, SessionPhase};
    use crate::theme::OmarchyTheme;

    fn sample_monitor(scale: f64, x: i32, y: i32) -> MonitorInfo {
        MonitorInfo {
            id: 1,
            name: "DP-2".into(),
            description: "Secondary HiDPI".into(),
            x,
            y,
            pixel_width: 3840,
            pixel_height: 2160,
            scale,
            transform: 0,
            focused: true,
            active_workspace: WorkspaceInfo {
                id: 3,
                name: "3".into(),
            },
        }
    }

    #[test]
    fn maps_hidpi_window_buffer_coords_into_monitor_local_overlay_space() {
        // 3840x2160 @ 1.5x scale => 2560x1440 logical space offset at x=1920, y=0.
        let monitor = sample_monitor(1.5, 1920, 0);
        let mon_bounds = monitor.logical_bounds();
        assert_eq!(mon_bounds.width, 2560.0);
        assert_eq!(mon_bounds.height, 1440.0);

        // Window sits at global logical (2020, 100), size 1000x600, captured at 1500x900 px (1.5x).
        let window_bounds = LogicalRect::new(2020.0, 100.0, 1000.0, 600.0);
        let mapped = map_window_buffer_to_monitor_overlay(
            (150.0, 90.0, 300.0, 60.0),
            (1500, 900),
            window_bounds,
            &monitor,
        )
        .expect("valid mapping");

        // Window is (100, 100) relative to monitor (2020 - 1920 = 100).
        // Buffer (150, 90) @ 1.5x => +(100, 60) logical => monitor-local (200, 160), size (200, 40).
        assert!((mapped.x - 200.0).abs() < 1e-6);
        assert!((mapped.y - 160.0).abs() < 1e-6);
        assert!((mapped.width - 200.0).abs() < 1e-6);
        assert!((mapped.height - 40.0).abs() < 1e-6);
    }

    #[test]
    fn maps_normalized_1000_coordinates_cleanly() {
        let monitor = sample_monitor(1.0, 0, 0);
        let window = LogicalRect::new(100.0, 50.0, 800.0, 600.0);
        let mapped =
            map_normalized_1000_to_monitor_overlay((500.0, 250.0, 750.0, 500.0), window, &monitor)
                .expect("valid normalized box");
        assert!((mapped.x - 500.0).abs() < 1e-6);
        assert!((mapped.y - 200.0).abs() < 1e-6);
        assert!((mapped.width - 200.0).abs() < 1e-6);
        assert!((mapped.height - 150.0).abs() < 1e-6);
    }

    #[test]
    fn sensitive_shield_pauses_on_password_managers_and_sudo_prompts() {
        let shield = SensitiveShield::default();
        let ctx = synthetic_desktop_context();
        let normal_win = ctx.active_window.unwrap();
        assert!(shield.evaluate_window(&normal_win).is_allowed());

        let onepass = WindowInfo {
            app_id: "1Password".into(),
            title: "Vault".into(),
            ..normal_win.clone()
        };
        assert!(!shield.evaluate_window(&onepass).is_allowed());

        let sudo_term = WindowInfo {
            app_id: "com.mitchellh.ghostty".into(),
            title: "[sudo] password for erubboli:".into(),
            ..normal_win
        };
        assert!(!shield.evaluate_window(&sudo_term).is_allowed());
    }

    #[test]
    fn cloud_consent_gate_blocks_unapproved_cloud_and_revokes_on_stop() {
        let mut gate = CloudConsentGate::default();
        assert!(gate.can_transmit_frame("ollama", ProviderLocality::LocalDevice));
        assert!(!gate.can_transmit_frame("chatgpt", ProviderLocality::CloudExternal));

        gate.grant_until("chatgpt", std::time::Instant::now());
        assert!(!gate.can_transmit_frame("chatgpt", ProviderLocality::CloudExternal));
        gate.grant_until(
            "chatgpt",
            std::time::Instant::now() + std::time::Duration::from_secs(30),
        );
        assert!(gate.can_transmit_frame("chatgpt", ProviderLocality::CloudExternal));
        assert!(!gate.can_transmit_frame("other", ProviderLocality::CloudExternal));
        gate.grant_for_session("chatgpt");
        assert!(gate.can_transmit_frame("chatgpt", ProviderLocality::CloudExternal));
        assert!(!gate.can_transmit_frame("openrouter", ProviderLocality::CloudExternal));

        gate.revoke();
        assert!(!gate.can_transmit_frame("chatgpt", ProviderLocality::CloudExternal));
    }

    #[test]
    fn emergency_stop_invalidates_inflight_generations_and_clears_overlays() {
        let mut session = SessionCoordinator::new();
        session.mode = OperatingMode::SupervisedInteraction;
        session.cloud_consent.grant_for_session("gemini");

        let req_gen = session.begin_thinking();
        session.emergency_stop();

        // In-flight response arriving AFTER emergency stop MUST be rejected.
        let plan = synthetic_guidance_plan("export png", (1920.0, 1080.0));
        assert!(!session.apply_plan(req_gen, plan));
        assert_eq!(session.phase, SessionPhase::Stopped);
        assert_eq!(session.mode, OperatingMode::GuidanceOnly);
        assert!(session.current_annotations().is_empty());
        assert!(
            !session
                .cloud_consent
                .can_transmit_frame("gemini", ProviderLocality::CloudExternal)
        );
    }

    #[test]
    fn parses_omarchy_colors_toml_and_sanitizes_invalid_css_values() {
        let sample = r##"
mode = "dark"
accent = "#f5c2e7"
background = "#11111b"
foreground = "javascript:alert(1)"
green = "#a6e3a1"
"##;
        let theme = OmarchyTheme::from_toml_str(sample, 0);
        assert_eq!(theme.accent, "#f5c2e7");
        assert_eq!(theme.background, "#11111b");
        // Invalid color string safely falls back to default hex color instead of injecting CSS.
        assert_eq!(theme.foreground, "#cdd6f4");
        let css = theme.to_gtk_css();
        assert!(css.contains("border-radius: 0px;"));
        assert!(css.contains("#f5c2e7"));
    }
}
