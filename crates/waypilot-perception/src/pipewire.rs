//! Consume only the portal-provided remote and node. Keep the newest sample;
//! map and convert its pixels only when the user requests inspection.
use crate::Frame;
use futures_channel::oneshot;
use gstreamer::{self as gst, prelude::*};
use gstreamer_app::AppSink;
use gstreamer_video::{VideoCropMeta, VideoFormat, VideoInfo, VideoMeta};
use std::{
    os::fd::{AsRawFd, OwnedFd},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum StreamError {
    #[error("Install gst-plugin-pipewire and gst-plugins-base to share a window.")]
    MissingPlugin,
    #[error("Window stream disconnected. Share the window again.")]
    Disconnected,
    #[error("No frame yet. Try again when the shared window is ready.")]
    Waiting,
    #[error("The shared window closed or stopped sending frames. Sharing ended.")]
    SourceLost,
    #[error("No readable frame arrived from the shared window.")]
    Timeout,
    #[error("The shared window returned an unsupported video buffer.")]
    InvalidFrame,
}

#[derive(Clone, Copy)]
struct Layout {
    size: (u32, u32),
    offset: usize,
    stride: i32,
    crop: (u32, u32, u32, u32),
    bgr: bool,
}

/// A bounded local change signal, not a capture history. Never sent to a provider.
pub struct LumaGrid {
    pub size: (u32, u32),
    pub samples: [u8; Self::LEN],
}
impl LumaGrid {
    const COLS: usize = 96;
    const ROWS: usize = 54;
    pub const LEN: usize = Self::COLS * Self::ROWS;
}

impl Layout {
    fn validate(self, data: &[u8]) -> Result<usize, StreamError> {
        use StreamError::InvalidFrame;
        let (x, y, w, h) = self.crop;
        if w == 0
            || h == 0
            || x.checked_add(w).is_none_or(|v| v > self.size.0)
            || y.checked_add(h).is_none_or(|v| v > self.size.1)
            || self.stride.unsigned_abs() / 4 < self.size.0
        {
            return Err(InvalidFrame);
        }
        let len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|v| v.checked_mul(4))
            .ok_or(InvalidFrame)?;
        if len > data.len() {
            return Err(InvalidFrame);
        }
        Ok(len)
    }

    fn row(self, data: &[u8], row: u32) -> Result<&[u8], StreamError> {
        use StreamError::InvalidFrame;
        let (x, _, w, _) = self.crop;
        let delta = (row as isize)
            .checked_mul(self.stride as isize)
            .ok_or(InvalidFrame)?;
        let start = self
            .offset
            .checked_add_signed(delta)
            .and_then(|v| v.checked_add(x as usize * 4))
            .ok_or(InvalidFrame)?;
        data.get(start..)
            .and_then(|r| r.get(..w as usize * 4))
            .ok_or(InvalidFrame)
    }

    fn grid(self, data: &[u8]) -> Result<LumaGrid, StreamError> {
        self.validate(data)?;
        let (_, y, w, h) = self.crop;
        let mut samples = [0; LumaGrid::LEN];
        for (i, row) in samples
            .as_chunks_mut::<{ LumaGrid::COLS }>()
            .0
            .iter_mut()
            .enumerate()
        {
            let offset = (2 * i + 1) * h as usize / (2 * LumaGrid::ROWS);
            let line = self.row(data, y + offset as u32)?;
            for (j, sample) in row.iter_mut().enumerate() {
                let x = (2 * j + 1) * w as usize / (2 * LumaGrid::COLS);
                let [a, g, b, _] = line.as_chunks::<4>().0[x];
                *sample = ((u16::from(a) + 2 * u16::from(g) + u16::from(b)) / 4) as u8;
            }
        }
        Ok(LumaGrid {
            size: (w, h),
            samples,
        })
    }

    fn unpack(self, data: &[u8]) -> Result<Frame, StreamError> {
        use StreamError::InvalidFrame;
        let len = self.validate(data)?;
        let (_, y, w, h) = self.crop;
        let mut rgb = Vec::with_capacity(len / 4 * 3);
        for row in y..y + h {
            let bytes = self.row(data, row)?;
            for &[a, g, b, _] in bytes.as_chunks::<4>().0 {
                if self.bgr {
                    rgb.extend_from_slice(&[b, g, a]);
                } else {
                    rgb.extend_from_slice(&[a, g, b]);
                }
            }
        }
        Frame::rgb(w, h, rgb).map_err(|_| InvalidFrame)
    }
}

