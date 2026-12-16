//! Options are read from the local widget, never accepted by index from a model.
use super::{Connection, ObjectRefExt, ObjectRefOwned, Outcome, Role, Single, State, menus};
use atspi::{
    proxy::{selection::SelectionProxy, value::ValueProxy},
    zbus::proxy::CacheProperties,
};
use std::{collections::HashSet, time::Duration};

#[derive(PartialEq)]
pub(super) enum Choice {
    List {
        items: Vec<(ObjectRefOwned, String)>,
        selected: usize,
    },
    Scroll {
        min: f64,
        max: f64,
        current: f64,
        increment: f64,
    },
}

async fn selection<'a>(
    bus: &'a Connection,
    node: &'a ObjectRefOwned,
) -> Option<SelectionProxy<'a>> {
    SelectionProxy::builder(bus)
        .destination(node.name()?.clone())
        .ok()?
        .path(node.path())
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()
}
async fn value<'a>(bus: &'a Connection, node: &'a ObjectRefOwned) -> Option<ValueProxy<'a>> {
    ValueProxy::builder(bus)
        .destination(node.name()?.clone())
        .ok()?
        .path(node.path())
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()
}
async fn selected(proxy: &SelectionProxy<'_>) -> Option<ObjectRefOwned> {
    if proxy
        .inner()
        .get_property::<i32>("NSelectedChildren")
        .await
        .ok()?
        != 1
    {
        return None;
    }
    proxy.get_selected_child(0).await.ok()
}

fn safe_label(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.chars().count() <= 64
        && s.chars()
            .all(|c| c.is_alphanumeric() || " .,_-+%():/×".contains(c))
}

impl Choice {
    pub(super) async fn list(bus: &Connection, node: &ObjectRefOwned, role: Role) -> Option<Self> {
        let selected_node = selected(&selection(bus, node).await?).await?;
        let mut children = menus::children(bus, node).await?;
        // GTK3 combo boxes expose a menu below the combo but expect the
        // option index on the combo's Selection interface, not a menu click.
        if role == Role::ComboBox
            && let [menu] = children.as_slice()
            && menu
                .as_accessible_proxy(bus)
                .await
                .ok()?
                .get_role()
                .await
                .ok()?
                == Role::Menu
        {
            children = menus::children(bus, menu).await?;
        }
        if !(2..=64).contains(&children.len()) {
            return None;
        }
        let mut labels = HashSet::new();
        let mut items = Vec::new();
        for child in children {
            let proxy = child.as_accessible_proxy(bus).await.ok()?;
            let (Ok(kind), Ok(states), Ok(name)) =
                futures_util::join!(proxy.get_role(), proxy.get_state(), proxy.name())
            else {
                return None;
            };
            if !(kind == Role::ListItem || (role == Role::ComboBox && kind == Role::MenuItem))
                || !states.contains(State::Selectable)
                || !states.contains(State::Visible)
                || !states.contains(State::Enabled)
                || !states.contains(State::Sensitive)
                || states.contains(State::Defunct)
                || !safe_label(&name)
                || !labels.insert(name.to_lowercase())
            {
                return None;
            }
            items.push((child, name));
        }
        let selected = items.iter().position(|(id, _)| id == &selected_node)?;
        Some(Self::List { items, selected })
    }
    pub(super) async fn scroll(bus: &Connection, node: &ObjectRefOwned) -> Option<Self> {
        let proxy = value(bus, node).await?;
        let (Ok(min), Ok(max), Ok(current), Ok(increment)) = futures_util::join!(
            proxy.minimum_value(),
            proxy.maximum_value(),
            proxy.current_value(),
            proxy.minimum_increment()
        ) else {
            return None;
        };
        if ![min, max, current, increment, max - min]
            .into_iter()
            .all(f64::is_finite)
            || min >= max
            || !(min..=max).contains(&current)
            || increment <= 0.
            || increment > max - min
        {
            return None;
        }
        Some(Self::Scroll {
            min,
            max,
            current,
            increment,
        })
    }
    pub(super) fn current(&self) -> Option<&str> {
        match self {
            Self::List { items, selected } => Some(&items[*selected].1),
            Self::Scroll { .. } => None,
        }
    }
    pub(super) fn options(&self) -> Vec<&str> {
        match self {
            Self::List { items, selected } => items
                .iter()
                .enumerate()
                .filter(|(i, _)| i != selected)
                .map(|(_, (_, name))| name.as_str())
                .collect(),
            Self::Scroll { .. } => ["Up", "Down"]
                .into_iter()
                .filter(|name| self.offset(name).is_some())
                .collect(),
        }
    }
    fn offset(&self, name: &str) -> Option<f64> {
        let Self::Scroll {
            min,
            max,
            current,
            increment,
        } = *self
        else {
            return None;
        };
        let distance = increment * 3.;
        let next = match name {
            "Up" => (current - distance).max(min),
            "Down" => (current + distance).min(max),
            _ => return None,
        };
        (next != current && next.is_finite()).then_some(next)
    }
}

