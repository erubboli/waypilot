use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Live theme tokens parsed from Omarchy's `~/.local/state/omarchy/current/theme/colors.toml`
/// combined with Hyprland's effective `decoration:rounding`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmarchyTheme {
    pub mode: String,
    pub accent: String,
    pub selection: String,
    pub muted: String,
    pub background: String,
    pub dark_background: String,
    pub lighter_background: String,
    pub foreground: String,
    pub muted_foreground: String,
    pub red: String,
    pub yellow: String,
    pub green: String,
    pub cyan: String,
    pub corner_radius: u32,
}

impl Default for OmarchyTheme {
    fn default() -> Self {
        Self {
            mode: "dark".into(),
            accent: "#89b4fa".into(),
            selection: "#45475a".into(),
            muted: "#585b70".into(),
            background: "#101315".into(),
            dark_background: "#0b0d0f".into(),
            lighter_background: "#1b2024".into(),
            foreground: "#cdd6f4".into(),
            muted_foreground: "#9399b2".into(),
            red: "#f38ba8".into(),
            yellow: "#f9e2af".into(),
            green: "#a6e3a1".into(),
            cyan: "#94e2d5".into(),
            corner_radius: 0,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawColorsToml {
    mode: Option<String>,
    accent: Option<String>,
    selection: Option<String>,
    muted: Option<String>,
    background: Option<String>,
    dark_background: Option<String>,
    lighter_background: Option<String>,
    foreground: Option<String>,
    light_foreground: Option<String>,
    red: Option<String>,
    yellow: Option<String>,
    green: Option<String>,
    cyan: Option<String>,
    color4: Option<String>,
}

fn sanitize_hex_color(candidate: Option<String>, fallback: &str) -> String {
    if let Some(raw) = candidate {
        let trimmed = raw.trim();
        let valid_len = matches!(trimmed.len(), 4 | 7 | 9);
        if valid_len
            && trimmed.starts_with('#')
            && trimmed[1..].chars().all(|c| c.is_ascii_hexdigit())
        {
            return trimmed.to_string();
        }
    }
    fallback.to_string()
}

impl OmarchyTheme {
    pub fn default_colors_toml_path() -> Option<PathBuf> {
        if let Ok(state_home) = std::env::var("XDG_STATE_HOME")
            && !state_home.trim().is_empty()
        {
            return Some(PathBuf::from(state_home).join("omarchy/current/theme/colors.toml"));
        }
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join(".local/state/omarchy/current/theme/colors.toml"))
    }

    pub fn from_toml_str(content: &str, corner_radius: u32) -> Self {
        let base = Self {
            corner_radius,
            ..Self::default()
        };
        let Ok(raw) = toml::from_str::<RawColorsToml>(content) else {
            return base;
        };

        let accent_raw = raw.accent.or(raw.color4);

        Self {
            mode: raw
                .mode
                .filter(|m| m == "light" || m == "dark")
                .unwrap_or(base.mode),
            accent: sanitize_hex_color(accent_raw, &base.accent),
            selection: sanitize_hex_color(raw.selection, &base.selection),
            muted: sanitize_hex_color(raw.muted, &base.muted),
            background: sanitize_hex_color(raw.background, &base.background),
            dark_background: sanitize_hex_color(raw.dark_background, &base.dark_background),
            lighter_background: sanitize_hex_color(
                raw.lighter_background,
                &base.lighter_background,
            ),
            foreground: sanitize_hex_color(raw.foreground, &base.foreground),
            muted_foreground: sanitize_hex_color(raw.light_foreground, &base.muted_foreground),
            red: sanitize_hex_color(raw.red, &base.red),
            yellow: sanitize_hex_color(raw.yellow, &base.yellow),
            green: sanitize_hex_color(raw.green, &base.green),
            cyan: sanitize_hex_color(raw.cyan, &base.cyan),
            corner_radius,
        }
    }

    pub fn load_from_path_or_default(path: Option<&Path>, corner_radius: u32) -> Self {
        let resolved = path
            .map(Path::to_path_buf)
            .or_else(Self::default_colors_toml_path);
        if let Some(p) = resolved
            && let Ok(text) = fs::read_to_string(p)
        {
            return Self::from_toml_str(&text, corner_radius);
        }
        Self {
            corner_radius,
            ..Self::default()
        }
    }

    /// Parses `#RRGGBB` into `(r, g, b)` bytes.
    pub fn parse_rgb_u8(hex: &str) -> (u8, u8, u8) {
        let clean = hex.trim_start_matches('#');
        if clean.len() >= 6
            && let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&clean[0..2], 16),
                u8::from_str_radix(&clean[2..4], 16),
                u8::from_str_radix(&clean[4..6], 16),
            )
        {
            return (r, g, b);
        }
        (137, 180, 250)
    }

