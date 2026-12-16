//! Refine small Wordcraft labels from the same local capture. A fuzzy first
//! pass can locate a crop, never authorize input or supply click geometry.
use super::{
    Cancellation, GroundingError, RawTsvWord, cache_tile, fnv1a_hash_tile, parse_raw_tsv_words,
    run_single_tesseract_tsv, tile_cache,
};
use image::{GrayImage, imageops};
use waypilot_core::context::LogicalRect;

/// The same band is used for local OCR and for compositor overlap checks.
pub fn wordcraft_ribbon_bounds(window: LogicalRect) -> LogicalRect {
    let x = window.width.min(320.);
    let y = window.height.min(30.);
    LogicalRect::new(
        window.x + x,
        window.y + y,
        window.width.min(1120.) - x,
        (window.height - y).min(126.),
    )
}

/// Keep the changing page and title bar out of the cache key. This is a
/// search band in logical units, not a source of click coordinates.
pub(super) fn ribbon(
    gray: &[u8],
    w: u32,
    h: u32,
    logical_width: f64,
    cancel: &Cancellation,
) -> Result<Vec<RawTsvWord>, GroundingError> {
    let scale = f64::from(w) / logical_width;
    let px = |n: f64| (n * scale).round() as usize;
    let band = wordcraft_ribbon_bounds(LogicalRect::new(
        0.,
        0.,
        logical_width,
        f64::from(h) / scale,
    ));
    let x = px(band.x).min(w as usize);
    let end = px(band.x + band.width).min(w as usize);
    let y = px(band.y).min(h as usize);
    let rows = px(band.height).min(h as usize - y);
    if end <= x || rows == 0 {
        return Ok(Vec::new());
    }
    let strip: Vec<u8> = gray
        .chunks_exact(w as usize)
        .skip(y)
        .take(rows)
        .flat_map(|row| row[x..end].iter().copied())
        .collect();
    let mut words = super::ribbon_words(&strip, (end - x) as u32, rows as u32, cancel)?;
    for word in &mut words {
        word.left += x as f64;
        word.top += y as f64;
    }
    Ok(words)
}

fn line(
    crop: GrayImage,
    status: bool,
    cancel: &Cancellation,
) -> Result<Vec<RawTsvWord>, GroundingError> {
    cancel.check()?;
    let (w, h) = crop.dimensions();
    let key = fnv1a_hash_tile(w | if status { 1 << 30 } else { 1 << 29 }, h, crop.as_raw());
    if let Some(hit) = tile_cache().lock().ok().and_then(|m| m.get(&key).cloned()) {
        return Ok(hit);
    }
    // At fractional scale the two narrow ones in “110%” can fuse into a
    // letter. Increase vertical separation and keep only darker strokes.
    let (sx, sy, threshold) = match (status, h) {
        (true, 28..) => (4, 5, 135),
        (true, _) => (4, 4, 165),
        (false, _) => (2, 2, 0),
    };
    let mut image = imageops::resize(&crop, w * sx, h * sy, imageops::FilterType::Triangle);
    if status {
        for p in image.as_mut() {
            *p = if *p >= threshold { 255 } else { 0 };
        }
    }
    let mut bytes = format!("P5\n{} {}\n255\n", image.width(), image.height()).into_bytes();
    bytes.extend_from_slice(image.as_raw());
    let tsv = run_single_tesseract_tsv(&bytes, "7", cancel)?;
    let mut words = parse_raw_tsv_words(
        &tsv,
        usize::MAX - 1,
        0.,
        0.,
        (image.width().into(), image.height().into()),
        (true, true, true, true),
    );
    for word in &mut words {
        word.left /= f64::from(sx);
        word.top /= f64::from(sy);
        word.width /= f64::from(sx);
        word.height /= f64::from(sy);
    }
    cache_tile(cancel, key, &words)?;
    Ok(words)
}

pub(super) fn refine(
    gray: &[u8],
    size: (u32, u32),
    logical_width: f64,
    words: &mut Vec<RawTsvWord>,
    cancel: &Cancellation,
) -> Result<(), GroundingError> {
    let (w, h) = size;
    let scale = f64::from(w) / logical_width;
    if !(0.75..=3.).contains(&scale) || logical_width < 640. || f64::from(h) < 320. * scale {
        return Ok(());
    }
    let px = |n: f64| (n * scale).round() as u32;
    let mut add = Vec::new();
    let mut scan =
        |x: u32, y: u32, width: u32, height: u32, status: bool| -> Result<(), GroundingError> {
            if x + width > w || y + height > h {
                return Ok(());
            }
            let crop = GrayImage::from_fn(width, height, |dx, dy| {
                image::Luma([gray[((y + dy) * w + x + dx) as usize]])
            });
            let mut read = line(crop, status, cancel)?;
            let recognized = match read.as_slice() {
                [pct] if status => pct.text.ends_with('%'),
                [zoom, direction] if !status => {
                    zoom.text == "Zoom" && matches!(direction.text.as_str(), "In" | "Out")
                }
                _ => false,
            };
            if recognized && read.iter().all(|word| word.conf >= 85.) {
                for word in &mut read {
                    word.left += f64::from(x);
                    word.top += f64::from(y);
                }
                add.extend(read);
            }
            Ok(())
        };
    scan(w - px(56.), h - px(24.), px(56.), px(24.), true)?;
    // Restrict the secondary pass to distinct OCR anchors in the ribbon.
    let mut anchors = Vec::<(u32, u32)>::new();
    for word in words.iter().filter(|word| {
        word.top < 160. * scale && word.text.to_ascii_lowercase().starts_with("zoom")
    }) {
        let x = (word.left.round() as u32).saturating_sub(px(5.));
        let y = (word.top.round() as u32).saturating_sub(px(5.));
        if anchors
            .iter()
            .any(|(a, b)| x.abs_diff(*a) < px(5.) && y.abs_diff(*b) < px(5.))
        {
            continue;
        }
        anchors.push((x, y));
        scan(x, y, px(67.), px(19.), false)?;
        if anchors.len() == 5 {
            break;
        }
    }
    words.extend(add);
    Ok(())
}