impl Single {
    pub(super) async fn choose(&self, name: &str, guard: &impl Fn() -> bool) -> Outcome {
        let Some(choice) = &self.verified.choice else {
            return Outcome::Stopped;
        };
        if !choice.options().contains(&name)
            || !guard()
            || self.created.elapsed() >= Duration::from_secs(20)
        {
            return Outcome::Stopped;
        }
        let valid = || guard() && self.created.elapsed() < Duration::from_secs(20);
        let node = &self.verified.node;
        match choice {
            Choice::List { items, .. } => {
                let Some(index) = items.iter().position(|(_, label)| label == name) else {
                    return Outcome::Stopped;
                };
                let Some(proxy) = selection(&self.bus, node).await else {
                    return Outcome::Stopped;
                };
                if !self.still_matches().await || !valid() {
                    return Outcome::Stopped;
                }
                if proxy.select_child(index as i32).await != Ok(true) {
                    return Outcome::Unverified;
                }
                for _ in 0..6 {
                    async_io::Timer::after(Duration::from_millis(50)).await;
                    if !guard() {
                        break;
                    }
                    if let Some(Choice::List {
                        items: after,
                        selected,
                    }) = Choice::list(&self.bus, node, self.verified.role).await
                        && selected == index
                        && after == *items
                    {
                        return Outcome::Selected;
                    }
                }
            }
            Choice::Scroll {
                current: initial, ..
            } => {
                let Some(next) = choice.offset(name) else {
                    return Outcome::Stopped;
                };
                let Some(proxy) = value(&self.bus, node).await else {
                    return Outcome::Stopped;
                };
                if !self.still_matches().await || !valid() {
                    return Outcome::Stopped;
                }
                if proxy.set_current_value(next).await.is_err() {
                    return Outcome::Unverified;
                }
                for _ in 0..6 {
                    async_io::Timer::after(Duration::from_millis(50)).await;
                    if !guard() {
                        break;
                    }
                    if let Ok(current) = proxy.current_value().await
                        && (current - next).abs() <= ((next - initial).abs() * 0.01).min(0.001)
                    {
                        return Outcome::Scrolled;
                    }
                }
            }
        }
        Outcome::Unverified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_stops_at_limits_and_does_not_accept_arbitrary_values() {
        let bar = Choice::Scroll {
            min: 0.,
            max: 100.,
            current: 95.,
            increment: 10.,
        };
        assert_eq!(bar.offset("Down"), Some(100.));
        assert_eq!(bar.offset("Up"), Some(65.));
        assert_eq!(bar.offset("42"), None);
        let top = Choice::Scroll {
            min: 0.,
            max: 100.,
            current: 0.,
            increment: 10.,
        };
        assert_eq!(top.options(), vec!["Down"]);
    }
    #[test]
    fn unsafe_or_ambiguous_option_labels_are_not_presented() {
        for label in ["", "space ", "a\nb", "x\u{202e}y", &"a".repeat(65)] {
            assert!(!safe_label(label));
        }
        assert!(safe_label("150%"));
    }
}
