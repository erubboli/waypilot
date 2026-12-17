//! Only intentional Waypilot commands, never raw input events or widget labels.
use super::{Event, emit, enabled};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hud {
    More,
    Guide,
    DoIt,
    Enter,
    Primary,
    ScanUi,
    ScanShortcut,
    Share,
    StopSharing,
    CancelPicker,
    CloudConsent,
    Retake,
    PauseResume,
    CycleTarget,
    Stop,
    Previous,
    Next,
    Clear,
    Help,
    ClearScreenshot,
    LoadScreenshot,
    Quit,
    TuckRestore,
    Move,
    Shortcuts,
    Provider,
    PointerMode,
    ApproveClick,
    ApproveZoom,
    WheelUp,
    WheelDown,
    Continue,
    Stuck,
    WatchOnce,
    Done,
    Assisted,
    Continuous,
    AllowContinuous,
    StopAuto,
    Lookup,
    Scroll,
    ApproveControl,
    SkipControl,
    PrepareTask,
    CancelTask,
    ApproveTask,
    AllowNamedClick,
    WatchAfterClick,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    SharePicker,
    ChatGptPreview,
    Ollama,
    LocalPointer,
    LocalOcr,
    SharedOcr,
    Screenshot,
    Demo,
    Unavailable,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Text(String);

// Best-effort exclusion, not a guarantee that arbitrary prose contains no secrets.
// Omit the whole question rather than leaking fragments of a sensitive value.
fn retain(q: &str) -> bool {
    if q.len() > 512
        || q.chars()
            .any(|c| c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return false;
    }
    let lower = q.to_lowercase();
    let compact: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    ![
        "password",
        "passphrase",
        "passwd",
        "secret",
        "token",
        "apikey",
        "privatekey",
        "authorization",
        "bearer",
        "cookie",
        "seedphrase",
        "recoveryphrase",
        "mnemonic",
        "credential",
        "onetimecode",
        "verificationcode",
        "securitycode",
        "creditcard",
        "cvv",
        "accesskey",
    ]
    .iter()
    .any(|key| compact.contains(key))
        && ![
            "@",
            "://",
            "sk-",
            "ghp_",
            "github_pat_",
            "xoxb-",
            "pin ",
            "pin:",
            "pin=",
            "otp",
        ]
        .iter()
        .any(|key| lower.contains(key))
        && q.chars().filter(|c| c.is_numeric()).count() < 6
        && !q.split_whitespace().any(|part| part.len() >= 32)
}

pub(super) fn question(route: Route, q: &str, allowed: bool) -> Event {
    Event::Question {
        route,
        text: (allowed && retain(q)).then(|| Text(q.to_owned())),
    }
}
pub fn submitted(route: Route, q: &str, allowed: bool) {
    if enabled() {
        emit(question(route, q, allowed));
    }
}
pub fn hud(control: Hud) {
    emit(Event::Hud { control });
}
