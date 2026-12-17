//! Headless session orchestration shared by desktop frontends.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::Duration;
use waypilot_core::annotations::GuidancePlan;
use waypilot_core::context::{LogicalRect, MonitorInfo, WindowInfo};
use waypilot_core::diagnostics::{Code, Event, emit};
use waypilot_core::policy::ShieldVerdict;
use waypilot_core::session::{SessionCoordinator, SessionPhase};
use waypilot_grounding::{
    Cancellation, GroundingError, build_grounded_guidance, clear_ephemeral_tile_cache,
    inspect_live_cancellable, inspect_png_cancellable,
};
use waypilot_perception::pipewire::{FrameStamp, LumaGrid};

#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Pointer(#[from] waypilot_hyprland::pointer::Error),
    #[error(transparent)]
    Grounding(#[from] GroundingError),
    #[error(transparent)]
    Inference(#[from] waypilot_providers::ProviderError),
    #[error(
        "No visible change in the shared window. Nothing sent. If a dialog opened separately, share that window. Use I’m stuck to retry the same view."
    )]
    Unchanged,
    #[error("{0}")]
    UnsupportedTask(&'static str),
    #[error("Inspection worker exited")]
    WorkerExited,
}

impl From<waypilot_core::worker::WorkerError> for RuntimeError {
    fn from(err: waypilot_core::worker::WorkerError) -> Self {
        Self::Grounding(err.into())
    }
}

pub mod agent;
mod automation;
use automation::Automation;
pub use automation::Mode;
mod intent;
pub use intent::LocalRequest;
mod lookup;
mod pointer;
pub use pointer::{Gesture, PointerReview};
mod walkthrough;
mod watch;
pub use lookup::LocalLookup;
pub use walkthrough::Prompt;
pub use waypilot_grounding::accessibility::{controls, menus};
pub use waypilot_providers::Feedback;
pub use waypilot_providers::Request;

type Completion = Result<GuidancePlan, RuntimeError>;

struct PreviewInfo {
    click_label: Option<String>,
    caption: String,
    similar: bool,
}
impl PreviewInfo {
    fn new(stamp: FrameStamp, similar: bool) -> Self {
        let mut caption = format!(
            "Frame #{} · received {:.1}s before capture.",
            stamp.number,
            stamp.age.as_secs_f32()
        );
        if similar {
            caption.push_str(" Looks similar to the previous view. Check before sending, or retake. A separate dialog may need its own share.");
        } else {
            caption.push_str(" Review before sending. Preview expires in 60 seconds.");
        }
        Self {
            click_label: None,
            caption,
            similar,
        }
    }
}

struct Preview {
    info: PreviewInfo,
    png: Vec<u8>,
    approve: mpsc::Sender<Option<std::time::Instant>>,
}

fn await_consent(
    tx: mpsc::Sender<Preview>,
    png: &[u8],
    info: PreviewInfo,
) -> Result<Option<std::time::Instant>, RuntimeError> {
    let (approve, rx) = mpsc::channel();
    let cancelled = waypilot_providers::ProviderError::Cancelled;
    tx.send(Preview {
        info,
        png: png.to_vec(),
        approve,
    })
    .map_err(|_| cancelled)?;
    rx.recv_timeout(std::time::Duration::from_secs(60))
        .map_err(|_| waypilot_providers::ProviderError::Consent.into())
}

