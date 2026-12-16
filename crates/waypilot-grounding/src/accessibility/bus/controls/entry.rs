//! Empty, named, single-line native fields only. Never read field contents,
//! replace existing data, synthesize keystrokes or submit the form.
use super::{Connection, ObjectRefExt, ObjectRefOwned, Outcome, Role, Single, State, visible};
use atspi::{
    Interface, StateSet,
    proxy::{editable_text::EditableTextProxy, text::TextProxy},
    zbus::proxy::CacheProperties,
};
use std::time::Duration;

pub fn valid_input(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= 128
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " -_.,:()/+@#'!?&%".contains(c))
}

pub(super) fn permitted_app(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    !id.is_empty()
        && ![
            "terminal",
            "termite",
            "xterm",
            "kitty",
            "alacritty",
            "ghostty",
            "wezterm",
            "konsole",
            "foot",
            "tilix",
            "terminator",
            "contour",
            "rio-terminal",
            "quakelike",
        ]
        .iter()
        .any(|term| id.contains(term))
}

pub(super) fn editable(role: Role, states: StateSet) -> bool {
    matches!(role, Role::Entry | Role::Text)
        && visible(states)
        && states.contains(State::SingleLine)
        && states.contains(State::Editable)
        && states.contains(State::Enabled)
        && states.contains(State::Sensitive)
        && !states.contains(State::MultiLine)
        && !states.contains(State::ReadOnly)
}

pub(super) async fn count(bus: &Connection, node: &ObjectRefOwned) -> Option<i32> {
    let text = TextProxy::builder(bus)
        .destination(node.name()?.clone())
        .ok()?
        .path(node.path())
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;
    text.character_count().await.ok()
}

pub(super) async fn empty(bus: &Connection, node: &ObjectRefOwned) -> bool {
    let Ok(proxy) = node.as_accessible_proxy(bus).await else {
        return false;
    };
    let Ok(interfaces) = proxy.get_interfaces().await else {
        return false;
    };
    interfaces.contains(Interface::EditableText)
        && interfaces.contains(Interface::Text)
        && count(bus, node).await == Some(0)
}

impl Single {
    pub(super) async fn fill(&self, value: &str, guard: &impl Fn() -> bool) -> Outcome {
        if self.created.elapsed() >= Duration::from_secs(20) || !guard() {
            return Outcome::Stopped;
        }
        let node = &self.verified.node;
        let Some(peer) = node.name() else {
            return Outcome::Stopped;
        };
        let Ok(builder) = EditableTextProxy::builder(&self.bus)
            .destination(peer.clone())
            .and_then(|b| b.path(node.path()))
        else {
            return Outcome::Stopped;
        };
        let Ok(input) = builder.cache_properties(CacheProperties::No).build().await else {
            return Outcome::Stopped;
        };
        if !self.still_matches().await
            || !guard()
            || count(&self.bus, node).await != Some(0)
            || !guard()
            || self.created.elapsed() >= Duration::from_secs(20)
        {
            return Outcome::Stopped;
        }
        // AT-SPI InsertText takes a UTF-8 byte length. CharacterCount reports
        // Unicode characters, not bytes. Insert never replaces a selection.
        if input.insert_text(0, value, value.len() as i32).await != Ok(true) {
            return Outcome::Unverified;
        }
        let expected = value.chars().count() as i32;
        for _ in 0..6 {
            async_io::Timer::after(Duration::from_millis(50)).await;
            if !guard() {
                break;
            }
            let Ok(p) = node.as_accessible_proxy(&self.bus).await else {
                break;
            };
            let (Ok(role), Ok(states), Ok(name)) =
                futures_util::join!(p.get_role(), p.get_state(), p.name())
            else {
                break;
            };
            if !editable(role, states) || !name.trim().eq_ignore_ascii_case(&self.label) {
                break;
            }
            if count(&self.bus, node).await == Some(expected) {
                return Outcome::Inserted(expected);
            }
        }
        Outcome::Unverified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_hidden_controls_multiline_and_ambiguous_payloads() {
        assert!(!editable(
            Role::Entry,
            StateSet::new(State::Enabled | State::Editable | State::SingleLine)
        ));
        let flags = State::Visible
            | State::Showing
            | State::SingleLine
            | State::Enabled
            | State::Sensitive
            | State::Editable;
        assert!(editable(Role::Text, StateSet::new(flags)));
        assert!(!editable(Role::PasswordText, StateSet::new(flags)));
        assert!(!editable(
            Role::Text,
            StateSet::new(flags | State::MultiLine)
        ));
        assert!(!editable(
            Role::Entry,
            StateSet::new(flags | State::ReadOnly)
        ));
        for s in [
            "",
            "  ",
            "x\ny",
            "a\rb",
            "\t",
            "x\u{202e}y",
            "\u{200b}",
            &"a".repeat(129),
        ] {
            assert!(!valid_input(s));
        }
        assert!(valid_input("café 東京"));
        for app in [
            "org.gnome.Terminal",
            "kitty",
            "com.mitchellh.ghostty",
            "foot",
        ] {
            assert!(!permitted_app(app));
        }
    }
}