/// An inspection ticket, not a queued frame. Pull on the worker so waiting
/// requests cannot keep old buffers alive or decode after revocation.
pub struct WindowSample(Shared);

impl WindowSample {
    pub fn decode(self) -> Result<Frame, StreamError> {
        self.read_latest(Layout::unpack).map(|(frame, _)| frame)
    }

    /// Bind the change baseline to the same buffer used for inference, even if
    /// another PipeWire frame arrives during decoding.
    pub fn observation(self) -> Result<(Frame, LumaGrid, FrameStamp), StreamError> {
        let ((frame, grid), stamp) =
            self.read_latest(|layout, data| Ok((layout.unpack(data)?, layout.grid(data)?)))?;
        Ok((frame, grid, stamp))
    }

    /// Sample directly from the mapped buffer without allocating a full RGB frame.
    pub fn luma_grid(&self) -> Result<LumaGrid, StreamError> {
        self.read_latest(Layout::grid).map(|(grid, _)| grid)
    }

    fn read_latest<T>(
        &self,
        read: impl FnOnce(Layout, &[u8]) -> Result<T, StreamError>,
    ) -> Result<(T, FrameStamp), StreamError> {
        let (sample, stamp) = match &*self.0.lock().map_err(|_| StreamError::Disconnected)? {
            Slot::Latest(sample, number, at) => (
                sample.clone(),
                FrameStamp {
                    number: *number,
                    age: at.elapsed(),
                },
            ),
            _ => return Err(StreamError::Disconnected),
        };
        let frame = Self::decode_sample(&sample, read)?;
        if !matches!(
            *self.0.lock().map_err(|_| StreamError::Disconnected)?,
            Slot::Latest(..)
        ) {
            return Err(StreamError::Disconnected);
        }
        Ok((frame, stamp))
    }

    fn decode_sample<T>(
        sample: &gst::Sample,
        read: impl FnOnce(Layout, &[u8]) -> Result<T, StreamError>,
    ) -> Result<T, StreamError> {
        use StreamError::InvalidFrame;
        let info =
            VideoInfo::from_caps(sample.caps().ok_or(InvalidFrame)?).map_err(|_| InvalidFrame)?;
        let bgr = match info.format() {
            VideoFormat::Bgrx => true,
            VideoFormat::Rgbx => false,
            _ => return Err(InvalidFrame),
        };
        let buffer = sample.buffer().ok_or(InvalidFrame)?;
        let (offset, stride) = if let Some(meta) = buffer.meta::<VideoMeta>() {
            (
                *meta.offset().first().ok_or(InvalidFrame)?,
                *meta.stride().first().ok_or(InvalidFrame)?,
            )
        } else {
            (info.offset()[0], info.stride()[0])
        };
        let size = (info.width(), info.height());
        let crop = buffer
            .meta::<VideoCropMeta>()
            .map(|m| m.rect())
            .unwrap_or((0, 0, size.0, size.1));
        let mapped = buffer.map_readable().map_err(|_| InvalidFrame)?;
        read(
            Layout {
                size,
                offset,
                stride,
                crop,
                bgr,
            },
            mapped.as_slice(),
        )
    }
}

/// Local delivery order and age at the moment the sample was selected.
#[derive(Clone, Copy, Default)]
pub struct FrameStamp {
    pub number: u64,
    pub age: Duration,
}

enum Slot {
    Waiting,
    Checking(Instant),
    Latest(gst::Sample, u64, Instant),
    Revoked,
}
type Shared = Arc<Mutex<Slot>>;
pub type Finished = oneshot::Receiver<Result<(), StreamError>>;

pub struct WindowStream {
    slot: Shared,
}

impl WindowStream {
    pub fn open(fd: OwnedFd, node: u32) -> (Self, Finished) {
        Self::start(move || {
            if node == u32::MAX {
                return Err(StreamError::Disconnected);
            }
            // The portal gives a node ID, not the object serial expected by target-object.
            let source = gst::ElementFactory::make("pipewiresrc")
                .property("fd", fd.as_raw_fd())
                .property("path", node.to_string())
                .property("client-name", "Waypilot")
                // The latest sample can live across an entire user interaction.
                // Copy on receipt so the producer can reuse its pool buffer.
                .property("use-bufferpool", false)
                .build()
                .map_err(|_| StreamError::MissingPlugin)?;
            Ok((source, Some(fd)))
        })
    }