    /// Parses `#RRGGBB` into normalized `(r, g, b)` floats `[0.0 .. 1.0]` for Cairo drawing.
    pub fn parse_rgb_f64(hex: &str) -> (f64, f64, f64) {
        let (r, g, b) = Self::parse_rgb_u8(hex);
        (
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        )
    }

    fn css_rgba(hex: &str, alpha: f32) -> String {
        let (r, g, b) = Self::parse_rgb_u8(hex);
        format!("rgba({r}, {g}, {b}, {alpha:.2})")
    }

    /// Generates GTK4 CSS modeled directly after Omarchy 4.5.0's `Style.qml` & `Color.qml`:
    /// system monospace typography (`JetBrainsMono Nerd Font`), 1px hairline popup borders,
    /// translucent foreground alpha fills (`0.04` normal, `0.09` hover, `0.18` selected),
    /// and sharp `0px` corners (unless Hyprland `decoration:rounding` is non-zero).
    pub fn to_gtk_css(&self) -> String {
        let r = self.corner_radius;
        let small_r = r.min(4);

        let bg_glass = Self::css_rgba(&self.background, 0.96);
        let fg_fill_normal = Self::css_rgba(&self.foreground, 0.04);
        let fg_fill_hover = Self::css_rgba(&self.foreground, 0.10);
        let fg_border_subtle = Self::css_rgba(&self.foreground, 0.14);
        let fg_border_hover = Self::css_rgba(&self.foreground, 0.30);
        let fg_dim = Self::css_rgba(&self.foreground, 0.56);

        let accent_fill = Self::css_rgba(&self.accent, 0.16);
        let accent_fill_hover = Self::css_rgba(&self.accent, 0.26);
        let accent_border = Self::css_rgba(&self.accent, 0.85);

        let green_fill = Self::css_rgba(&self.green, 0.16);
        let red_fill = Self::css_rgba(&self.red, 0.14);
        let red_fill_hover = Self::css_rgba(&self.red, 0.26);
        let red_border = Self::css_rgba(&self.red, 0.65);

        format!(
            r#"
window.waypilot-pill {{
    background-color: {bg_glass};
    color: {fg};
    border: 1px solid {accent_border};
    border-radius: {r}px;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 12px;
}}

window.waypilot-overlay {{
    background-color: transparent;
}}

.wp-shell {{
    padding: 10px 12px;
}}

.wp-divider {{
    background-color: {fg_border_subtle};
    min-height: 1px;
    margin-top: 6px;
    margin-bottom: 6px;
}}

.wp-dot-idle {{
    color: {accent};
    font-size: 11px;
}}

.wp-dot-guiding {{
    color: {green};
    font-size: 11px;
}}

.wp-dot-paused {{
    color: {red};
    font-size: 11px;
}}

.wp-wordmark {{
    color: {fg};
    font-weight: 700;
    font-size: 11px;
    letter-spacing: 1px;
}}

.wp-state-chip {{
    background-color: {fg_fill_normal};
    color: {fg_dim};
    border: 1px solid {fg_border_subtle};
    border-radius: {small_r}px;
    padding: 1px 6px;
    font-size: 10px;
    font-weight: 700;
}}

.wp-state-chip-guiding {{
    background-color: {green_fill};
    color: {green};
    border-color: {green};
}}

.wp-state-chip-urgent {{
    background-color: {red_fill};
    color: {red};
    border-color: {red_border};
}}

button.wp-target-btn {{
    background-image: none;
    box-shadow: none;
    outline: none;
    min-height: 22px;
    min-width: 0;
    background-color: {fg_fill_normal};
    color: {fg};
    border: 1px solid {fg_border_subtle};
    border-radius: {small_r}px;
    padding: 2px 8px;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 11px;
}}

button.wp-target-btn:hover {{
    background-color: {fg_fill_hover};
    border-color: {accent};
    color: {accent};
}}

.wp-prompt-bar {{
    background-color: {fg_fill_normal};
    border: 1px solid {fg_border_subtle};
    border-radius: {small_r}px;
    padding: 3px 6px 3px 10px;
}}

.wp-prompt-bar:focus-within {{
    border-color: {accent};
    background-color: {fg_fill_hover};
}}

.wp-prompt-glyph {{
    color: {accent};
    font-weight: 700;
    font-size: 13px;
}}

entry.wp-entry {{
    background-image: none;
    background-color: transparent;
    box-shadow: none;
    outline: none;
    border: none;
    min-height: 26px;
    padding: 0 4px;
    color: {fg};
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 12px;
}}

button.wp-ghost-btn {{
    background-image: none;
    box-shadow: none;
    outline: none;
    min-height: 24px;
    min-width: 0;
    background-color: transparent;
    color: {fg_dim};
    border: 1px solid transparent;
    border-radius: {small_r}px;
    padding: 2px 7px;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 11px;
}}

button.wp-choice {{
    background-image: none;
    background-color: transparent;
    color: {fg};
    border: 1px solid {fg_border_subtle};
    border-radius: {small_r}px;
    min-height: 28px;
    padding: 2px 10px;
    font-size: 13px;
}}
button.wp-choice:hover {{ background-color: {fg_fill_hover}; }}
button.wp-choice:checked, button.wp-ghost-btn:checked {{
    background-color: {accent_fill};
    color: {accent};
    border-color: {accent_border};
    font-weight: bold;
}}
.wp-shell button:focus-visible {{ outline: 2px solid {accent}; outline-offset: 1px; }}

button.wp-ghost-btn:hover {{
    background-color: {fg_fill_hover};
    border-color: {fg_border_hover};
    color: {fg};
}}

button.wp-action-btn {{
    background-image: none;
    box-shadow: none;
    outline: none;
    min-height: 24px;
    min-width: 0;
    background-color: {accent_fill};
    color: {accent};
    border: 1px solid {accent_border};
    border-radius: {small_r}px;
    padding: 2px 10px;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 11px;
    font-weight: 700;
}}

button.wp-action-btn:hover {{
    background-color: {accent_fill_hover};
}}

button.wp-stop-btn {{
    background-image: none;
    box-shadow: none;
    outline: none;
    min-height: 22px;
    min-width: 0;
    background-color: {red_fill};
    color: {red};
    border: 1px solid {red_border};
    border-radius: {small_r}px;
    padding: 1px 8px;
    font-family: "JetBrainsMono Nerd Font", monospace;
    font-size: 10px;
    font-weight: 700;
}}

button.wp-stop-btn:hover {{
    background-color: {red_fill_hover};
    border-color: {red};
}}

.wp-drawer-summary {{
    color: {fg};
    font-size: 12px;
    font-weight: 600;
}}

.wp-drawer-detail {{
    color: {fg_dim};
    font-size: 11px;
}}

.wp-keycap {{
    background-color: {fg_fill_normal};
    color: {fg_dim};
    border: 1px solid {fg_border_subtle};
    border-radius: {small_r}px;
    padding: 1px 5px;
    font-size: 10px;
}}
"#,
            bg_glass = bg_glass,
            fg = self.foreground,
            fg_dim = fg_dim,
            fg_fill_normal = fg_fill_normal,
            fg_fill_hover = fg_fill_hover,
            fg_border_subtle = fg_border_subtle,
            fg_border_hover = fg_border_hover,
            accent = self.accent,
            accent_fill = accent_fill,
            accent_fill_hover = accent_fill_hover,
            accent_border = accent_border,
            green = self.green,
            green_fill = green_fill,
            red = self.red,
            red_fill = red_fill,
            red_fill_hover = red_fill_hover,
            red_border = red_border,
            r = r,
            small_r = small_r,
        )
    }
}
