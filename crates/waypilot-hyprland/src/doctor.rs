use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use waypilot_core::theme::OmarchyTheme;

use crate::ipc::{query_live_desktop_context, resolve_hyprland_sockets};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortalCapabilities {
    pub screencast: bool,
    pub screenshot: bool,
    pub global_shortcuts: bool,
    pub remote_desktop: bool,
    pub file_chooser: bool,
    pub hyprland_backend_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmarchyEcosystemStatus {
    pub is_omarchy: bool,
    pub omarchy_version: Option<String>,
    pub theme_colors_found: bool,
    pub active_accent: String,
    pub default_agent: Option<String>,
    pub default_dictation: Option<String>,
    pub detected_provider_binaries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub wayland_display: Option<String>,
    pub xdg_current_desktop: Option<String>,
    pub hyprland_signature_present: bool,
    pub hyprland_socket_reachable: bool,
    pub portals: PortalCapabilities,
    pub pipewire_binary_present: bool,
    pub tesseract_ocr_present: bool,
    pub atspi_bus_launcher_present: bool,
    pub layer_shell_lib_present: bool,
    pub virtual_pointer_advertised: bool,
    pub recommended_interaction_tier: String,
    pub omarchy: OmarchyEcosystemStatus,
    pub warnings: Vec<String>,
}

fn find_in_path(binary: &str) -> bool {
    env::var_os("PATH")
        .map(|paths| {
            env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(binary);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn read_os_release_omarchy_version() -> (bool, Option<String>) {
    let Ok(content) = fs::read_to_string("/etc/os-release") else {
        return (false, None);
    };
    let mut is_omarchy = false;
    let mut version = None;
    for line in content.lines() {
        if let Some(val) = line.strip_prefix("ID=")
            && val.trim_matches('"') == "omarchy"
        {
            is_omarchy = true;
        }
        if let Some(val) = line.strip_prefix("VERSION_ID=") {
            version = Some(val.trim_matches('"').to_string());
        }
    }
    (is_omarchy, if is_omarchy { version } else { None })
}

fn read_trimmed_config_file(rel_to_config: &str) -> Option<String> {
    let base = env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    let text = fs::read_to_string(base.join(rel_to_config)).ok()?;
    let trimmed = text.lines().next().unwrap_or("").trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn probe_portals() -> PortalCapabilities {
    let portals_dir = Path::new("/usr/share/xdg-desktop-portal/portals");
    let mut caps = PortalCapabilities {
        screencast: false,
        screenshot: false,
        global_shortcuts: false,
        remote_desktop: false,
        file_chooser: false,
        hyprland_backend_installed: portals_dir.join("hyprland.portal").is_file(),
    };

    // Inspect active desktop portal manifests (prioritizing Hyprland + GTK fallback on Omarchy).
    for file_name in ["hyprland.portal", "gtk.portal"] {
        if let Ok(content) = fs::read_to_string(portals_dir.join(file_name)) {
            if content.contains("org.freedesktop.impl.portal.ScreenCast") {
                caps.screencast = true;
            }
            if content.contains("org.freedesktop.impl.portal.Screenshot") {
                caps.screenshot = true;
            }
            if content.contains("org.freedesktop.impl.portal.GlobalShortcuts") {
                caps.global_shortcuts = true;
            }
            if content.contains("org.freedesktop.impl.portal.RemoteDesktop") {
                caps.remote_desktop = true;
            }
            if content.contains("org.freedesktop.impl.portal.FileChooser") {
                caps.file_chooser = true;
            }
        }
    }
    caps
}

/// Runs a non-intrusive local readiness check without touching network or user files.
pub fn run_doctor() -> DoctorReport {
    let wayland_display = env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty());
    let xdg_current_desktop = env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .filter(|s| !s.is_empty());
    let hyprland_signature_present = env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    let hyprland_socket_reachable =
        resolve_hyprland_sockets().is_ok() && query_live_desktop_context().is_ok();

    let portals = probe_portals();
    let pipewire_binary_present = find_in_path("pw-cli") || find_in_path("pipewire");
    let tesseract_ocr_present = find_in_path("tesseract");
    let atspi_bus_launcher_present = Path::new("/usr/lib/at-spi-bus-launcher").is_file()
        || Path::new("/usr/libexec/at-spi-bus-launcher").is_file();
    let layer_shell_lib_present = Path::new("/usr/lib/libgtk4-layer-shell.so").exists()
        || Path::new("/usr/lib/libgtk4-layer-shell.so.0").exists();

    let (is_omarchy, omarchy_version) = read_os_release_omarchy_version();
    let theme_path = OmarchyTheme::default_colors_toml_path();
    let theme_colors_found = theme_path.as_deref().is_some_and(Path::is_file);
    let theme = OmarchyTheme::load_from_path_or_default(theme_path.as_deref(), 0);

    let candidate_providers = ["ollama", "codex", "agy", "pi", "claude", "opencode"];
    let detected_provider_binaries = candidate_providers
        .into_iter()
        .filter(|bin| find_in_path(bin))
        .map(str::to_string)
        .collect();

    let virtual_pointer_advertised = hyprland_socket_reachable && crate::pointer::advertised();
    let recommended_interaction_tier = if virtual_pointer_advertised {
        "AT-SPI2 first; optional virtual pointer advertised (permission not tested)".into()
    } else {
        "AT-SPI2 only; no verified Hyprland virtual pointer available".into()
    };

    let mut warnings = Vec::new();
    if wayland_display.is_none() {
        warnings.push(
            "WAYLAND_DISPLAY is not set; GUI will run in headless/demo fallback unless launched inside a Wayland session."
                .into(),
        );
    }
    if hyprland_signature_present && !hyprland_socket_reachable {
        warnings.push(
            "HYPRLAND_INSTANCE_SIGNATURE is set, but Hyprland IPC socket could not be queried (sandbox or stale session)."
                .into(),
        );
    }
    if !portals.screencast {
        warnings.push(
            "XDG ScreenCast portal backend not detected; live window sharing requires xdg-desktop-portal-hyprland."
                .into(),
        );
    }
    if !tesseract_ocr_present {
        warnings.push(
            "tesseract binary not found; visual grounding will rely on AT-SPI2 + vision coordinates without local OCR."
                .into(),
        );
    }

    DoctorReport {
        wayland_display,
        xdg_current_desktop,
        hyprland_signature_present,
        hyprland_socket_reachable,
        portals,
        pipewire_binary_present,
        tesseract_ocr_present,
        atspi_bus_launcher_present,
        layer_shell_lib_present,
        virtual_pointer_advertised,
        recommended_interaction_tier,
        omarchy: OmarchyEcosystemStatus {
            is_omarchy,
            omarchy_version,
            theme_colors_found,
            active_accent: theme.accent,
            default_agent: read_trimmed_config_file("omarchy/defaults/agent"),
            default_dictation: read_trimmed_config_file("omarchy/defaults/dictation"),
            detected_provider_binaries,
        },
        warnings,
    }
}
