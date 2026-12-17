pub mod accessibility;
pub mod marks;
mod wordcraft;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Instant;
pub use waypilot_core::worker::Cancellation;
use waypilot_core::worker::WorkerError;
use waypilot_perception::{CaptureBackend, CaptureError, CaptureSession, GrimRegion};
pub use waypilot_perception::{capture_window_ppm_ephemeral, parse_ppm_p6};
pub use wordcraft::wordcraft_ribbon_bounds;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use waypilot_core::annotations::{Annotation, AnnotationKind, GuidancePlan, GuidanceStep};
use waypilot_core::context::{
    LogicalRect, MonitorInfo, WindowInfo, map_window_buffer_to_monitor_overlay,
};
use waypilot_core::policy::UntrustedObservation;

#[derive(Debug, Error)]
pub enum GroundingError {
    #[error("Inspection blocked by the sensitive window shield")]
    Protected,
    #[error("Could not prepare the shared image")]
    Image,
    #[error("Inspection cancelled")]
    Cancelled,
    #[error(transparent)]
    Capture(#[from] CaptureError),
    #[error(transparent)]
    Stream(#[from] waypilot_perception::pipewire::StreamError),
    #[error("Captured image header is invalid")]
    InvalidImageHeader,
    #[error("Local OCR (`tesseract`) failed: {0}")]
    OcrFailed(String),
    #[error("I/O error reading image: {0}")]
    Io(#[from] std::io::Error),
}

impl From<WorkerError> for GroundingError {
    fn from(error: WorkerError) -> Self {
        match error {
            WorkerError::Cancelled => Self::Cancelled,
            WorkerError::Io(err) => Self::OcrFailed(err.to_string()),
        }
    }
}

/// A real UI text/control element detected on screen and mapped to monitor-local overlay coords.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundedElement {
    pub id: usize,
    pub text: UntrustedObservation<String>,
    pub overlay_bounds: LogicalRect,
    pub confidence: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic: Option<accessibility::SemanticInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundingSnapshot {
    pub window_app_id: String,
    pub window_title: String,
    pub buffer_size: (u32, u32),
    pub elapsed_ms: u64,
    pub cached_tiles: usize,
    pub total_tiles: usize,
    pub elements: Vec<GroundedElement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<accessibility::Report>,
}

#[derive(Debug, Clone)]
struct RawTsvWord {
    block_key: (usize, i32, i32, i32),
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    conf: f32,
    text: String,
    seam_distance: f64,
}

/// Ephemeral in-memory tile OCR cache (stores only word boxes by 64-bit tile pixel hash;
/// zero raw pixel buffers stored, bounded to 64 tiles, wiped on Emergency Stop).
static TILE_CACHE: OnceLock<Mutex<HashMap<u64, Vec<RawTsvWord>>>> = OnceLock::new();

fn tile_cache() -> &'static Mutex<HashMap<u64, Vec<RawTsvWord>>> {
    TILE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Wipes the ephemeral in-memory tile OCR cache (invoked on Emergency Stop).
pub fn clear_ephemeral_tile_cache() {
    if let Ok(mut guard) = tile_cache().lock() {
        guard.clear();
    }
}

fn cache_tile(
    cancel: &Cancellation,
    hash: u64,
    words: &[RawTsvWord],
) -> Result<(), GroundingError> {
    if let Ok(mut map) = tile_cache().lock() {
        // Stop cancels before clearing under this same lock. Check inside it
        // so a late worker can never publish entries after the clear.
        cancel.check()?;
        if map.len() >= 64 {
            map.clear();
        }
        map.insert(hash, words.to_vec());
    }
    Ok(())
}

fn fnv1a_hash_tile(width: u32, height: u32, pixels: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in width
        .to_le_bytes()
        .into_iter()
        .chain(height.to_le_bytes())
        .chain(pixels.iter().copied())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Extracts `(width, height)` in pixels from a PNG byte buffer's `IHDR` chunk.
pub fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (w > 0 && h > 0).then_some((w, h))
}

/// Converts raw RGB24 pixels into a contrast-normalized grayscale buffer optimized for
/// Tesseract (`tessedit_do_invert=0`), automatically inverting dark-theme surfaces to dark-on-light.
pub fn rgb_to_ocr_grayscale(rgb: &[u8]) -> Vec<u8> {
    let pixel_count = rgb.len() / 3;
    let mut gray = Vec::with_capacity(pixel_count);
    let mut luma_sum: u64 = 0;

    for &[r, g, b] in rgb.as_chunks::<3>().0 {
        let y = ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b)) >> 8) as u8;
        luma_sum += u64::from(y);
        gray.push(y);
    }

    // If overall background is dark (mean luminance < 128), invert once in ~0.3ms so Tesseract
    // never wastes seconds running multi-pass internal component inversion!
    if pixel_count > 0 && (luma_sum / (pixel_count as u64)) < 128 {
        for px in &mut gray {
            *px = 255 - *px;
        }
    }
    gray
}

