//! Set-of-Mark observations use shared-frame pixels, never desktop coordinates.
use super::{Cancellation, GroundedElement, GroundingError, LogicalRect, UntrustedObservation};
use image::{ImageEncoder, Rgb, RgbImage, codecs::png::PngEncoder, imageops};
use serde::Serialize;
use waypilot_core::snapshot::{SnapshotTarget, Thumbnail};
use waypilot_perception::Frame;

const MAX_EDGE: u32 = 1568;
const MAX_MARKS: usize = 128;

#[derive(Serialize)]
pub struct Mark {
    pub id: usize,
    pub label: UntrustedObservation<String>,
    pub role: String,
    pub bounds_1000: [u16; 4],
    #[serde(skip)]
    original: LogicalRect,
}

// Deliberately not Debug or Serialize: only the provider builds the wire request.
pub struct MarkedFrame {
    png: Vec<u8>,
    thumbnail: Thumbnail,
    elements: Vec<Mark>,
    size: (u32, u32),
}

impl MarkedFrame {
    pub fn observe(frame: &Frame, cancel: &Cancellation) -> Result<Self, GroundingError> {
        let snapshot = super::shared_snapshot(frame, cancel)?;
        render(frame, &snapshot.elements, cancel)
    }
    pub fn png(&self) -> &[u8] {
        &self.png
    }
    pub fn elements(&self) -> &[Mark] {
        &self.elements
    }
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn highlight(&self, rect: LogicalRect, id: Option<usize>) -> SnapshotTarget {
        let label = id
            .and_then(|id| self.elements.iter().find(|m| m.id == id))
            .map(|m| m.label.as_untrusted().trim().to_owned())
            .filter(|s| !s.is_empty());
        self.thumbnail.target(self.size, rect, label)
    }

    /// An invented ID cannot be rescued with a model-supplied box.
    pub fn resolve(
        &self,
        id: Option<usize>,
        fallback: Option<[u16; 4]>,
        confidence: f32,
    ) -> Option<LogicalRect> {
        if !(0.70..=1.0).contains(&confidence) {
            return None;
        }
        if let Some(id) = id {
            return self
                .elements
                .iter()
                .find(|m| m.id == id)
                .map(|m| m.original);
        }
        let [x, y, right, bottom] = fallback?;
        if right > 1000 || bottom > 1000 || x >= right || y >= bottom {
            return None;
        }
        let (sx, sy) = (self.size.0 as f64 / 1000., self.size.1 as f64 / 1000.);
        Some(LogicalRect::new(
            x as f64 * sx,
            y as f64 * sy,
            (right - x) as f64 * sx,
            (bottom - y) as f64 * sy,
        ))
    }
}

fn render(
    frame: &Frame,
    candidates: &[GroundedElement],
    cancel: &Cancellation,
) -> Result<MarkedFrame, GroundingError> {
    cancel.check()?;
    let (w, h) = frame.size();
    let scale = (MAX_EDGE as f64 / w.max(h) as f64).min(1.);
    let src = image::ImageBuffer::<Rgb<u8>, _>::from_raw(w, h, frame.pixels())
        .ok_or(GroundingError::Image)?;
    let scaled = |n: f64| (n * scale).round() as u32;
    let mut canvas = imageops::resize(
        &src,
        scaled(w as f64).max(1),
        scaled(h as f64).max(1),
        imageops::FilterType::Triangle,
    );
    // Downsample before adding mark numbers so the HUD shows only the chosen control.
    let ratio = (512. / w as f64).min(240. / h as f64).min(1.);
    let small = |n| ((n as f64 * ratio).round() as u32).max(1);
    let size = (small(w), small(h));
    let thumbnail = Thumbnail::new(
        imageops::thumbnail(&canvas, size.0, size.1).into_raw(),
        size,
    )
    .ok_or(GroundingError::Image)?;
    let mut elements = Vec::new();
    let mut occupied = Vec::new();
    for el in candidates {
        if elements.len() == MAX_MARKS {
            break;
        }
        let r = el.overlay_bounds;
        let x = scaled(r.x);
        let y = scaled(r.y);
        let right = scaled(r.x + r.width);
        let bottom = scaled(r.y + r.height);
        let digits = el.id.to_string();
        let width = digits.len() as u32 * 8 + 4;
        let height = 15;
        if width > canvas.width() || height > canvas.height() {
            continue;
        }
        let positions = [
            (x, y.saturating_sub(height)),
            (x, bottom),
            (right, y),
            (x.saturating_sub(width), y),
        ];
        let Some((tx, ty)) = positions
            .into_iter()
            .map(|(x, y)| {
                (
                    x.min(canvas.width() - width),
                    y.min(canvas.height() - height),
                )
            })
            .find(|&(x, y)| {
                occupied
                    .iter()
                    .all(|&(l, t, r, b)| x + width <= l || x >= r || y + height <= t || y >= b)
            })
        else {
            continue;
        };
        occupied.push((tx, ty, tx + width, ty + height));
        draw_tag(&mut canvas, tx, ty, width, &digits);
        let norm =
            |value: f64, max: u32| (value * 1000. / max as f64).round().clamp(0., 1000.) as u16;
        elements.push(Mark {
            id: el.id,
            label: el.text.clone(),
            role: el
                .semantic
                .as_ref()
                .map_or("text", |s| s.role.as_str())
                .into(),
            bounds_1000: [
                norm(r.x, w),
                norm(r.y, h),
                norm(r.x + r.width, w),
                norm(r.y + r.height, h),
            ],
            original: r,
        });
    }
    cancel.check()?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(
            canvas.as_raw(),
            canvas.width(),
            canvas.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|_| GroundingError::Image)?;
    cancel.check()?;
    Ok(MarkedFrame {
        thumbnail,
        png,
        elements,
        size: (w, h),
    })
}