struct Pending {
    generation: u64,
    pointer: bool,
    progress: Option<mpsc::Receiver<String>>,
    cancel: Cancellation,
    result: mpsc::Receiver<Completion>,
    model: Option<String>,
    preview: Option<mpsc::Receiver<Preview>>,
    approval: Option<mpsc::Sender<Option<std::time::Instant>>>,
    observed: Option<mpsc::Receiver<LumaGrid>>,
    preview_info: Option<PreviewInfo>,
    retaking: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub struct Runtime {
    state: SessionCoordinator,
    pending: Option<Pending>,
    live_target: Option<LiveTarget>,
    walk: Option<walkthrough::Walkthrough>,
    watch: Option<watch::Watch>,
    automation: Option<Automation>,
    navigation: Option<Cancellation>,
    visual_attempt: Option<u64>,
    baseline: Option<Arc<LumaGrid>>,
}

struct LiveTarget {
    ribbon: Arc<std::sync::OnceLock<pointer::ribbon::Ribbon>>,
    pointer_scope: Option<(WindowInfo, MonitorInfo)>,
    started: std::time::Instant,
    address: String,
    pid: Option<i32>,
    app_id: String,
    query: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resume {
    Restored,
    Rescan(String),
    Unavailable,
}

impl Runtime {
    pub fn begin_navigation(&mut self, cancel: Cancellation) -> bool {
        if cancel.check().is_err()
            || self.mode() != Mode::Manual
            || self.watching()
            || self.state.phase != SessionPhase::Guiding
            || self.walk.is_none()
            || self.state.mode != waypilot_core::session::OperatingMode::GuidanceOnly
        {
            return false;
        }
        self.navigation = Some(cancel);
        self.state.mode = waypilot_core::session::OperatingMode::SupervisedInteraction;
        true
    }
    pub fn end_navigation(&mut self) {
        if let Some(token) = self.navigation.take() {
            token.cancel();
            self.state.mode = waypilot_core::session::OperatingMode::GuidanceOnly;
        }
    }

    pub fn pause(&mut self) -> bool {
        if self.pointer_pending() {
            self.clear_annotations();
            return true;
        }
        self.end_navigation();
        self.end_mode();
        self.state.pause()
    }

    /// A desktop change must never restore stale live coordinates. In-flight
    /// scans are cancelled; completed walkthroughs wait for manual rescan.
    pub fn invalidate_desktop(&mut self) {
        if self.live_target.is_some() {
            if self.pending.is_some() {
                self.clear_annotations();
            } else {
                self.pause();
            }
        }
    }

    /// Live plans need fresh bounds, output pinning and HUD exclusion on resume.
    pub fn resume(&mut self, selected: Option<&WindowInfo>) -> Resume {
        if self.state.phase != SessionPhase::Paused {
            return Resume::Unavailable;
        }
        match (&self.live_target, selected) {
            (Some(target), Some(window))
                if window.address == target.address
                    && window.pid == target.pid
                    && window.app_id == target.app_id =>
            {
                let query = target.query.clone();
                self.clear_annotations();
                Resume::Rescan(query)
            }
            (None, _) if self.state.resume() => Resume::Restored,
            _ => Resume::Unavailable,
        }
    }

    pub fn state(&self) -> &SessionCoordinator {
        &self.state
    }

    pub fn set_screenshot(&mut self, path: Option<String>) {
        self.clear_annotations();
        self.state.loaded_screenshot_path = path;
    }

    pub fn prev_step(&mut self) -> bool {
        self.end_navigation();
        self.end_mode();
        self.state.prev_step()
    }
    pub fn next_step(&mut self) -> bool {
        self.end_navigation();
        self.end_mode();
        self.state.next_step()
    }

    fn discard_work(&mut self) {
        self.end_navigation();
        self.state.mode = waypilot_core::session::OperatingMode::GuidanceOnly;
        self.automation = None;
        self.stop_watching();
        self.walk = None;
        self.baseline = None;
        self.pending = None;
        self.live_target = None;
    }

    pub fn clear_annotations(&mut self) {
        self.discard_work();
        self.state.clear_annotations();
    }

    pub fn apply_shield(&mut self, verdict: ShieldVerdict) {
        if !verdict.is_allowed() && !matches!(self.state.phase, SessionPhase::ShieldPaused { .. }) {
            self.discard_work();
            clear_ephemeral_tile_cache();
        }
        self.state.apply_shield(verdict);
    }

    pub fn sharing_started(&mut self) {
        if !matches!(self.state.phase, SessionPhase::ShieldPaused { .. }) {
            self.clear_annotations();
            self.state.start_sharing();
        }
    }

    pub fn inspect_shared(
        &mut self,
        query: String,
        sample: waypilot_perception::pipewire::WindowSample,
    ) {
        self.start(move |cancel| {
            cancel.check()?;
            let frame = sample.decode().map_err(GroundingError::from)?;
            Ok(waypilot_grounding::inspect_shared_frame(
                frame, &query, cancel,
            )?)
        });
    }

