//! Prefer literal OCR evidence. Only unquoted queries may use keyword fallback.
use super::{GroundedElement, extract_query_terms, score_element_against_terms};
use waypilot_core::{context::LogicalRect, policy::UntrustedObservation};

pub(super) struct Results {
    pub exact: bool,
    pub hits: Vec<GroundedElement>,
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn quoted(query: &str) -> Option<&str> {
    let start = query.find(['"', '“'])?;
    let tail = &query[start..];
    let (rest, end) = if let Some(rest) = tail.strip_prefix('“') {
        (rest, '”')
    } else {
        (&tail[1..], '"')
    };
    rest.split_once(end).map(|(phrase, _)| phrase)
}

pub(super) fn search(query: &str, elements: &[GroundedElement]) -> Results {
    let literal = quoted(query);
    let phrase = normalize(literal.unwrap_or(query));
    if literal.is_none() {
        let labels: Vec<_> = elements
            .iter()
            .filter(|el| normalize(el.text.as_untrusted()) == phrase)
            .cloned()
            .collect();
        if !labels.is_empty() {
            return Results {
                exact: true,
                hits: labels,
            };
        }
    }
    let mut hits = Vec::new();
    if !phrase.is_empty() {
        for line in elements.chunk_by(adjacent) {
            match_line(line, &phrase, &mut hits);
        }
    }
    if literal.is_some() || !hits.is_empty() {
        return Results { exact: true, hits };
    }

    let terms = extract_query_terms(query);
    let mut scored: Vec<_> = elements
        .iter()
        .filter_map(|el| {
            let (coverage, score) = score_element_against_terms(el.text.as_untrusted(), &terms);
            (score > 0).then_some((coverage, score, el))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.confidence.total_cmp(&a.2.confidence))
    });
    if let Some(&(best, _, _)) = scored.first() {
        hits.extend(
            scored
                .into_iter()
                .take_while(|(coverage, _, _)| *coverage == best)
                .map(|(_, _, el)| el.clone()),
        );
    }
    Results { exact: false, hits }
}

/// Count all same-line occurrences, even when another occurrence is a
/// single OCR element. Callers must require a whole-label match, not a
/// substring inside a larger label such as “Delete blank document”.
pub fn action_candidates(label: &str, elements: &[GroundedElement]) -> Vec<GroundedElement> {
    let phrase = normalize(label);
    let mut hits = Vec::new();
    if !phrase.is_empty() {
        for line in elements.chunk_by(adjacent) {
            match_line(line, &phrase, &mut hits);
        }
    }
    hits
}

