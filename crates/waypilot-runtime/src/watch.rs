//! Local change detection against the last successful provider observation.
use super::{Cancellation, GroundingError, Runtime, RuntimeError, SessionPhase};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use waypilot_perception::pipewire::{LumaGrid as Grid, WindowSample};

// Require a settled changed region, not a completely static screen. Small menus
// can occupy less than 1% of the image while unrelated content keeps animating.
const MIN_CELLS: usize = 12;
fn settled(base: &Grid, last: &Grid, now: &Grid) -> bool {
    if last.size != now.size {
        return false;
    }
    if base.size != now.size {
        return true;
    }
    base.samples
        .iter()
        .zip(&last.samples)
        .zip(&now.samples)
        .filter(|((a, b), c)| a.abs_diff(**c) > 10 && a.abs_diff(**b) > 10 && b.abs_diff(**c) <= 8)
        .take(MIN_CELLS)
        .count()
        == MIN_CELLS
}

/// Allow an in-flight compositor update to arrive. The final check uses the
/// actual decoded sample: a menu can close between the poll and the frame pull.
pub(super) fn wait_for_change(
    sample: &WindowSample,
    base: &Grid,
    cancel: &Cancellation,
) -> Result<Grid, RuntimeError> {
    let mut previous = sample.luma_grid().map_err(GroundingError::from)?;
    for _ in 0..16 {
        for _ in 0..6 {
            cancel.check()?;
            thread::sleep(Duration::from_millis(20));
        }
        let now = sample.luma_grid().map_err(GroundingError::from)?;
        if settled(base, &previous, &now) {
            return Ok(now);
        }
        previous = now;
    }
    Err(RuntimeError::Unchanged)
}

pub(super) fn verify(base: &Grid, candidate: &Grid, decoded: &Grid) -> Result<(), RuntimeError> {
    if settled(base, candidate, decoded) {
        Ok(())
    } else {
        Err(RuntimeError::Unchanged)
    }
}

pub(super) struct Watch {
    _stop: mpsc::Sender<()>,
    changed: mpsc::Receiver<()>,
}
impl Runtime {
    pub fn watching(&self) -> bool {
        self.watch.is_some()
    }
    pub fn stop_watching(&mut self) {
        self.watch = None;
    }
    pub fn watch_once(&mut self, sample: WindowSample) {
        if self.navigation.is_some()
            || self.walk.is_none()
            || self.state.phase != SessionPhase::Guiding
            || self.watching()
        {
            return;
        }
        let Some(base) = self.baseline.clone() else {
            return;
        };
        let (stop, rx) = mpsc::channel();
        let (tx, changed) = mpsc::channel();
        self.watch = Some(Watch {
            _stop: stop,
            changed,
        });
        thread::spawn(move || {
            let start = Instant::now();
            let mut previous = None;
            while start.elapsed() < Duration::from_secs(60) {
                let Ok(grid) = sample.luma_grid() else {
                    return;
                };
                if previous
                    .as_ref()
                    .is_some_and(|last| settled(&base, last, &grid))
                {
                    let _ = tx.send(());
                    return;
                }
                previous = Some(grid);
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(350)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    return;
                }
            }
        });
    }
    /// Some(true) is a one-shot hint to recheck, never confirmation of success.
    pub fn poll_watch(&mut self) -> Option<bool> {
        let changed = match self.watch.as_ref()?.changed.try_recv() {
            Ok(()) => true,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => false,
        };
        self.stop_watching();
        Some(changed && self.state.phase == SessionPhase::Guiding && self.walk.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grid(value: u8) -> Grid {
        Grid {
            size: (96, 54),
            samples: [value; Grid::LEN],
        }
    }
    #[test]
    fn ignores_carets_noise_and_transient_changes() {
        let mut caret = grid(0);
        caret.samples[..8].fill(255);
        assert!(!settled(&grid(0), &caret, &caret));
        for (last, now) in [(10, 10), (0, 255), (255, 0), (255, 100)] {
            assert!(!settled(&grid(0), &grid(last), &grid(now)));
        }
        assert!(settled(&grid(0), &grid(100), &grid(102)));
    }
    #[test]
    fn small_menu_visible_before_arming_still_triggers_despite_unrelated_animation() {
        let mut menu = grid(0);
        menu.samples[50..74].fill(18);
        let mut next = grid(0);
        next.samples[50..74].fill(18);
        next.samples[200..222].fill(255);
        assert!(settled(&grid(0), &menu, &next));
    }
    #[test]
    fn menu_closing_before_decode_cannot_replay_the_old_frame() {
        assert!(matches!(
            verify(&grid(0), &grid(255), &grid(0)),
            Err(RuntimeError::Unchanged)
        ));
        assert!(matches!(
            verify(&grid(0), &grid(0), &grid(0)),
            Err(RuntimeError::Unchanged)
        ));
        assert!(verify(&grid(0), &grid(255), &grid(255)).is_ok());
    }
    #[test]
    fn pause_stop_and_navigation_discard_queued_hints() {
        for action in [Runtime::pause, Runtime::next_step, Runtime::prev_step] {
            let mut rt = Runtime::default();
            let (tx, changed) = mpsc::channel();
            rt.watch = Some(Watch {
                _stop: mpsc::channel().0,
                changed,
            });
            tx.send(()).unwrap();
            action(&mut rt);
            assert_eq!(rt.poll_watch(), None);
        }
    }
}