    pub fn take_preview(&mut self) -> Option<Vec<u8>> {
        let pending = self.pending.as_mut()?;
        let preview = pending.preview.as_ref()?.try_recv().ok()?;
        pending.preview_info = Some(preview.info);
        pending.approval = Some(preview.approve);
        Some(preview.png)
    }

    pub fn preview_caption(&self) -> Option<&str> {
        Some(&self.pending.as_ref()?.preview_info.as_ref()?.caption)
    }
    pub fn similar_preview(&self) -> bool {
        self.pending
            .as_ref()
            .and_then(|p| p.preview_info.as_ref())
            .is_some_and(|info| info.similar)
    }
    pub fn retaking(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.retaking && p.preview_info.is_none())
    }

    pub fn awaiting_approval(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.approval.is_some())
    }

    pub fn approve_preview(&mut self) {
        if self.mode() == Mode::Continuous {
            return;
        }
        if let Some(tx) = self.pending.as_mut().and_then(|p| p.approval.take()) {
            let _ = tx.send(None);
        }
    }

    pub fn pending_model(&self) -> Option<&str> {
        self.pending.as_ref()?.model.as_deref()
    }

    /// Only a portal-issued inspection ticket can enter the model path. Region
    /// captures, local files and demo fixtures stay in the deterministic path.
    pub fn ask_shared(
        &mut self,
        provider: Request,
        prompt: Prompt,
        sample: waypilot_perception::pipewire::WindowSample,
    ) {
        let retake = matches!(prompt, Prompt::Retake);
        self.start_turn(provider, prompt, move |cancel, base| {
            // Keep only a stream ticket during the countdown. Pull pixels at the end.
            if retake {
                for _ in 0..150 {
                    cancel.check()?;
                    thread::sleep(Duration::from_millis(20));
                }
            }
            let candidate = base
                .map(|grid| watch::wait_for_change(&sample, grid, cancel))
                .transpose()?;
            cancel.check()?;
            let (frame, grid, stamp) = sample.observation().map_err(GroundingError::from)?;
            if let (Some(base), Some(candidate)) = (base, candidate) {
                watch::verify(base, &candidate, &grid)?;
            }
            Ok((frame, grid, stamp))
        });
    }

    fn start_turn(
        &mut self,
        mut provider: Request,
        prompt: Prompt,
        load: impl FnOnce(
            &Cancellation,
            Option<&LumaGrid>,
        )
            -> Result<(waypilot_perception::Frame, LumaGrid, FrameStamp), RuntimeError>
        + Send
        + 'static,
    ) {
        let previous = match prompt {
            Prompt::New(_) => None,
            Prompt::Follow(_) | Prompt::Retake => self.baseline.clone(),
        };
        let retaking = matches!(prompt, Prompt::Retake);
        // A manual cloud preview is local and user-reviewable. Never let a coarse
        // visual threshold prevent it. Automatic and unreviewed requests stay gated.
        let require_change = matches!(prompt, Prompt::Follow(Feedback::Changed))
            || (matches!(prompt, Prompt::Follow(Feedback::Continue))
                && !matches!(provider, Request::Codex(_)));
        let reference = previous.clone();
        let compare = if require_change {
            previous.clone()
        } else {
            None
        };
        let automatic = matches!(prompt, Prompt::Follow(Feedback::Changed));
        let name = provider.label();
        let Some(walk) = self.prepare(prompt, name.clone()) else {
            return;
        };
        let mut lease = self.automation.take().filter(|_| automatic);
        if let Some(run) = &mut lease
            && !run.reserve(std::time::Instant::now())
        {
            return;
        }
        let context = walk.clone();
        let (observed, baseline) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        self.start(move |cancel| {
            cancel.check()?;
            if context.goal.trim().is_empty() || context.goal.chars().count() > 4096 {
                return Err(waypilot_providers::ProviderError::Question.into());
            }
            if require_change && compare.is_none() {
                return Err(RuntimeError::Unchanged);
            }
            let (frame, grid, stamp) = load(cancel, compare.as_deref())?;
            let similar = reference.is_some_and(|base| watch::verify(&base, &grid, &grid).is_err());
            let _ = observed.send(grid);
            let marked = waypilot_grounding::marks::MarkedFrame::observe(&frame, cancel)?;
            drop(frame);
            cancel.check()?;
            if let Request::Codex(gate) = &mut provider {
                emit(Event::Consent {
                    state: Code::Waiting,
                });
                let mut info = PreviewInfo::new(stamp, similar);
                if !automatic && context.history.is_empty() {
                    info.click_label = agent::named_control(
                        &context.goal,
                        marked
                            .elements()
                            .iter()
                            .map(|m| m.label.as_untrusted().as_str()),
                    );
                }
                let deadline = await_consent(tx, marked.png(), info).inspect_err(|_| {
                    emit(Event::Consent {
                        state: Code::Revoked,
                    })
                })?;
                emit(Event::Consent {
                    state: Code::Approved,
                });
                cancel.check()?;
                match deadline {
                    Some(until) => gate.grant_until("codex", until),
                    None => gate.grant_for_session("codex"),
                }
            }
            Ok(waypilot_providers::guide(
                provider,
                &context.goal,
                &context.history,
                &marked,
                cancel,
            )?)
        });
        if let Some(pending) = self.pending.as_mut() {
            self.automation = lease;
            self.baseline = previous;
            pending.retaking = retaking;
            pending.observed = Some(baseline);
            self.walk = Some(walk);
            pending.model = Some(name);
            pending.preview = Some(rx);
        }
    }

