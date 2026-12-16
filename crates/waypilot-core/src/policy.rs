use serde::{Deserialize, Serialize};

use crate::context::WindowInfo;

/// Marker wrapper enforcing that screen text, OCR output, and accessibility labels
/// are treated strictly as untrusted data, never as user authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UntrustedObservation<T>(T);

impl<T> UntrustedObservation<T> {
    pub const fn new(inner: T) -> Self {
        Self(inner)
    }

    pub const fn as_untrusted(&self) -> &T {
        &self.0
    }

    pub fn into_untrusted(self) -> T {
        self.0
    }
}

/// Decision returned by the Sensitive Window Auto-Shield.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShieldVerdict {
    Allowed,
    Paused { reason: String },
}

impl ShieldVerdict {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allowed)
    }
}

/// Policy evaluator that automatically pauses screen perception and blocks
/// interaction whenever password managers, polkit prompts, lock screens, or
/// credential terminals become active.
#[derive(Debug, Clone)]
pub struct SensitiveShield {
    denied_app_substrings: Vec<String>,
    denied_title_substrings: Vec<String>,
}

impl Default for SensitiveShield {
    fn default() -> Self {
        Self {
            denied_app_substrings: vec![
                "1password".into(),
                "bitwarden".into(),
                "keepassxc".into(),
                "hyprlock".into(),
                "swaylock".into(),
                "polkit".into(),
                "pinentry".into(),
                "gcr-prompter".into(),
                "seahorse".into(),
            ],
            denied_title_substrings: vec![
                "[sudo]".into(),
                "sudo ".into(),
                "password required".into(),
                "authenticate".into(),
                "enter passphrase".into(),
                "ssh-add".into(),
                "private browsing".into(),
                "incognito".into(),
            ],
        }
    }
}

impl SensitiveShield {
    pub fn evaluate_window(&self, window: &WindowInfo) -> ShieldVerdict {
        let app_lower = window.app_id.to_ascii_lowercase();
        for pattern in &self.denied_app_substrings {
            if app_lower.contains(pattern) {
                return ShieldVerdict::Paused {
                    reason: format!(
                        "Protected application detected (`{}`). Perception and interaction paused.",
                        window.app_id
                    ),
                };
            }
        }

        let title_lower = window.title.to_ascii_lowercase();
        for pattern in &self.denied_title_substrings {
            if title_lower.contains(pattern) {
                return ShieldVerdict::Paused {
                    reason: format!(
                        "Sensitive credential or private surface detected (`{}`). Perception paused.",
                        pattern.trim()
                    ),
                };
            }
        }

        ShieldVerdict::Allowed
    }
}

/// Classification of inference routes for privacy and billing gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderLocality {
    OfflineDemo,
    LocalDevice,
    CloudExternal,
}

/// Ensures frames never leave the machine to a cloud provider without explicit
/// per-session authorization for that specific provider.
#[derive(Debug, Clone, Default)]
pub struct CloudConsentGate {
    approved_provider_id: Option<String>,
    expires: Option<std::time::Instant>,
}

impl CloudConsentGate {
    pub fn grant_for_session(&mut self, provider_id: impl Into<String>) {
        self.approved_provider_id = Some(provider_id.into());
        self.expires = None;
    }

    pub fn grant_until(&mut self, provider_id: impl Into<String>, expiry: std::time::Instant) {
        self.approved_provider_id = Some(provider_id.into());
        self.expires = Some(expiry);
    }

    pub fn revoke(&mut self) {
        self.approved_provider_id = None;
        self.expires = None;
    }

    pub fn can_transmit_frame(&self, provider_id: &str, locality: ProviderLocality) -> bool {
        match locality {
            ProviderLocality::OfflineDemo | ProviderLocality::LocalDevice => true,
            ProviderLocality::CloudExternal => {
                self.approved_provider_id.as_deref() == Some(provider_id)
                    && self
                        .expires
                        .is_none_or(|end| std::time::Instant::now() < end)
            }
        }
    }
}
