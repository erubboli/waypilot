//! Portal suggestions are label hints. This module only accepts evidence
//! collected independently from the user-approved foreground region.
use super::*;
use waypilot_grounding::GroundingSnapshot;

impl PointerReview {
    pub(crate) fn from_visual_hint(
        target: &LocalLookup,
        snapshot: &GroundingSnapshot,
        generation: u64,
    ) -> Result<Self, &'static str> {
        if target.window.app_id != snapshot.window_app_id
            || target.window.title != snapshot.window_title
        {
            return Err("The foreground window changed. No input sent.");
        }
        let label = &target.label;
        let mut matches = snapshot
            .elements
            .iter()
            .filter(|item| item.text.as_untrusted().trim().eq_ignore_ascii_case(label));
        let first = matches.next();
        let count = usize::from(first.is_some()) + matches.count();
        emit(Event::Grounding {
            matches: count,
            best_confidence: first.filter(|_| count == 1).map(|e| e.confidence),
        });
        let Some(element) = first else {
            return Err(
                "The suggested label was not found locally. Uncover it and check the foreground app.",
            );
        };
        if count != 1 {
            return Err("Multiple matching labels in the foreground window. No click available.");
        }
        let plan = waypilot_grounding::build_grounded_guidance(label, snapshot);
        let bounds = unique_bounds(&plan, label)
            .filter(|b| *b == element.overlay_bounds)
            .ok_or("Cannot verify a unique high-confidence target in the foreground app.")?;
        let review = Self {
            target: target.clone(),
            bounds,
            generation,
            zoom_target: None,
            task_only: false,
            ribbon: ribbon::observe(target, snapshot)
                .filter(|proof| same_label_bounds(proof.tab, bounds)),
        };
        if !review.can_click() {
            return Err("The suggested control is not eligible for a local click.");
        }
        Ok(review)
    }

    pub(crate) fn click_once(&self, cancel: &Cancellation) -> Result<Option<bool>, Error> {
        pointer::dispatch(
            &self.target.window,
            &self.target.monitor,
            self.bounds,
            Gesture::Click,
            cancel,
            None,
            |hud, _| self.read(cancel, hud),
        )
    }
}
