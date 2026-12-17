//! A second segmentation pass uses the same local sample, never shared pixels.
use super::*;

pub fn inspect_action_region(
    window: &WindowInfo,
    monitor: &MonitorInfo,
    hud: Option<LogicalRect>,
    label: &str,
    cancel: &Cancellation,
) -> Result<GroundingSnapshot, GroundingError> {
    if !waypilot_core::policy::SensitiveShield::default()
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
        RegionPass::Action(label),
    )
}

pub(super) fn sparse_words(
    gray: &[u8],
    w: u32,
    h: u32,
    cancel: &Cancellation,
) -> Result<Vec<RawTsvWord>, GroundingError> {
    cancel.check()?;
    let key = fnv1a_hash_tile(w | (1 << 28), h, gray);
    if let Some(words) = tile_cache().lock().ok().and_then(|m| m.get(&key).cloned()) {
        return Ok(words);
    }
    let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
    pgm.extend_from_slice(gray);
    let tsv = run_single_tesseract_tsv(&pgm, "11", cancel)?;
    let words = parse_raw_tsv_words(
        &tsv,
        0,
        0.,
        0.,
        (w.into(), h.into()),
        (false, false, false, false),
    );
    cache_tile(cancel, key, &words)?;
    Ok(words)
}
