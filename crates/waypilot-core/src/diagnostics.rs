//! Opt-in local diagnostics. Only a submitted HUD question may carry text.
//! Serialization and filesystem I/O run off the input and GTK threads.
mod input;
pub use input::{Hud, Route, hud, submitted};
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Idle,
    Sharing,
    Thinking,
    Guiding,
    Paused,
    ShieldPaused,
    Stopped,
    Allowed,
    Blocked,
    Revoked,
    Ollama,
    Codex,
    Login,
    Consent,
    Offline,
    Missing,
    Unavailable,
    Rejected,
    Invalid,
    Timeout,
    Cancelled,
    Failed,
    Capture,
    Inference,
    Worker,
    Unchanged,
    Unsupported,
    Prepared,
    Approved,
    Expired,
    Interrupted,
    Verified,
    Unverified,
    MissingTarget,
    Ambiguous,
    LowConfidence,
    Malformed,
    Ready,
    Unknown,
    Satisfied,
    Menu,
    Press,
    Check,
    Uncheck,
    Select,
    Fill,
    Scroll,
    Click,
    WheelUp,
    WheelDown,
    Group,
    Zoom,
    View,
    Increase,
    Guidance,
    MotionConfirmed,
    GestureQueued,
    CompositorConfirmed,
    Changed,
    Covered,
    Bar,
    Notifications,
    Identity,
    Focus,
    Cursor,
    CursorUnavailable,
    DesktopEvent,
    TargetTitle,
    BackgroundTitle,
    UnknownTitle,
    LayoutChange,
    VerifySource,
    ContextChanged,
    HudKey,
    ScopeMismatch,
    GuardNotReady,
    Unconfirmed,
    Started,
    Ended,
    Limit,
    NoVision,
    NotLocal,
    Question,
    Workspace,
    NoCodex,
    CodexFailed,
    UnexpectedState,
    NarrowWindow,
    Monitor,
    UnverifiedControl,
    AtGoal,
    AboveGoal,
    MissingReadout,
    Waiting,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Desktop {
        reason: Code,
    },
    Hud {
        control: Hud,
    },
    Question {
        route: Route,
        text: Option<input::Text>,
    },
    Scan {
        entry_nonempty: bool,
    },
    Session {
        state: Code,
    },
    Transition {
        generation: u64,
        from: Code,
        to: Code,
        policy: Option<Code>,
    },
    Window {
        xwayland: bool,
        width: u32,
        height: u32,
        scale: f64,
        pointer: bool,
    },
    Observation {
        width: u32,
        height: u32,
        elements: usize,
        cached: usize,
        elapsed_ms: u64,
    },
    Consent {
        state: Code,
    },
    Inference {
        provider: Code,
        state: Code,
        elapsed_ms: u64,
    },
    Proposal {
        action: Code,
        mark: Option<usize>,
        confidence: f32,
        eligible: bool,
    },
    SparseOcr {
        matches: usize,
    },
    Grounding {
        matches: usize,
        best_confidence: Option<f32>,
    },
    Crop {
        tokens: usize,
        confidence: Option<f32>,
        state: Code,
    },
    Readout {
        candidates: usize,
        confidence: Option<f32>,
        state: Code,
    },
    Review {
        action: Code,
        state: Code,
    },
    Blocker {
        reason: Code,
    },
    Pointer {
        state: Code,
    },
    Action {
        action: Code,
        state: Code,
    },
    Verify {
        step: usize,
        state: Code,
    },
    Task {
        changes: usize,
        attempts: usize,
        state: Code,
    },
    Worker {
        generation: u64,
        state: Code,
        elapsed_ms: u64,
    },
}
#[derive(Serialize, Deserialize)]
struct Record {
    unix_ms: u64,
    since_start_ms: u64,
    dropped: u64,
    #[serde(flatten)]
    event: Event,
}
const MAX: usize = 4096;
const NAME: &str = "last.jsonl";
struct Sink {
    tx: SyncSender<Option<Record>>,
    start: Instant,
    dropped: AtomicU64,
}
static SINK: OnceLock<Sink> = OnceLock::new();
pub fn enabled() -> bool {
    SINK.get().is_some()
}
pub fn emit(event: Event) {
    if let Some(sink) = SINK.get() {
        sink.emit(event);
    }
}
impl Sink {
    fn emit(&self, event: Event) {
        let record = Record {
            unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            since_start_ms: self.start.elapsed().as_millis() as u64,
            dropped: self.dropped.load(Ordering::Relaxed),
            event,
        };
        if self.tx.try_send(Some(record)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
fn directory() -> io::Result<PathBuf> {
    let absolute = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|p| p.join(".local/state")))
        .ok_or(io::ErrorKind::NotFound)?;
    Ok(base.join("waypilot/diagnostics"))
}
fn private(path: &Path, dir: bool) -> io::Result<File> {
    let mut flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    if dir {
        flags |= OFlags::DIRECTORY;
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)?;
    let md = f.metadata()?;
    if md.uid() != rustix::process::geteuid().as_raw()
        || md.mode() & 0o077 != 0
        || (!dir && (!md.is_file() || md.nlink() != 1))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(f)
}
fn writer(dir: &Path) -> io::Result<(Sink, thread::JoinHandle<io::Result<()>>)> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let lock = private(dir, true)?;
    lock.try_lock().map_err(io::Error::from)?;
    let path = dir.join(NAME);
    match private(&path, false) {
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let tmp = dir.join(format!(".new-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    fs::rename(tmp, path)?;
    let (tx, rx) = sync_channel::<Option<Record>>(256);
    let handle = thread::Builder::new()
        .name("diagnostics".into())
        .spawn(move || {
            for (i, mut record) in rx.into_iter().map_while(|r| r).enumerate() {
                if i == MAX {
                    record.event = Event::Session { state: Code::Limit };
                }
                let mut bytes = serde_json::to_vec(&record)?;
                bytes.push(b'\n');
                file.write_all(&bytes)?;
                if i == MAX {
                    break;
                }
            }
            // A concurrent fork can briefly retain the same open file
            // description until exec. Release the writer lock before join.
            lock.unlock()
        })?;
    Ok((
        Sink {
            tx,
            start: Instant::now(),
            dropped: AtomicU64::new(0),
        },
        handle,
    ))
}
/// One GUI invocation owns the log. Only shutdown waits for the writer.
pub struct Session(thread::JoinHandle<io::Result<()>>);
pub fn start() -> io::Result<Session> {
    if enabled() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let (sink, worker) = writer(&directory()?)?;
    SINK.set(sink).map_err(|_| io::ErrorKind::AlreadyExists)?;
    emit(Event::Session {
        state: Code::Started,
    });
    Ok(Session(worker))
}
impl Session {
    pub fn finish(self) -> io::Result<()> {
        emit(Event::Session { state: Code::Ended });
        if let Some(sink) = SINK.get() {
            let _ = sink.tx.send(None);
        }
        self.0.join().map_err(|_| io::ErrorKind::Other)?
    }
}

pub fn show(follow: bool) -> io::Result<()> {
    read_log(&directory()?, follow, &mut io::stdout().lock())
}
fn read_log(dir: &Path, follow: bool, out: &mut impl Write) -> io::Result<()> {
    let path = dir.join(NAME);
    let mut current = None;
    let mut line = Vec::new();
    loop {
        let file = private(dir, true).and_then(|_| private(&path, false));
        match file {
            Ok(file) => {
                let ino = file.metadata()?.ino();
                let (old, reader) = current.get_or_insert_with(|| (ino, BufReader::new(file)));
                if ino != *old {
                    current = None;
                    line.clear();
                    continue;
                }
                loop {
                    use std::io::Read;
                    let n = reader.by_ref().take(2048).read_until(b'\n', &mut line)?;
                    if line.len() > 2048 {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    if n == 0 {
                        break;
                    }
                    if line.last() == Some(&b'\n') {
                        // Re-encode only the permitted schema, never echo raw file contents.
                        let record: Record = serde_json::from_slice(&line)?;
                        serde_json::to_writer(&mut *out, &record)?;
                        out.write_all(b"\n")?;
                        out.flush()?;
                        line.clear();
                    }
                }
            }
            Err(e) if follow && e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        if !follow {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests;