// Three-bit rows for deterministic 3x5 numerals, independent of desktop fonts.
fn draw_tag(image: &mut RgbImage, x: u32, y: u32, w: u32, digits: &str) {
    const DIGITS: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 2, 2, 2],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    let ink = Rgb([0; 3]);
    for dy in 0..15 {
        for dx in 0..w {
            let border = dx == 0 || dx == w - 1 || dy == 0 || dy == 14;
            image.put_pixel(
                x + dx,
                y + dy,
                if border { ink } else { Rgb([255, 221, 0]) },
            );
        }
    }
    for (n, digit) in digits.bytes().enumerate() {
        for dy in 0..10 {
            for dx in 0..6 {
                if DIGITS[(digit - b'0') as usize][dy / 2] & (4 >> (dx / 2)) != 0 {
                    image.put_pixel(x + 3 + n as u32 * 8 + dx, y + 2 + dy as u32, ink);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GroundedElement;
    use waypilot_core::policy::UntrustedObservation;

    fn fixture() -> MarkedFrame {
        let frame = Frame::rgb(3200, 1600, vec![120; 3200 * 1600 * 3]).unwrap();
        let item = GroundedElement {
            id: 7,
            text: UntrustedObservation::new("Export".into()),
            overlay_bounds: LogicalRect::new(1500., 750., 200., 100.),
            confidence: 0.95,
            semantic: None,
        };
        render(&frame, &[item], &Cancellation::default()).unwrap()
    }

    #[test]
    fn tags_and_table_share_ids_and_do_not_modify_the_source() {
        let marked = fixture();
        let image = image::load_from_memory(marked.png()).unwrap().to_rgb8();
        assert_eq!(image.dimensions(), (1568, 784));
        assert!(image.pixels().any(|p| p.0 == [255, 221, 0]));
        assert_eq!(marked.elements()[0].id, 7);
        assert_eq!(marked.elements()[0].label.as_untrusted(), "Export");
        assert_eq!(
            marked
                .resolve(Some(7), Some([0, 0, 30, 30]), 0.9)
                .unwrap()
                .center(),
            (1600., 800.)
        );
    }

    #[test]
    fn rejects_unknown_ids_invalid_boxes_and_low_confidence() {
        let m = fixture();
        assert!(m.resolve(Some(999), Some([0, 0, 10, 10]), 1.).is_none());
        assert!(m.resolve(Some(7), None, 0.69).is_none());
        for bounds in [[0, 0, 1001, 1000], [40, 20, 20, 40], [0, 0, 0, 10]] {
            assert!(m.resolve(None, Some(bounds), 0.9).is_none());
        }
        let b = m.resolve(None, Some([250, 250, 750, 750]), 0.7).unwrap();
        assert_eq!(b, LogicalRect::new(800., 400., 1600., 800.));
        let estimate = m.highlight(b, None);
        assert!(estimate.label.is_none());
        assert_eq!(estimate.size(), (480, 240));
        let rgb = estimate.highlighted_rgb();
        let colors = rgb.as_chunks::<3>().0;
        assert!(colors.contains(&[255, 180, 35]));
        assert!(!colors.contains(&[255, 221, 0]));
    }
}