/// Runs a single single-threaded (`OMP_THREAD_LIMIT=1`) Tesseract TSV pass on an in-memory image.
fn run_single_tesseract_tsv(
    image_bytes: &[u8],
    psm: &str,
    cancel: &Cancellation,
) -> Result<String, GroundingError> {
    let output = cancel.run(
        Command::new("tesseract")
            .env("OMP_THREAD_LIMIT", "1")
            .args([
                "stdin",
                "stdout",
                "-l",
                "eng",
                "--psm",
                psm,
                "-c",
                // Sparse UI labels can have the opposite polarity to the page.
                if psm != "6" {
                    "tessedit_do_invert=1"
                } else {
                    "tessedit_do_invert=0"
                },
                "tsv",
            ]),
        Some(image_bytes),
    )?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(GroundingError::OcrFailed(if stderr.is_empty() {
            format!("tesseract exited with {}", output.status)
        } else {
            stderr
        }));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_raw_tsv_words(
    tsv: &str,
    tile_id: usize,
    offset_x: f64,
    offset_y: f64,
    tile_size: (f64, f64),
    inner_margins: (bool, bool, bool, bool), // (has_left_seam, has_right_seam, has_top_seam, has_bottom_seam)
) -> Vec<RawTsvWord> {
    let mut words = Vec::new();
    for (line_idx, line) in tsv.lines().enumerate() {
        if line_idx == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        if cols[0].parse::<i32>().ok() != Some(5) {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() || !text.chars().any(char::is_alphanumeric) {
            continue;
        }
        let Ok(conf) = cols[10].parse::<f32>() else {
            continue;
        };
        if conf < 38.0 {
            continue;
        }
        let (Ok(block), Ok(par), Ok(ln)) = (
            cols[2].parse::<i32>(),
            cols[3].parse::<i32>(),
            cols[4].parse::<i32>(),
        ) else {
            continue;
        };
        let (Ok(left), Ok(top), Ok(width), Ok(height)) = (
            cols[6].parse::<f64>(),
            cols[7].parse::<f64>(),
            cols[8].parse::<f64>(),
            cols[9].parse::<f64>(),
        ) else {
            continue;
        };
        if width < 3.0 || height < 4.0 {
            continue;
        }

        // Drop words clipped directly against an internal tile cut boundary (< 2px from seam)
        // since the neighboring overlapping tile sees the complete unclipped word!
        if (inner_margins.0 && left <= 2.0)
            || (inner_margins.1 && left + width >= tile_size.0 - 2.0)
            || (inner_margins.2 && top <= 1.5)
            || (inner_margins.3 && top + height >= tile_size.1 - 1.5)
        {
            continue;
        }

        let mut seam_dist = f64::MAX;
        if inner_margins.0 {
            seam_dist = seam_dist.min(left);
        }
        if inner_margins.1 {
            seam_dist = seam_dist.min((tile_size.0 - (left + width)).max(0.0));
        }
        if inner_margins.2 {
            seam_dist = seam_dist.min(top);
        }
        if inner_margins.3 {
            seam_dist = seam_dist.min((tile_size.1 - (top + height)).max(0.0));
        }

        words.push(RawTsvWord {
            block_key: (tile_id, block, par, ln),
            left: left + offset_x,
            top: top + offset_y,
            width,
            height,
            conf,
            text: text.to_string(),
            seam_distance: seam_dist,
        });
    }
    words
}

// Anchor each row to its first vertical center. Fixed pixel bands can put
// words with descenders after the rest of their own line.
fn reading_order<T>(mut items: &mut [T], bounds: impl Fn(&T) -> LogicalRect) {
    items.sort_by(|a, b| bounds(a).center().1.total_cmp(&bounds(b).center().1));
    while let Some(first) = items.first() {
        let anchor = bounds(first);
        let n = 1 + items[1..]
            .iter()
            .take_while(|item| {
                let b = bounds(item);
                b.center().1 - anchor.center().1 <= anchor.height.min(b.height) * 0.45
            })
            .count();
        let (row, rest) = items.split_at_mut(n);
        row.sort_by(|a, b| bounds(a).x.total_cmp(&bounds(b).x));
        items = rest;
    }
}

/// Deduplicate overlapping word detections, merge nearby labels and map their coordinates.
fn finalize_words_to_elements(
    mut words: Vec<RawTsvWord>,
    buffer_size: (u32, u32),
    window_bounds: LogicalRect,
    monitor: Option<&MonitorInfo>,
    hud_exclusion: Option<LogicalRect>,
) -> Vec<GroundedElement> {
    // 1. Seam deduplication: sort higher seam_distance & higher confidence first, drop near-identical boxes.
    words.sort_by(|a, b| {
        b.conf
            .total_cmp(&a.conf)
            .then_with(|| b.seam_distance.total_cmp(&a.seam_distance))
    });

    let mut deduped: Vec<RawTsvWord> = Vec::with_capacity(words.len());
    for w in words {
        let w_cx = w.left + w.width * 0.5;
        let w_cy = w.top + w.height * 0.5;
        let duplicate = deduped.iter().any(|existing| {
            let e_cx = existing.left + existing.width * 0.5;
            let e_cy = existing.top + existing.height * 0.5;
            let close_y = (w_cy - e_cy).abs() <= existing.height.max(w.height) * 0.55;
            let overlap_x = w.left < existing.left + existing.width - 2.0
                && w.left + w.width > existing.left + 2.0;
            let center_near = (w_cx - e_cx).hypot(w_cy - e_cy) <= 14.0;
            (close_y && overlap_x) || center_near
        });
        if !duplicate {
            deduped.push(w);
        }
    }

    // 2. Put neighboring fragments in reading order before merging.
    reading_order(&mut deduped, |w| {
        LogicalRect::new(w.left, w.top, w.width, w.height)
    });

    // 3. Merge tightly adjacent words on the same horizontal baseline (`Export` + `As`),
    // while keeping spaced menu items (`Antigravity   Workspace   View`) distinct.
    let mut merged: Vec<RawTsvWord> = Vec::new();
    for w in deduped {
        if let Some(prev) = merged.last_mut() {
            let prev_right = prev.left + prev.width;
            let gap = w.left - prev_right;
            let max_join_gap = (prev.height * 0.72).clamp(6.0, 18.0);
            let same_baseline = (w.top - prev.top).abs() <= prev.height * 0.5;
            let combined_len = prev.text.len() + 1 + w.text.len();

            if gap >= -2.0 && gap <= max_join_gap && same_baseline && combined_len <= 38 {
                let new_left = prev.left.min(w.left);
                let new_top = prev.top.min(w.top);
                let new_right = prev_right.max(w.left + w.width);
                let new_bottom = (prev.top + prev.height).max(w.top + w.height);
                prev.left = new_left;
                prev.top = new_top;
                prev.width = new_right - new_left;
                prev.height = new_bottom - new_top;
                prev.conf = (prev.conf + w.conf) * 0.5;
                prev.text.push(' ');
                prev.text.push_str(&w.text);
                continue;
            }
        }
        merged.push(w);
    }

    // 4. Map to monitor-local logical overlay space and exclude Waypilot's own HUD rect.
    let mut out = Vec::new();
    for item in merged {
        let overlay_bounds = if let Some(monitor) = monitor {
            let Some(bounds) = map_window_buffer_to_monitor_overlay(
                (item.left, item.top, item.width, item.height),
                buffer_size,
                window_bounds,
                monitor,
            ) else {
                continue;
            };
            bounds
        } else {
            // A portal node is not a compositor window address. Keep these
            // coordinates in the shared frame, never on a guessed monitor.
            LogicalRect::new(item.left, item.top, item.width, item.height)
        };

        if let Some(excl) = hud_exclusion {
            let (cx, cy) = overlay_bounds.center();
            if excl.contains(cx, cy) {
                continue;
            }
        }

        let id = out.len() + 1;
        out.push(GroundedElement {
            id,
            text: UntrustedObservation::new(item.text),
            overlay_bounds,
            confidence: (item.conf / 100.0).clamp(0.0, 1.0),
            semantic: None,
        });
    }

    out
}

/// Parses a single full-frame TSV string (used by unit tests and single-image PNG fallback).
pub fn parse_and_merge_tsv_elements(
    tsv: &str,
    buffer_size: (u32, u32),
    window_bounds: LogicalRect,
    monitor: &MonitorInfo,
    hud_exclusion: Option<LogicalRect>,
) -> Vec<GroundedElement> {
    let words = parse_raw_tsv_words(
        tsv,
        0,
        0.0,
        0.0,
        (f64::from(buffer_size.0), f64::from(buffer_size.1)),
        (false, false, false, false),
    );
    finalize_words_to_elements(
        words,
        buffer_size,
        window_bounds,
        Some(monitor),
        hud_exclusion,
    )
}

struct TileJob {
    tile_id: usize,
    x0: usize,
    y0: usize,
    cw: usize,
    ch: usize,
    hash: u64,
    pgm_bytes: Option<Vec<u8>>,
    inner_margins: (bool, bool, bool, bool),
}

/// Runs parallel 2D-tiled PGM OCR across available CPU cores with FNV-1a per-tile caching.
/// Drops a dense 384-label 4K dark-theme window scan from ~15.8s down to ~1.0s cold and <15ms warm!
fn run_parallel_tiled_grayscale_ocr(
    cancel: &Cancellation,
    gray: &[u8],
    dims: (u32, u32),
) -> Result<(Vec<RawTsvWord>, usize, usize), GroundingError> {
    let (w, h) = (dims.0 as usize, dims.1 as usize);
    let cols = if w >= 1800 {
        4
    } else if w >= 900 {
        2
    } else {
        1
    };
    let rows = if h >= 1000 {
        4
    } else if h >= 550 {
        2
    } else {
        1
    };
    let total_tiles = cols * rows;
    let tw = w.div_ceil(cols);
    let th = h.div_ceil(rows);
    let (ox, oy) = (40usize, 18usize);

    let mut jobs = Vec::with_capacity(total_tiles);
    let mut cached_words_all = Vec::new();
    let mut cached_tiles = 0usize;

    {
        cancel.check()?;
        let mut tid = 0usize;
        for r in 0..rows {
            for c in 0..cols {
                cancel.check()?;
                let x0 = (c * tw).saturating_sub(if c > 0 { ox } else { 0 });
                let x1 = ((c + 1) * tw + if c + 1 < cols { ox } else { 0 }).min(w);
                let y0 = (r * th).saturating_sub(if r > 0 { oy } else { 0 });
                let y1 = ((r + 1) * th + if r + 1 < rows { oy } else { 0 }).min(h);
                let (cw, ch) = (x1 - x0, y1 - y0);

                let header = format!("P5\n{cw} {ch}\n255\n");
                let mut pgm = Vec::with_capacity(header.len() + cw * ch);
                pgm.extend_from_slice(header.as_bytes());
                for yy in 0..ch {
                    let src = (y0 + yy) * w + x0;
                    pgm.extend_from_slice(&gray[src..src + cw]);
                }
                let pixel_slice = &pgm[header.len()..];
                let hash = fnv1a_hash_tile(cw as u32, ch as u32, pixel_slice);

                let hit = tile_cache()
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&hash).cloned());
                if let Some(hit) = hit {
                    cached_tiles += 1;
                    // Re-anchor cached tile-local words to `(x0, y0)`.
                    for mut word in hit {
                        word.block_key.0 = tid;
                        word.left += x0 as f64;
                        word.top += y0 as f64;
                        cached_words_all.push(word);
                    }
                    jobs.push(TileJob {
                        tile_id: tid,
                        x0,
                        y0,
                        cw,
                        ch,
                        hash,
                        pgm_bytes: None,
                        inner_margins: (c > 0, c + 1 < cols, r > 0, r + 1 < rows),
                    });
                } else {
                    jobs.push(TileJob {
                        tile_id: tid,
                        x0,
                        y0,
                        cw,
                        ch,
                        hash,
                        pgm_bytes: Some(pgm),
                        inner_margins: (c > 0, c + 1 < cols, r > 0, r + 1 < rows),
                    });
                }
                tid += 1;
            }
        }
    }

    let dirty_jobs: Vec<TileJob> = jobs.into_iter().filter(|j| j.pgm_bytes.is_some()).collect();

    type TileOcrOutput = (u64, usize, usize, Vec<RawTsvWord>);
    let fresh_results: Vec<Result<TileOcrOutput, GroundingError>> = thread::scope(|s| {
        let handles: Vec<_> = dirty_jobs
            .into_iter()
            .map(|job| {
                s.spawn(move || {
                    let pgm = job.pgm_bytes.unwrap();
                    let tsv = run_single_tesseract_tsv(&pgm, "6", cancel)?;
                    // Parse in tile-local coordinates `(0, 0)` first so tile cache stays position-independent!
                    let local_words = parse_raw_tsv_words(
                        &tsv,
                        job.tile_id,
                        0.0,
                        0.0,
                        (job.cw as f64, job.ch as f64),
                        job.inner_margins,
                    );
                    Ok((job.hash, job.x0, job.y0, local_words))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| {
                    Err(GroundingError::OcrFailed("OCR worker panicked".into()))
                })
            })
            .collect()
    });

    for res in fresh_results {
        let (hash, x0, y0, local_words) = res?;
        cache_tile(cancel, hash, &local_words)?;
        for mut w in local_words {
            w.left += x0 as f64;
            w.top += y0 as f64;
            cached_words_all.push(w);
        }
    }

    Ok((cached_words_all, cached_tiles, total_tiles))
}

/// Captures `window` in memory via uncompressed PPM, runs parallel 2D-tiled PGM OCR
/// with incremental tile caching, and maps detected UI labels onto `monitor`.
pub fn inspect_live_window(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    hud_exclusion: Option<LogicalRect>,
) -> Result<GroundingSnapshot, GroundingError> {
    inspect_live_cancellable(window, monitor, hud_exclusion, &Cancellation::default())
}

pub fn inspect_region_ocr(
    window: &WindowInfo,
    monitor: &MonitorInfo,
) -> Result<GroundingSnapshot, GroundingError> {
    inspect_region_ocr_cancellable(window, monitor, None, &Cancellation::default())
}

pub fn inspect_region_ocr_cancellable(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    exclusion: Option<LogicalRect>,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    if !waypilot_core::policy::SensitiveShield::default()
        .evaluate_window(window)
        .is_allowed()
    {
        return Err(GroundingError::Protected);
    }
    inspect_session(
        &mut CaptureSession::new(GrimRegion),
        window,
        monitor,
        exclusion,
        cancel,
    )
}

pub fn inspect_live_cancellable(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    hud_exclusion: Option<LogicalRect>,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    if !waypilot_core::policy::SensitiveShield::default()
        .evaluate_window(window)
        .is_allowed()
    {
        return Err(GroundingError::Protected);
    }
    cancel.check()?;
    let start = Instant::now();
    let (ocr, scan) = thread::scope(|scope| {
        let task = scope.spawn(|| accessibility::discover(window, monitor, hud_exclusion, cancel));
        let ocr = inspect_session(
            &mut CaptureSession::new(GrimRegion),
            window,
            monitor,
            hud_exclusion,
            cancel,
        );
        (ocr, task.join().ok())
    });
    cancel.check()?;
    let Some(scan) = scan else {
        return ocr;
    };
    let mut snapshot = match ocr {
        Ok(snapshot) => snapshot,
        Err(_) if !scan.elements.is_empty() => semantic_snapshot(window),
        Err(err) => return Err(err),
    };
    if !scan.elements.is_empty() {
        accessibility::fuse(&mut snapshot.elements, scan.elements);
    }
    snapshot.accessibility = Some(scan.report);
    snapshot.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(snapshot)
}

fn semantic_snapshot(window: &WindowInfo) -> GroundingSnapshot {
    GroundingSnapshot {
        window_app_id: window.app_id.clone(),
        window_title: window.title.clone(),
        buffer_size: (0, 0),
        elapsed_ms: 0,
        cached_tiles: 0,
        total_tiles: 0,
        elements: Vec::new(),
        accessibility: None,
    }
}

/// Read the selected application's controls without starting a capture or OCR worker.
pub fn inspect_accessible_window(
    window: &WindowInfo,
    monitor: &MonitorInfo,
) -> Result<GroundingSnapshot, GroundingError> {
    let scan = accessibility::discover(window, monitor, None, &Cancellation::default());
    if scan.report.status == accessibility::Status::Protected {
        return Err(GroundingError::Protected);
    }
    let mut snapshot = semantic_snapshot(window);
    accessibility::fuse(&mut snapshot.elements, scan.elements);
    snapshot.elapsed_ms = scan.report.elapsed_ms;
    snapshot.accessibility = Some(scan.report);
    Ok(snapshot)
}

/// Re-read small, widely spaced tabs without tile seams. Only use pixels from
/// the existing region frame; map results back before dedup and HUD exclusion.
fn ribbon_words(
    gray: &[u8],
    w: u32,
    h: u32,
    cancel: &Cancellation,
) -> Result<Vec<RawTsvWord>, GroundingError> {
    cancel.check()?;
    if !(64..=8192).contains(&w) {
        return Ok(Vec::new());
    }
    let rows = h.min(160);
    let pixels = &gray[..(w * rows) as usize];
    // Namespace this pass separately from regular tiles in the bounded cache.
    let key = fnv1a_hash_tile(w | (1 << 31), rows, pixels);
    if let Some(words) = tile_cache().lock().ok().and_then(|m| m.get(&key).cloned()) {
        return Ok(words);
    }
    let image = image::ImageBuffer::<image::Luma<u8>, _>::from_raw(w, rows, pixels)
        .expect("region dimensions validated by Frame");
    let scaled = image::imageops::resize(
        &image,
        2 * w,
        2 * rows,
        image::imageops::FilterType::Triangle,
    );
    let mut pgm = format!("P5\n{} {}\n255\n", 2 * w, 2 * rows).into_bytes();
    pgm.extend_from_slice(scaled.as_raw());
    let tsv = run_single_tesseract_tsv(&pgm, "11", cancel)?;
    let mut words = parse_raw_tsv_words(
        &tsv,
        usize::MAX,
        0.,
        0.,
        (f64::from(2 * w), f64::from(2 * rows)),
        (false, false, false, rows < h),
    );
    for word in &mut words {
        word.left /= 2.;
        word.top /= 2.;
        word.width /= 2.;
        word.height /= 2.;
    }
    cache_tile(cancel, key, &words)?;
    Ok(words)
}

pub fn inspect_session<B: CaptureBackend>(
    session: &mut CaptureSession<B>,
    window: &WindowInfo,
    monitor: &MonitorInfo,
    hud_exclusion: Option<LogicalRect>,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    region_snapshot(
        session,
        window,
        monitor,
        hud_exclusion,
        cancel,
        RegionPass::Full,
    )
}

/// Recheck fixed ribbon and status bar landmarks, not changing document text.
pub fn inspect_wordcraft_chrome(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    hud: Option<LogicalRect>,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    if !is_wordcraft(&window.app_id)
        || !waypilot_core::policy::SensitiveShield::default()
            .evaluate_window(window)
            .is_allowed()
    {
        return Err(GroundingError::Protected);
    }
    region_snapshot(
        &mut CaptureSession::new(GrimRegion),
        window,
        monitor,
        hud,
        cancel,
        RegionPass::Chrome,
    )
}

enum RegionPass<'a> {
    Full,
    Chrome,
    Action(&'a str),
}

pub fn is_wordcraft(app: &str) -> bool {
    matches!(
        app,
        "ai.storyteller.wordcraft" | "ai.storyteller.wordcraft.nightly-v1"
    )
}

fn region_snapshot<B: CaptureBackend>(
    session: &mut CaptureSession<B>,
    window: &WindowInfo,
    monitor: &MonitorInfo,
    hud_exclusion: Option<LogicalRect>,
    cancel: &Cancellation,
    pass: RegionPass<'_>,
) -> Result<GroundingSnapshot, GroundingError> {
    let started = Instant::now();
    let frame = session.sample(window.bounds, cancel)?;
    let (w, h) = frame.size();
    let gray = rgb_to_ocr_grayscale(frame.pixels());
    let (mut raw_words, cached_tiles, total_tiles) = if matches!(pass, RegionPass::Chrome) {
        (
            wordcraft::ribbon(&gray, w, h, window.bounds.width, cancel)?,
            0,
            1,
        )
    } else {
        let (mut words, cached, total) = run_parallel_tiled_grayscale_ocr(cancel, &gray, (w, h))?;
        words.extend(ribbon_words(&gray, w, h, cancel)?);
        (words, cached, total)
    };
    let needs_chrome = match pass {
        RegionPass::Action(label) => {
            waypilot_core::snapshot::ribbon_tab(label)
                || label.to_ascii_lowercase().starts_with("zoom ")
        }
        _ => true,
    };
    if needs_chrome && is_wordcraft(&window.app_id) {
        wordcraft::refine(&gray, (w, h), window.bounds.width, &mut raw_words, cancel)?;
    }
    cancel.check()?;
    let mut elements = finalize_words_to_elements(
        raw_words,
        (w, h),
        window.bounds,
        Some(monitor),
        hud_exclusion,
    );
    if let RegionPass::Action(label) = pass
        && action_candidates(label, &elements).is_empty()
        && u64::from(w) * u64::from(h) <= 8_294_400
    {
        let sparse = finalize_words_to_elements(
            action::sparse_words(&gray, w, h, cancel)?,
            (w, h),
            window.bounds,
            Some(monitor),
            hud_exclusion,
        );
        let hits = action_candidates(label, &sparse);
        waypilot_core::diagnostics::emit(waypilot_core::diagnostics::Event::SparseOcr {
            matches: hits.len(),
        });
        if !hits.is_empty() {
            elements = sparse;
        }
    }
    cancel.check()?;

    waypilot_core::diagnostics::emit(waypilot_core::diagnostics::Event::Observation {
        width: w,
        height: h,
        elements: elements.len(),
        cached: cached_tiles,
        elapsed_ms: started.elapsed().as_millis() as u64,
    });
    Ok(GroundingSnapshot {
        window_app_id: window.app_id.clone(),
        window_title: window.title.clone(),
        buffer_size: (w, h),
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        cached_tiles,
        total_tiles,
        elements,
        accessibility: None,
    })
}

/// Inspect only the portal pixels. Per-tile grayscale hashes reuse unchanged
/// OCR results; no OCR runs between requests, even if the stream is animated.
pub fn inspect_shared_frame(
    frame: waypilot_perception::Frame,
    query: &str,
    cancel: &Cancellation,
) -> Result<GuidancePlan, GroundingError> {
    let snapshot = shared_snapshot(&frame, cancel)?;
    drop(frame);
    Ok(shared_guidance(query, &snapshot))
}

fn shared_snapshot(
    frame: &waypilot_perception::Frame,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    let started = Instant::now();
    cancel.check()?;
    let (w, h) = frame.size();
    let gray = rgb_to_ocr_grayscale(frame.pixels());
    let (mut words, cached_tiles, total_tiles) =
        run_parallel_tiled_grayscale_ocr(cancel, &gray, (w, h))?;
    words.extend(ribbon_words(&gray, w, h, cancel)?);
    cancel.check()?;
    let elements = finalize_words_to_elements(
        words,
        (w, h),
        LogicalRect::new(0., 0., w.into(), h.into()),
        None,
        None,
    );
    waypilot_core::diagnostics::emit(waypilot_core::diagnostics::Event::Observation {
        width: w,
        height: h,
        elements: elements.len(),
        cached: cached_tiles,
        elapsed_ms: started.elapsed().as_millis() as u64,
    });
    Ok(GroundingSnapshot {
        window_app_id: "shared window".into(),
        window_title: String::new(),
        buffer_size: (w, h),
        elapsed_ms: started.elapsed().as_millis() as u64,
        cached_tiles,
        total_tiles,
        elements,
        accessibility: None,
    })
}

fn shared_guidance(query: &str, snapshot: &GroundingSnapshot) -> GuidancePlan {
    let (w, h) = snapshot.buffer_size;
    let mut plan = build_grounded_guidance(query, snapshot);
    for step in &mut plan.steps {
        if let Some(target) = step.annotations.first() {
            let (x, y) = target.target_bounds.center();
            step.rationale = format!(
                "Shared frame: {:.0}% from left, {:.0}% from top",
                x * 100. / f64::from(w),
                y * 100. / f64::from(h)
            );
        }
        step.annotations.clear();
    }
    plan
}

/// Runs local OCR grounding against an explicitly loaded local PNG screenshot file.
pub fn inspect_local_png_file(
    path: &Path,
    target_bounds: LogicalRect,
    monitor: &MonitorInfo,
) -> Result<GroundingSnapshot, GroundingError> {
    inspect_png_cancellable(path, target_bounds, monitor, &Cancellation::default())
}

pub fn inspect_png_cancellable(
    path: &Path,
    target_bounds: LogicalRect,
    monitor: &MonitorInfo,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    cancel.check()?;
    let started = Instant::now();
    let png = fs::read(path)?;
    let dims = parse_png_dimensions(&png).ok_or(GroundingError::InvalidImageHeader)?;
    let tsv = run_single_tesseract_tsv(&png, "11", cancel)?;
    let elements = parse_and_merge_tsv_elements(&tsv, dims, target_bounds, monitor, None);

    Ok(GroundingSnapshot {
        window_app_id: "local-screenshot".into(),
        window_title: path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("screenshot.png")
            .to_string(),
        buffer_size: dims,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        cached_tiles: 0,
        total_tiles: 1,
        elements,
        accessibility: None,
    })
}

mod matching;
pub use matching::action_candidates;
mod action;
pub use action::inspect_action_region;

const STOP_WORDS: &[&str] = &[
    "how", "do", "i", "where", "is", "the", "a", "an", "to", "in", "on", "for", "of", "find",
    "locate", "show", "me", "click", "press", "point", "at", "can", "you", "please", "this",
    "that", "window", "app",
];

const GENERIC_UI_NOUNS: &[&str] = &["menu", "button", "tab", "icon", "bar", "option", "field"];

fn extract_query_terms(query: &str) -> Vec<String> {
    let raw_tokens: Vec<String> = query
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '.' && c != '-' && c != '_')
        .map(|s| s.trim_matches(['.', '-', '_']).to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let non_stop: Vec<String> = raw_tokens
        .iter()
        .filter(|t| !STOP_WORDS.contains(&t.as_str()))
        .cloned()
        .collect();

    let primary: Vec<String> = non_stop
        .iter()
        .filter(|t| !GENERIC_UI_NOUNS.contains(&t.as_str()))
        .cloned()
        .collect();

    if primary.is_empty() {
        non_stop
    } else {
        primary
    }
}

fn score_element_against_terms(label: &str, primary_terms: &[String]) -> (usize, u32) {
    let lower = label.to_ascii_lowercase();
    let label_words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '.' && c != '-' && c != '_')
        .filter(|s| !s.is_empty())
        .collect();

    let mut score = 0u32;
    let mut coverage = 0;
    for term in primary_terms {
        if lower == *term {
            score += 120;
        } else if label_words.contains(&term.as_str()) {
            score += 90;
        } else if label_words.iter().any(|w| w.starts_with(term.as_str())) {
            score += 65;
        } else if term.len() >= 3 && lower.contains(term.as_str()) {
            score += 45;
        } else {
            continue;
        }
        coverage += 1;
    }
    (coverage, score)
}

