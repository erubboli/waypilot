use super::{Cancellation, CaptureBackend, CaptureError, Frame, LogicalRect};
use std::process::Command;

/// On-demand composited region, not an isolated window stream.
pub struct GrimRegion;

impl CaptureBackend for GrimRegion {
    fn capture(
        &mut self,
        bounds: LogicalRect,
        cancel: &Cancellation,
    ) -> Result<Frame, CaptureError> {
        Frame::ppm(capture_ppm(bounds, cancel)?)
    }
}

pub fn capture_window_ppm_ephemeral(bounds: LogicalRect) -> Result<Vec<u8>, CaptureError> {
    capture_ppm(bounds, &Cancellation::default())
}

fn capture_ppm(bounds: LogicalRect, cancel: &Cancellation) -> Result<Vec<u8>, CaptureError> {
    let [x, y, w, h] = [bounds.x, bounds.y, bounds.width, bounds.height].map(f64::round);
    if w <= 4.
        || h <= 4.
        || ![x, y, w, h]
            .iter()
            .all(|v| (i32::MIN as f64..=i32::MAX as f64).contains(v))
    {
        return Err(CaptureError::InvalidBounds);
    }
    let geometry = format!("{x},{y} {w}x{h}");
    let output = cancel.run(
        Command::new("grim").args(["-t", "ppm", "-g", &geometry, "-"]),
        None,
    )?;
    if !output.status.success() {
        return Err(CaptureError::Failed(format!(
            "grim exited with {}",
            output.status
        )));
    }
    Ok(output.stdout)
}