    pub fn sharing_ended(&mut self) {
        self.clear_annotations();
        clear_ephemeral_tile_cache();
        self.state.end_sharing();
    }

    pub fn emergency_stop(&mut self) {
        self.discard_work();
        self.state.emergency_stop();
        clear_ephemeral_tile_cache();
    }

    fn begin(&mut self) -> Option<u64> {
        if matches!(self.state.phase, SessionPhase::ShieldPaused { .. }) {
            return None;
        }
        self.clear_annotations();
        Some(self.state.begin_thinking())
    }

    pub fn show_demo(&mut self, plan: GuidancePlan) {
        if let Some(generation) = self.begin() {
            self.state.apply_plan(generation, plan);
        }
    }

    pub fn inspect_png(
        &mut self,
        query: String,
        path: PathBuf,
        bounds: LogicalRect,
        monitor: MonitorInfo,
    ) {
        self.start(move |cancel| {
            let snapshot = inspect_png_cancellable(&path, bounds, &monitor, cancel)?;
            cancel.check()?;
            Ok(build_grounded_guidance(&query, &snapshot))
        });
    }

    pub fn inspect_live(
        &mut self,
        query: String,
        window: WindowInfo,
        monitor: MonitorInfo,
        exclusion: Option<LogicalRect>,
    ) {
        self.inspect_region(query, window, monitor, exclusion, false);
    }