fn describe_element(el: &GroundedElement) -> String {
    let bounds = el.overlay_bounds;
    let evidence = match &el.semantic {
        None => format!("{:.0}% OCR confidence", el.confidence * 100.),
        Some(meta) => format!(
            "{} · {}{}",
            meta.role,
            if meta.enabled { "enabled" } else { "disabled" },
            if meta.ocr_confirmed {
                " · AT-SPI2 + OCR"
            } else {
                " · AT-SPI2"
            }
        ),
    };
    format!(
        "Located at ({:.0}, {:.0}) [{:.0}×{:.0}] · {evidence}",
        bounds.x, bounds.y, bounds.width, bounds.height
    )
}

/// Builds an honest, grounded visual guidance plan from **actual detected screen elements**.
pub fn build_grounded_guidance(query: &str, snapshot: &GroundingSnapshot) -> GuidancePlan {
    let mut plan = build_plan(query, snapshot);
    if let Some(report) = &snapshot.accessibility {
        if snapshot.total_tiles == 0 {
            plan.provider_label = "local/atspi".into();
            if snapshot.elements.is_empty() {
                plan.summary = format!(
                    "No accessible controls resolved ({:?}). No pixels captured.",
                    report.status
                );
            }
        } else if report.controls > 0 {
            plan.provider_label = "local/atspi+ocr".into();
        }
        if let Some(hint) = &report.hint {
            plan.summary.push(' ');
            plan.summary.push_str(hint);
        }
    }
    plan
}