fn adjacent(a: &GroundedElement, b: &GroundedElement) -> bool {
    if a.semantic.is_some() || b.semantic.is_some() {
        return false;
    }
    let (a, b) = (a.overlay_bounds, b.overlay_bounds);
    let gap = b.x - (a.x + a.width);
    let height = a.height.min(b.height);
    (a.center().1 - b.center().1).abs() <= height * 0.45 && (-2.0..=height).contains(&gap)
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn match_line(line: &[GroundedElement], phrase: &str, hits: &mut Vec<GroundedElement>) {
    // Map normalized byte ranges back to actual OCR boxes. Never guess a
    // substring's pixel width inside a proportional-font label.
    let mut text = String::new();
    let mut ends = Vec::with_capacity(line.len());
    for el in line {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&normalize(el.text.as_untrusted()));
        ends.push(text.len());
    }
    for (start, _) in text.match_indices(phrase) {
        let end = start + phrase.len();
        if (phrase.starts_with(word_char) && text[..start].ends_with(word_char))
            || (phrase.ends_with(word_char) && text[end..].starts_with(word_char))
        {
            continue;
        }
        let first = ends.partition_point(|&n| n <= start);
        let last = ends.partition_point(|&n| n < end);
        let mut hit = line[first].clone();
        if last > first {
            let span = &line[first..=last];
            hit.text = UntrustedObservation::new(
                span.iter()
                    .map(|el| el.text.as_untrusted().as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            for el in &span[1..] {
                let (a, b) = (hit.overlay_bounds, el.overlay_bounds);
                let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                hit.overlay_bounds = LogicalRect::new(
                    x,
                    y,
                    (a.x + a.width).max(b.x + b.width) - x,
                    (a.y + a.height).max(b.y + b.height) - y,
                );
                hit.confidence = hit.confidence.min(el.confidence);
            }
        }
        hits.push(hit);
    }
}

#[cfg(test)]
mod tests {
    use crate::{GroundedElement, GroundingSnapshot, build_grounded_guidance};
    use waypilot_core::{context::LogicalRect, policy::UntrustedObservation};

    fn editor(labels: &[(&str, f64, f64)]) -> GroundingSnapshot {
        let elements = labels
            .iter()
            .enumerate()
            .map(|(index, &(text, x, y))| GroundedElement {
                id: index + 1,
                text: UntrustedObservation::new(text.to_owned()),
                overlay_bounds: LogicalRect::new(x, y, text.len() as f64 * 8., 16.),
                confidence: 0.95,
                semantic: None,
            })
            .collect();
        GroundingSnapshot {
            window_app_id: "Editor".into(),
            window_title: String::new(),
            buffer_size: (800, 600),
            elapsed_ms: 1,
            cached_tiles: 0,
            accessibility: None,
            total_tiles: 1,
            elements,
        }
    }

    #[test]
    fn quoted_editor_query_ignores_text_and_window_labels() {
        let snap = editor(&[
            ("Text", 0., 0.),
            ("Window", 120., 0.),
            ("waypilot for the win", 300., 300.),
        ]);
        let plan = build_grounded_guidance(r#"text "waypilot for the win""#, &snap);
        assert_eq!(plan.steps.len(), 1, "{}", plan.summary);
        assert!(plan.summary.contains("1 exact match"));
        assert_eq!(plan.steps[0].annotations[0].label, "waypilot for the win");
    }

    #[test]
    fn strict_phrase_never_falls_back_to_individual_words() {
        let snap = editor(&[
            ("waypilot wins", 0., 0.),
            ("waypilot for the window", 0., 40.),
            ("Text", 0., 80.),
        ]);
        for q in [
            r#"text "waypilot for the win""#,
            "“win”",
            "\"waypilot the wins\"",
            "text \"\"",
        ] {
            let plan = build_grounded_guidance(q, &snap);
            assert!(plan.steps.is_empty(), "{}", plan.summary);
            assert!(plan.summary.contains("No exact match"));
        }
    }

    #[test]
    fn split_phrase_joins_only_adjacent_same_line_boxes() {
        let snap = editor(&[
            ("Waypilot", 10., 40.),
            ("for the", 82., 41.),
            ("win", 146., 40.),
            ("waypilot", 0., 80.),
            ("for the win", 0., 110.),
            ("waypilot", 0., 160.),
            ("for the win", 300., 160.),
        ]);
        let plan = build_grounded_guidance("find “waypilot  for the WIN”", &snap);
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(
            plan.steps[0].annotations[0].target_bounds,
            LogicalRect::new(10., 40., 160., 17.)
        );
    }

    #[test]
    fn counts_repeated_occurrences_without_counting_substrings() {
        let snap = editor(&[("win win window", 0., 0.), ("A win!", 0., 40.)]);
        let plan = build_grounded_guidance("\"win\"", &snap);
        assert_eq!(plan.steps.len(), 3);
        assert!(plan.summary.contains("3 exact matches"));
    }

    #[test]
    fn total_count_is_not_capped_by_the_five_step_display_limit() {
        let snap = editor(&[("win win win", 0., 0.), ("win win win", 0., 60.)]);
        let plan = build_grounded_guidance("\"win\"", &snap);
        assert!(plan.summary.contains("6 exact matches"));
        assert!(plan.summary.contains("showing first 5"));
        assert_eq!(plan.steps.len(), 5);
    }

    #[test]
    fn plain_queries_prefer_exact_then_all_terms_then_partial() {
        let snap = editor(&[
            ("Window", 0., 0.),
            ("Win", 0., 40.),
            ("Export", 0., 80.),
            ("Export current image", 0., 120.),
        ]);
        let plan = build_grounded_guidance("win", &snap);
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].annotations[0].label, "Win");
        let plan = build_grounded_guidance("export image", &snap);
        assert_eq!(plan.steps.len(), 1);
        assert!(plan.summary.contains("possible match"));
        assert!(
            build_grounded_guidance("windo", &snap)
                .summary
                .contains("possible match")
        );
    }
}
