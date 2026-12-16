//! One-shot visual change hint. No OCR, provider request or progress claim here.
use super::{Runtime, SessionPhase};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use waypilot_perception::pipewire::{LumaGrid as Grid, WindowSample};

fn difference(first: &Grid, other: &Grid) -> usize {
    if first.size != other.size {
        return Grid::LEN;
    }
    first
        .samples
        .iter()
        .zip(&other.samples)
        .filter(|(a, b)| a.abs_diff(**b) > 24)
        .count()
}

#[derive(Default)]
struct Detector {
    baseline: Option<Grid>,
    previous: Option<Grid>,
}
impl Detector {
    fn observe(&mut self, grid: Grid) -> bool {
        let Some(start) = &self.baseline else {
            self.baseline = Some(grid);
            return false;
        };
        // Ignore a blinking caret and require two consecutive settled observations.
        if difference(start, &grid) < Grid::LEN / 100 {
            self.previous = None;
            return false;
        }
        let stable = self
            .previous
            .as_ref()
            .is_some_and(|last| difference(last, &grid) <= Grid::LEN / 1000);
        self.previous = Some(grid);
        stable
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
        if self.walk.is_none() || self.state.phase != SessionPhase::Guiding || self.watching() {
            return;
        }
        let (stop, rx) = mpsc::channel();
        let (tx, changed) = mpsc::channel();
        self.watch = Some(Watch {
            _stop: stop,
            changed,
        });
        thread::spawn(move || {
            let start = Instant::now();
            let mut detector = Detector::default();
            while start.elapsed() < Duration::from_secs(60) {
                let Ok(grid) = sample.luma_grid() else {
                    return;
                };
                if detector.observe(grid) {
                    let _ = tx.send(());
                    return;
                }
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(600)),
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
        let mut detector = Detector::default();
        assert!(!detector.observe(grid(0)));
        let mut caret = grid(0);
        caret.samples[..8].fill(255);
        assert!(!detector.observe(caret));
        for value in [10, 255, 0, 255, 100, 0, 100] {
            assert!(!detector.observe(grid(value)));
        }
        assert!(detector.observe(grid(102)));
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