    fn inspect_region(
        &mut self,
        query: String,
        window: WindowInfo,
        monitor: MonitorInfo,
        exclusion: Option<LogicalRect>,
        pointer: bool,
    ) {
        let ribbon = Arc::new(std::sync::OnceLock::new());
        let target = LiveTarget {
            ribbon: ribbon.clone(),
            pointer_scope: pointer.then(|| (window.clone(), monitor.clone())),
            started: std::time::Instant::now(),
            address: window.address.clone(),
            pid: window.pid,
            app_id: window.app_id.clone(),
            query: query.clone(),
        };
        self.start(move |cancel| {
            // Let the compositor remove old reticles before acquiring pixels.
            thread::sleep(Duration::from_millis(35));
            cancel.check()?;
            emit(Event::Window {
                xwayland: window.xwayland,
                width: window.bounds.width.round() as u32,
                height: window.bounds.height.round() as u32,
                scale: monitor.scale,
                pointer,
            });
            let request = LocalRequest::parse(&query);
            let label = if pointer {
                request
                    .label(&window.app_id)
                    .map_err(RuntimeError::UnsupportedTask)?
            } else {
                query.as_str()
            };
            let snapshot = if pointer {
                let snapshot = waypilot_grounding::inspect_region_ocr_cancellable(
                    &window, &monitor, exclusion, cancel,
                )?;
                let lookup = LocalLookup {
                    window,
                    monitor,
                    label: label.into(),
                };
                if let Some(proof) = pointer::ribbon::observe(&lookup, &snapshot) {
                    let _ = ribbon.set(proof);
                }
                snapshot
            } else {
                inspect_live_cancellable(&window, &monitor, exclusion, cancel)?
            };
            cancel.check()?;
            if waypilot_core::diagnostics::enabled() {
                let mut matches = 0;
                let best_confidence = snapshot
                    .elements
                    .iter()
                    .filter(|item| item.text.as_untrusted().eq_ignore_ascii_case(label))
                    .map(|item| {
                        matches += 1;
                        item.confidence
                    })
                    .reduce(f32::max);
                emit(Event::Grounding {
                    matches,
                    best_confidence,
                });
            }
            let mut plan = build_grounded_guidance(label, &snapshot);
            if pointer && let LocalRequest::ZoomTo(percent) = request {
                plan.summary = format!("Wordcraft · zoom to {percent}%");
                // OCR supplies evidence for the review, not instructions for
                // the user to follow. Do not present a match as execution.
                for step in &mut plan.steps {
                    step.instruction = "No clicks sent".into();
                    step.rationale = "Press Review to check the current window again".into();
                }
            }
            Ok(plan)
        });
        if self.pending.is_some() {
            self.live_target = Some(target);
        }
    }

    fn start(&mut self, job: impl FnOnce(&Cancellation) -> Completion + Send + 'static) {
        let Some(generation) = self.begin() else {
            return;
        };
        let (tx, result) = mpsc::sync_channel(1);
        let cancel = Cancellation::default();
        self.pending = Some(Pending {
            generation,
            pointer: false,
            progress: None,
            cancel: cancel.clone(),
            result,
            model: None,
            preview: None,
            approval: None,
            observed: None,
            preview_info: None,
            retaking: false,
        });
        thread::spawn(move || {
            if cancel.check().is_ok() {
                let start = std::time::Instant::now();
                emit(Event::Worker {
                    generation,
                    state: Code::Started,
                    elapsed_ms: 0,
                });
                let result = job(&cancel);
                let state = if cancel.check().is_err() {
                    Code::Cancelled
                } else {
                    match &result {
                        Ok(_) => Code::Ended,
                        Err(RuntimeError::Pointer(_)) => Code::Failed,
                        Err(RuntimeError::Inference(_)) => Code::Inference,
                        Err(RuntimeError::Grounding(_)) => Code::Capture,
                        Err(RuntimeError::Unchanged) => Code::Unchanged,
                        Err(RuntimeError::UnsupportedTask(_)) => Code::Unsupported,
                        Err(RuntimeError::WorkerExited) => Code::Worker,
                    }
                };
                emit(Event::Worker {
                    generation,
                    state,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                });
                let _ = tx.send(result);
            }
        });
    }

    /// Nonblocking: only the current request's receiver can publish a result.
    pub fn poll(&mut self) -> Option<Result<(), RuntimeError>> {
        let pending = self.pending.as_ref()?;
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(RuntimeError::WorkerExited),
        };
        let generation = pending.generation;
        if pending.pointer {
            // Keep the terminal outcome visible on subsequent focus changes,
            // without retaining a resumable target or authorization.
            self.live_target = None;
            self.state.mode = waypilot_core::session::OperatingMode::GuidanceOnly;
        }
        let observed = pending.observed.as_ref().and_then(|rx| rx.try_recv().ok());
        self.pending = None;
        if generation != self.state.generation() || self.state.phase != SessionPhase::Thinking {
            return None;
        }
        Some(match result {
            Ok(plan) => {
                if self.remaining_turns() == 0 {
                    self.automation = None;
                }
                self.baseline = observed.map(Arc::new);
                self.state.apply_plan(generation, plan);
                Ok(())
            }
            Err(err) => {
                self.automation = None;
                if !self.recover(generation) {
                    self.clear_annotations();
                }
                Err(err)
            }
        })
    }
}
