//! Explicit, in-memory capture. Backends are chosen by the caller, never by fallback.
mod frame;
mod grim;
pub mod pipewire;
pub mod portal;
pub use frame::{Frame, parse_ppm_p6};
pub use grim::{GrimRegion, capture_window_ppm_ephemeral};
use waypilot_core::context::LogicalRect;
use waypilot_core::worker::{Cancellation, WorkerError};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("Capture cancelled")]
    Cancelled,
    #[error("Capture session revoked")]
    Revoked,
    #[error("Invalid RGB frame")]
    InvalidFrame,
    #[error("Invalid capture region")]
    InvalidBounds,
    #[error("Region capture failed: {0}")]
    Failed(String),
}

impl From<WorkerError> for CaptureError {
    fn from(error: WorkerError) -> Self {
        match error {
            WorkerError::Cancelled => Self::Cancelled,
            WorkerError::Io(err) => Self::Failed(err.to_string()),
        }
    }
}

pub trait CaptureBackend {
    fn capture(
        &mut self,
        bounds: LogicalRect,
        cancel: &Cancellation,
    ) -> Result<Frame, CaptureError>;
}

/// Retain only the latest sample and its predecessor, with no disk backing.
pub struct CaptureSession<B> {
    backend: Option<B>,
    latest: Option<Frame>,
    previous: Option<Frame>,
}

impl<B: CaptureBackend> CaptureSession<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend: Some(backend),
            latest: None,
            previous: None,
        }
    }

    pub fn sample(
        &mut self,
        bounds: LogicalRect,
        cancel: &Cancellation,
    ) -> Result<&Frame, CaptureError> {
        let backend = self.backend.as_mut().ok_or(CaptureError::Revoked)?;
        cancel.check()?;
        self.previous = None;
        let frame = backend.capture(bounds, cancel)?;
        cancel.check()?;
        self.previous = self.latest.take();
        Ok(self.latest.insert(frame))
    }

    pub fn latest(&self) -> Option<&Frame> {
        self.latest.as_ref()
    }
    pub fn previous(&self) -> Option<&Frame> {
        self.previous.as_ref()
    }
    pub fn revoke(&mut self) {
        self.backend = None;
        self.latest = None;
        self.previous = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_exact_rgb_size_and_preserves_binary_whitespace() {
        assert!(Frame::rgb(0, 1, vec![]).is_err());
        assert!(Frame::rgb(u32::MAX, u32::MAX, vec![]).is_err());
        assert!(Frame::rgb(1, 1, vec![0; 4]).is_err());
        let frame = Frame::ppm(b"P6\n# fixture\n1 1\n255\n\n #".to_vec()).unwrap();
        assert_eq!(frame.pixels(), b"\n #");
        assert_eq!(frame.size(), (1, 1));
        assert!(Frame::ppm(b"P6\n2 1\n255\n123".to_vec()).is_err());
    }

    #[test]
    fn keeps_only_two_recent_frames_and_revokes_permanently() {
        let mut session = CaptureSession::new(MockCapture);
        for i in 1..=3 {
            let frame = session
                .sample(
                    LogicalRect::new(0., 0., i as f64, 1.),
                    &Cancellation::default(),
                )
                .unwrap();
            assert_eq!(frame.size(), (i, 1));
        }
        assert_eq!(session.previous().unwrap().size(), (2, 1));
        session.revoke();
        assert!(session.previous().is_none());
        assert!(session.latest().is_none());
        assert!(matches!(
            session.sample(LogicalRect::new(0., 0., 1., 1.), &Cancellation::default()),
            Err(CaptureError::Revoked)
        ));
    }

    struct MockCapture;
    impl CaptureBackend for MockCapture {
        fn capture(
            &mut self,
            bounds: LogicalRect,
            _: &Cancellation,
        ) -> Result<Frame, CaptureError> {
            Frame::rgb(bounds.width as u32, 1, vec![42; bounds.width as usize * 3])
        }
    }

    #[test]
    fn cancelled_request_never_publishes_a_frame() {
        let mut session = CaptureSession::new(MockCapture);
        let cancel = Cancellation::default();
        cancel.cancel();
        assert!(matches!(
            session.sample(LogicalRect::new(0., 0., 1., 1.), &cancel),
            Err(CaptureError::Cancelled)
        ));
        assert!(session.latest().is_none());
    }
}