    fn start(
        source: impl FnOnce() -> Result<(gst::Element, Option<OwnedFd>), StreamError> + Send + 'static,
    ) -> (Self, Finished) {
        let slot = Arc::new(Mutex::new(Slot::Waiting));
        let worker = slot.clone();
        let (tx, finished) = oneshot::channel();
        thread::spawn(move || {
            let result = gst::init()
                .map_err(|_| StreamError::MissingPlugin)
                .and_then(|_| source())
                .and_then(|(src, _remote)| run(src, &worker));
            if let Ok(mut state) = worker.lock() {
                *state = Slot::Revoked;
            }
            let _ = tx.send(result);
        });
        (Self { slot }, finished)
    }

    /// Hyprland does not identify which portal node a closed window owned.
    /// Discard stale pixels immediately, but let a surviving stream prove it
    /// is still producing frames. Ordinary idle periods do not arm this check.
    pub fn verify_source(&self) {
        if let Ok(mut state) = self.slot.lock()
            && !matches!(*state, Slot::Revoked)
        {
            *state = Slot::Checking(Instant::now());
        }
    }

    pub fn snapshot(&self) -> Result<WindowSample, StreamError> {
        match &*self.slot.lock().map_err(|_| StreamError::Disconnected)? {
            Slot::Waiting | Slot::Checking(_) => Err(StreamError::Waiting),
            Slot::Latest(..) => Ok(WindowSample(self.slot.clone())),
            Slot::Revoked => Err(StreamError::Disconnected),
        }
    }

    fn revoke(&self) {
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Slot::Revoked;
        }
    }
}

impl Drop for WindowStream {
    fn drop(&mut self) {
        self.revoke();
    }
}

fn run(source: gst::Element, slot: &Shared) -> Result<(), StreamError> {
    use StreamError::{Disconnected, MissingPlugin};
    let pipeline = gst::Pipeline::new();
    let convert = gst::ElementFactory::make("videoconvert")
        .build()
        .map_err(|_| MissingPlugin)?;
    let caps = gst::Caps::builder("video/x-raw")
        .field("format", gst::List::new(["BGRx", "RGBx"]))
        .build();
    let sink = AppSink::builder()
        .caps(&caps)
        .max_buffers(1)
        .drop(true)
        .sync(false)
        .wait_on_eos(false)
        .enable_last_sample(false)
        .build();
    let elements = [&source, &convert, sink.upcast_ref()];
    pipeline.add_many(elements).map_err(|_| MissingPlugin)?;
    gst::Element::link_many(elements).map_err(|_| MissingPlugin)?;
    let bus = pipeline.bus().ok_or(Disconnected)?;
    if matches!(*slot.lock().map_err(|_| Disconnected)?, Slot::Revoked) {
        return Ok(());
    }
    let result = pipeline
        .set_state(gst::State::Playing)
        .map_err(|_| Disconnected)
        .and_then(|_| pump(&sink, &bus, slot));
    // Release the latest sample before waiting for pipeline teardown.
    if let Ok(mut state) = slot.lock() {
        *state = Slot::Revoked;
    }
    pipeline
        .set_state(gst::State::Null)
        .map_err(|_| Disconnected)?;
    result
}

fn pump(sink: &AppSink, bus: &gst::Bus, slot: &Shared) -> Result<(), StreamError> {
    use StreamError::Disconnected;
    let start = Instant::now();
    let mut number = 0;
    loop {
        if bus
            .pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos])
            .is_some()
        {
            return Err(Disconnected);
        }
        let sample = sink.try_pull_sample(gst::ClockTime::from_mseconds(15));
        let mut state = slot.lock().map_err(|_| Disconnected)?;
        match *state {
            Slot::Revoked => return Ok(()),
            // Drain any in-flight buffer that predates the compositor event.
            Slot::Checking(at) if at.elapsed() < Duration::from_millis(100) => continue,
            Slot::Checking(at) if at.elapsed() >= Duration::from_secs(1) => {
                return Err(StreamError::SourceLost);
            }
            Slot::Waiting if start.elapsed() > Duration::from_secs(10) => {
                return Err(StreamError::Timeout);
            }
            _ => {}
        }
        if let Some(sample) = sample {
            number += 1;
            *state = Slot::Latest(sample, number, Instant::now());
        }
    }
}