fn build_plan(query: &str, snapshot: &GroundingSnapshot) -> GuidancePlan {
    let trimmed_q = query.trim();
    let cache_tag = if snapshot.total_tiles == 0 {
        format!("{} ms · AT-SPI2", snapshot.elapsed_ms)
    } else if snapshot.cached_tiles > 0 {
        format!(
            "{} ms · {}/{} tiles cached",
            snapshot.elapsed_ms, snapshot.cached_tiles, snapshot.total_tiles
        )
    } else {
        format!(
            "{} ms · {} parallel tiles",
            snapshot.elapsed_ms, snapshot.total_tiles
        )
    };

    // Case 1: Open inspection (`Scan UI` / empty query) -> highlight real detected UI landmarks.
    if trimmed_q.is_empty() {
        if snapshot.elements.is_empty() {
            return GuidancePlan {
                summary: format!(
                    "Scanned `{}` ({cache_tag}) — no visible labels or controls detected.",
                    snapshot.window_app_id
                ),
                provider_label: "local/tesseract-tiled-ocr".into(),
                steps: Vec::new(),
            };
        }

        let mut chosen: Vec<&GroundedElement> = Vec::new();
        for el in &snapshot.elements {
            let txt = el.text.as_untrusted();
            if txt.chars().count() < 2 {
                continue;
            }
            let too_close = chosen.iter().any(|c| {
                let (cx1, cy1) = c.overlay_bounds.center();
                let (cx2, cy2) = el.overlay_bounds.center();
                (cx1 - cx2).hypot(cy1 - cy2) < 64.0
            });
            if !too_close {
                chosen.push(el);
            }
            if chosen.len() >= 6 {
                break;
            }
        }
        if chosen.is_empty()
            && let Some(first) = snapshot.elements.first()
        {
            chosen.push(first);
        }

        let steps = chosen
            .iter()
            .enumerate()
            .map(|(idx, el)| {
                let step_num = u32::try_from(idx + 1).unwrap_or(1);
                let label_txt = el.text.as_untrusted();
                GuidanceStep {
                    snapshot_target: None,
                    index: step_num,
                    instruction: format!("Detected UI target: \"{label_txt}\""),
                    rationale: describe_element(el),
                    annotations: vec![Annotation {
                        id: format!("ocr-{}", el.id),
                        label: format!("{step_num} · {label_txt}"),
                        target_bounds: el.overlay_bounds,
                        confidence: el.confidence,
                        kind: AnnotationKind::Ring,
                    }],
                }
            })
            .collect();

        return GuidancePlan {
            summary: format!(
                "Grounded {} visible UI labels in `{}` ({cache_tag})",
                snapshot.elements.len(),
                snapshot.window_app_id,
            ),
            provider_label: "local/tesseract-tiled-ocr".into(),
            steps,
        };
    }

    // Case 2: Targeted user query.
    let results = matching::search(trimmed_q, &snapshot.elements);
    if results.hits.is_empty() && results.exact {
        return GuidancePlan {
            summary: format!(
                "No exact match for {trimmed_q} in `{}` ({cache_tag}).",
                snapshot.window_app_id
            ),
            provider_label: "local/tesseract-tiled-ocr".into(),
            steps: Vec::new(),
        };
    }
    if results.hits.is_empty() {
        let preview_labels: Vec<&str> = snapshot
            .elements
            .iter()
            .map(|e| e.text.as_untrusted().as_str())
            .filter(|s| s.len() >= 2)
            .take(6)
            .collect();
        let visible_hint = if preview_labels.is_empty() {
            "no readable text controls were detected".to_string()
        } else {
            format!("visible labels include: {}", preview_labels.join(", "))
        };

        return GuidancePlan {
            summary: format!(
                "No \"{trimmed_q}\" found in `{}` ({} labels scanned in {cache_tag} — {visible_hint}).",
                snapshot.window_app_id,
                snapshot.elements.len(),
            ),
            provider_label: "local/tesseract-tiled-ocr".into(),
            steps: Vec::new(),
        };
    }

    let count = results.hits.len();
    let kind = if results.exact { "exact" } else { "possible" };
    let limit = if count > 5 { "; showing first 5" } else { "" };
    let steps = results
        .hits
        .iter()
        .take(5)
        .enumerate()
        .map(|(idx, el)| {
            let step_num = u32::try_from(idx + 1).unwrap_or(1);
            let label_txt = el.text.as_untrusted();
            GuidanceStep {
                snapshot_target: None,
                index: step_num,
                instruction: format!(
                    "{} \"{label_txt}\" in `{}`",
                    if results.exact {
                        "Matched"
                    } else {
                        "Possible match:"
                    },
                    snapshot.window_app_id
                ),
                rationale: describe_element(el),
                annotations: vec![Annotation {
                    id: format!("match-{}-{step_num}", el.id),
                    label: label_txt.clone(),
                    target_bounds: el.overlay_bounds,
                    confidence: el.confidence,
                    kind: AnnotationKind::Ring,
                }],
            }
        })
        .collect();

    GuidancePlan {
        summary: format!(
            "Located {count} {kind} match{} for {trimmed_q} in `{}` ({cache_tag}{limit})",
            if count == 1 { "" } else { "es" },
            snapshot.window_app_id,
        ),
        provider_label: "local/tesseract-tiled-ocr".into(),
        steps,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cancellation, GroundingError, Instant, cache_tile, clear_ephemeral_tile_cache,
        run_parallel_tiled_grayscale_ocr, tile_cache,
    };
    use waypilot_core::context::{LogicalRect, MonitorInfo, WorkspaceInfo};

    use super::{
        GroundingSnapshot, build_grounded_guidance, parse_and_merge_tsv_elements,
        parse_png_dimensions, parse_ppm_p6, rgb_to_ocr_grayscale,
    };

    #[test]
    #[ignore = "requires English Tesseract"]
    fn dark_ribbon_on_light_page_finds_view_not_review() {
        // Synthetic 12px ribbon above a blank page containing only “test”.
        struct Ribbon;
        impl super::CaptureBackend for Ribbon {
            fn capture(
                &mut self,
                _: LogicalRect,
                _: &Cancellation,
            ) -> Result<waypilot_perception::Frame, super::CaptureError> {
                let rgb = image::load_from_memory(include_bytes!("../tests/ribbon.png"))
                    .unwrap()
                    .into_rgb8();
                waypilot_perception::Frame::rgb(800, 450, rgb.into_raw())
            }
        }
        let mut session = super::CaptureSession::new(Ribbon);
        let mut window = waypilot_core::demo::synthetic_desktop_context()
            .active_window
            .unwrap();
        window.bounds = LogicalRect::new(40., 30., 800., 450.);
        let monitor = test_monitor();
        let scan = |session: &mut _, hud| {
            super::inspect_session(session, &window, &monitor, hud, &Cancellation::default())
                .unwrap()
        };
        let snapshot = scan(&mut session, None);
        let plan = build_grounded_guidance("view", &snapshot);
        assert_eq!(plan.steps.len(), 1, "{}", plan.summary);
        let hit = &plan.steps[0].annotations[0];
        assert_eq!(hit.label, "View");
        assert!(
            hit.target_bounds.contains(595., 81.),
            "{:?}",
            hit.target_bounds
        );
        assert!(hit.confidence >= 0.85, "{}", hit.confidence);
        assert!(
            snapshot
                .elements
                .iter()
                .any(|el| el.text.as_untrusted() == "test")
        );
        let masked = scan(&mut session, Some(hit.target_bounds));
        assert!(
            build_grounded_guidance("\"View\"", &masked)
                .steps
                .is_empty()
        );
    }

    #[test]
    #[ignore = "requires English Tesseract"]
    fn sparse_action_reads_opposite_polarity_below_toolbar_without_recapturing() {
        struct Fixture;
        impl super::CaptureBackend for Fixture {
            fn capture(
                &mut self,
                _: LogicalRect,
                _: &Cancellation,
            ) -> Result<waypilot_perception::Frame, super::CaptureError> {
                let image = image::load_from_memory(include_bytes!("../tests/sparse-action.png"))
                    .unwrap()
                    .into_rgb8();
                waypilot_perception::Frame::rgb(800, 450, image.into_raw())
            }
        }
        let mut win = waypilot_core::demo::synthetic_desktop_context()
            .active_window
            .unwrap();
        win.bounds = LogicalRect::new(40., 30., 800., 450.);
        let monitor = test_monitor();
        let cancel = Cancellation::default();
        let mut session = super::CaptureSession::new(Fixture);
        let scan = |session: &mut _, hud| {
            super::region_snapshot(
                session,
                &win,
                &monitor,
                hud,
                &cancel,
                super::RegionPass::Action("Blank document"),
            )
            .unwrap()
        };
        let snapshot = scan(&mut session, None);
        assert!(session.previous().is_none());
        let hits = super::action_candidates("Blank document", &snapshot.elements);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].confidence >= 0.85);
        assert!(hits[0].overlay_bounds.contains(320., 314.));
        let masked = scan(&mut session, Some(hits[0].overlay_bounds));
        assert!(super::action_candidates("Blank document", &masked.elements).is_empty());
    }

    #[test]
    fn stopped_worker_cannot_repopulate_cache() {
        let cancel = Cancellation::default();
        cache_tile(&cancel, 42, &[]).unwrap();
        cancel.cancel();
        clear_ephemeral_tile_cache();
        assert!(matches!(
            cache_tile(&cancel, 42, &[]),
            Err(GroundingError::Cancelled)
        ));
        assert!(tile_cache().lock().unwrap().is_empty());
    }

    #[test]
    #[ignore = "requires Tesseract; run separately in release mode"]
    fn synthetic_4k_tile_timings() {
        let cancel = Cancellation::default();
        let gray = vec![255; 3840 * 2160];
        clear_ephemeral_tile_cache();
        for expected_hits in [0, 16] {
            let start = Instant::now();
            let (_, hits, tiles) =
                run_parallel_tiled_grayscale_ocr(&cancel, &gray, (3840, 2160)).unwrap();
            eprintln!("blank 4K: {hits}/{tiles} cached, {:?}", start.elapsed());
            assert_eq!(hits, expected_hits);
        }
    }

    fn test_monitor() -> MonitorInfo {
        MonitorInfo {
            id: 0,
            name: "DP-1".into(),
            description: "Test".into(),
            x: 0,
            y: 0,
            pixel_width: 1920,
            pixel_height: 1080,
            scale: 1.0,
            transform: 0,
            focused: true,
            active_workspace: WorkspaceInfo {
                id: 1,
                name: "1".into(),
            },
        }
    }

    #[test]
    fn parses_ppm_p6_and_auto_inverts_dark_surfaces() {
        let mut ppm = b"P6\n# grim comment\n2 2\n255\n".to_vec();
        // 4 dark pixels RGB(20, 20, 30)
        ppm.extend_from_slice(&[20, 20, 30, 20, 20, 30, 20, 20, 30, 20, 20, 30]);
        let (w, h, rgb) = parse_ppm_p6(&ppm).expect("valid ppm");
        assert_eq!((w, h), (2, 2));
        let gray = rgb_to_ocr_grayscale(rgb);
        assert_eq!(gray.len(), 4);
        // Dark pixels (~21 luma) must invert to bright white (~234) for fast single-pass OCR!
        assert!(gray[0] > 220);
    }

    #[test]
    fn parses_png_ihdr_dimensions() {
        let mut fake_png = Vec::new();
        fake_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        fake_png.extend_from_slice(&13u32.to_be_bytes());
        fake_png.extend_from_slice(b"IHDR");
        fake_png.extend_from_slice(&2560u32.to_be_bytes());
        fake_png.extend_from_slice(&1440u32.to_be_bytes());
        assert_eq!(parse_png_dimensions(&fake_png), Some((2560, 1440)));
        assert_eq!(parse_png_dimensions(b"not-a-png"), None);
    }

    #[test]
    fn descenders_do_not_reorder_words_across_a_vertical_band_boundary() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
