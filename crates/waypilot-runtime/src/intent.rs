//! Local prompts describe requests, not authorization. Quoted searches and
//! bare labels retain their literal meaning. Only complete requests match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalRequest<'a> {
    Locate(&'a str),
    Press(&'a str),
    ZoomTo(u16),
    UnsupportedZoom,
}

impl<'a> LocalRequest<'a> {
    pub fn parse(query: &'a str) -> Self {
        let raw = query.trim();
        if raw.contains(['"', '“', '”']) || raw.len() > 300 {
            return Self::Locate(raw);
        }
        let text = raw.trim_end_matches(['.', '!', '?']).trim_end();
        let lower = text.to_ascii_lowercase();
        let words = lower.split_whitespace().collect::<Vec<_>>().join(" ");
        let words = words.strip_prefix("please ").unwrap_or(&words);
        // Absolute targets only. Never interpret "by 150%" as "to 150%".
        let action = words
            .strip_prefix("increase ")
            .or_else(|| words.strip_prefix("set "));
        let subject = action.unwrap_or(words);
        let subject = subject.strip_prefix("the ").unwrap_or(subject);
        let subject = subject.strip_prefix("document ").unwrap_or(subject);
        if let Some(rest) = subject.strip_prefix("zoom ")
            && (action.is_some()
                || rest.starts_with("to ")
                || rest.starts_with("in to ")
                || rest.starts_with(|c: char| c.is_ascii_digit()))
        {
            let value = rest
                .strip_prefix("in to ")
                .or_else(|| rest.strip_prefix("to "))
                .unwrap_or(rest);
            let digits = value
                .strip_suffix('%')
                .or_else(|| value.strip_suffix(" percent"))
                .unwrap_or(value)
                .trim_end();
            if !raw.chars().any(char::is_control)
                && digits.len() == 3
                && digits.bytes().all(|b| b.is_ascii_digit())
                && let Ok(percent) = digits.parse::<u16>()
                && Self::valid_zoom(percent)
            {
                return Self::ZoomTo(percent);
            }
            return Self::UnsupportedZoom;
        }
        if words.contains("zoom")
            && words.contains('%')
            && (words.starts_with("decrease ") || words.starts_with("reduce "))
        {
            return Self::UnsupportedZoom;
        }
        for verb in ["click ", "press ", "open "] {
            if let Some(label) = lower.strip_prefix(verb) {
                let label = label.strip_suffix(" tab").unwrap_or(label);
                if waypilot_core::snapshot::ribbon_tab(label)
                    || crate::controls::allowed_control(
                        label,
                        &waypilot_core::snapshot::Proposal::Press,
                    )
                {
                    return Self::Press(&text[verb.len()..verb.len() + label.len()]);
                }
            }
        }
        Self::Locate(raw)
    }
    pub(crate) fn valid_zoom(percent: u16) -> bool {
        (110..=150).contains(&percent) && percent.is_multiple_of(10)
    }
    pub fn label(self, app: &str) -> Result<&'a str, &'static str> {
        match self {
            Self::Locate(label) | Self::Press(label) => Ok(label),
            Self::ZoomTo(_) if waypilot_grounding::is_wordcraft(app) => Ok("View"),
            Self::ZoomTo(_) => Err(
                "Local zoom currently supports Wordcraft. Focus it or share a window for guidance.",
            ),
            Self::UnsupportedZoom => Err(
                "Local zoom supports one target: 110%, 120%, 130%, 140% or 150%. Try ‘increase zoom to 150%’.",
            ),
        }
    }
    pub fn zoom_target(self) -> Option<u16> {
        match self {
            Self::ZoomTo(percent) => Some(percent),
            Self::Locate(label) if label.eq_ignore_ascii_case("View") => Some(150),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LocalRequest::*;
    use super::*;
    #[test]
    fn local_goals_are_not_literal_queries() {
        for query in [
            "increase zoom to 150%",
            "  Please set the zoom to 150 %! ",
            "Zoom to 150 percent",
            "zoom 150%",
            "Increase the document zoom to 150%.",
            "zoom in to 150%",
        ] {
            assert_eq!(LocalRequest::parse(query), ZoomTo(150), "{query}");
        }
        assert_eq!(LocalRequest::parse("Set zoom to 120%"), ZoomTo(120));
        assert_eq!(LocalRequest::parse("click Preview"), Press("Preview"));
        assert_eq!(LocalRequest::parse("open View tab"), Press("View"));
        for text in [
            "Zoom In",
            "View",
            "Zoom Out",
            "text \"increase zoom to 150%\"",
            "\"increase zoom to 150%\"",
            "Preview",
            "zoom settings",
            "do not increase zoom to 150%",
        ] {
            assert_eq!(LocalRequest::parse(text), Locate(text));
        }
    }
    #[test]
    fn no_rounding_relative_changes_or_chained_commands() {
        for query in [
            "increase zoom by 150%",
            "increase zoom to 149%",
            "increase zoom to 150% then save",
            "zoom to 150% or 120%",
            "zoom to 250%",
            "set zoom to 1500%",
            "decrease zoom to 150%",
            "increase zoom to 150%\nclick Send",
        ] {
            assert_eq!(LocalRequest::parse(query), UnsupportedZoom, "{query}");
        }
    }
}
