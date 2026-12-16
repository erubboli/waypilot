//! One clean thumbnail shared by all steps. Pixel coordinates stay in this module.
use crate::context::LogicalRect;
use std::sync::Arc;

#[derive(Clone, PartialEq)]
pub struct Thumbnail {
    rgb: Arc<[u8]>,
    size: (u32, u32),
}

impl Thumbnail {
    pub fn new(rgb: Vec<u8>, size: (u32, u32)) -> Option<Self> {
        let (w, h) = size;
        if !(1..=512).contains(&w) || !(1..=240).contains(&h) || rgb.len() != (3 * w * h) as usize {
            return None;
        }
        Some(Self {
            rgb: rgb.into(),
            size,
        })
    }

    pub fn target(
        &self,
        original: (u32, u32),
        bounds: LogicalRect,
        label: Option<String>,
    ) -> SnapshotTarget {
        let (w, h) = self.size;
        let sx = f64::from(w) / f64::from(original.0);
        let sy = f64::from(h) / f64::from(original.1);
        let left = (bounds.x * sx).floor() as u32;
        let top = (bounds.y * sy).floor() as u32;
        let right = ((bounds.x + bounds.width) * sx).ceil() as u32;
        let bottom = ((bounds.y + bounds.height) * sy).ceil() as u32;
        SnapshotTarget {
            thumbnail: self.clone(),
            label,
            proposal: None,
            pointer_hint: false,
            rect: [
                left.saturating_sub(5),
                top.saturating_sub(5),
                right.saturating_add(5).min(w),
                bottom.saturating_add(5).min(h),
            ],
        }
    }
}

/// English navigation tabs, never File, commands, or document content.
pub fn ribbon_tab(label: &str) -> bool {
    matches!(
        label.to_ascii_lowercase().as_str(),
        "home"
            | "insert"
            | "draw"
            | "design"
            | "layout"
            | "references"
            | "mailings"
            | "review"
            | "view"
    )
}

/// A suggestion for local inspection, never a grant to execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proposal {
    Menus(Vec<String>),
    Press,
    SetChecked(bool),
    /// The user selects a value from the live native widget, not from a model.
    Select,
    /// Local-only request for the unique visible vertical scrollbar.
    Scroll,
    /// Only the field is proposed. Its value comes from the local approval card.
    Fill,
}

#[derive(Clone, PartialEq)]
pub struct SnapshotTarget {
    thumbnail: Thumbnail,
    rect: [u32; 4],
    /// Only local OCR marks supply names. Estimated boxes have no search label.
    pub label: Option<String>,
    pub proposal: Option<Proposal>,
    /// A confident marked press may prefill a fresh local search, never its bounds.
    pub pointer_hint: bool,
}
impl std::fmt::Debug for SnapshotTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SnapshotTarget(<private>)")
    }
}
impl SnapshotTarget {
    pub fn size(&self) -> (u32, u32) {
        self.thumbnail.size
    }
    pub fn highlighted_rgb(&self) -> Vec<u8> {
        let mut rgb = self.thumbnail.rgb.to_vec();
        let (w, _) = self.size();
        let [l, t, r, b] = self.rect;
        let color = if self.label.is_some() {
            [0, 255, 210]
        } else {
            [255, 180, 35]
        };
        for (index, p) in rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (x, y) = (index as u32 % w, index as u32 / w);
            if x < l || x >= r || y < t || y >= b {
                for c in p {
                    *c /= 2;
                }
            } else {
                let distance = (x - l).min(y - t).min(r - 1 - x).min(b - 1 - y);
                match distance {
                    0 => p.fill(0),
                    1 | 2 => p.copy_from_slice(&color),
                    _ => (),
                }
            }
        }
        rgb
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_edges_and_distinguishes_estimates_without_mutating_the_source() {
        let source = Thumbnail::new(vec![204; 100 * 50 * 3], (100, 50)).unwrap();
        let bounds = LogicalRect::new(1600., 800., 400., 200.);
        let estimate = source.target((2000, 1000), bounds, None);
        let pixels = estimate.highlighted_rgb();
        let pixel = |x: usize, y: usize| &pixels[(y * 100 + x) * 3..(y * 100 + x + 1) * 3];
        assert_eq!(pixel(0, 0), [102; 3]);
        assert_eq!(pixel(90, 44), [204; 3]);
        assert_eq!(pixel(98, 44), [255, 180, 35]);
        assert_eq!(pixel(99, 44), [0; 3]);
        assert!(source.rgb.iter().all(|b| *b == 204));
        assert!(!format!("{estimate:?}").contains("204"));
        assert!(Thumbnail::new(vec![], (100, 50)).is_none());
    }
}