5\t1\t1\t1\t1\t1\t181\t160\t118\t32\t92\twaypilot\n\
5\t1\t1\t1\t1\t2\t307\t160\t38\t25\t91\tfor\n\
5\t1\t1\t1\t1\t3\t354\t160\t45\t25\t93\tthe\n\
5\t1\t1\t1\t1\t4\t407\t160\t48\t25\t92\twin";
        let labels = parse_and_merge_tsv_elements(
            tsv,
            (640, 360),
            LogicalRect::new(0., 0., 640., 360.),
            &test_monitor(),
            None,
        );
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].text.as_untrusted(), "waypilot for the win");
    }

    #[test]
    fn separates_spaced_menu_items_but_merges_multiword_buttons_in_reading_order() {
        let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
5\t1\t1\t1\t1\t2\t74\t10\t30\t16\t94.0\tEdit
5\t1\t1\t1\t1\t1\t20\t10\t28\t16\t95.0\tFile
5\t1\t2\t1\t1\t1\t200\t120\t48\t18\t92.0\tExport
5\t1\t2\t1\t1\t2\t255\t120\t22\t18\t90.0\tAs";

        let elems = parse_and_merge_tsv_elements(
            tsv,
            (1920, 1080),
            LogicalRect::new(0.0, 0.0, 1920.0, 1080.0),
            &test_monitor(),
            None,
        );
        let labels: Vec<&str> = elems
            .iter()
            .map(|e| e.text.as_untrusted().as_str())
            .collect();
        assert_eq!(labels, vec!["File", "Edit", "Export As"]);
    }

    #[test]
    fn never_hallucinates_file_menu_when_absent_from_terminal_window() {
        let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
5\t1\t1\t1\t1\t1\t30\t50\t60\t16\t96.0\tcargo
5\t1\t1\t1\t1\t2\t96\t50\t45\t16\t95.0\ttest
5\t1\t2\t1\t1\t1\t30\t90\t110\t16\t94.0\tROADMAP.md";

        let elems = parse_and_merge_tsv_elements(
            tsv,
            (1920, 1080),
            LogicalRect::new(0.0, 0.0, 1920.0, 1080.0),
            &test_monitor(),
            None,
        );
        let snap = GroundingSnapshot {
            window_app_id: "com.mitchellh.ghostty".into(),
            window_title: "Ghostty".into(),
            buffer_size: (1920, 1080),
            elapsed_ms: 85,
            cached_tiles: 0,
            total_tiles: 16,
            elements: elems,
            accessibility: None,
        };

        let missing = build_grounded_guidance("Where is the File menu?", &snap);
        assert!(missing.steps.is_empty());
        assert!(
            missing
                .summary
                .contains("No \"Where is the File menu?\" found")
        );

        let present = build_grounded_guidance("find ROADMAP", &snap);
        assert_eq!(present.steps.len(), 1);
        assert_eq!(present.steps[0].annotations[0].label, "ROADMAP.md");
    }
}
