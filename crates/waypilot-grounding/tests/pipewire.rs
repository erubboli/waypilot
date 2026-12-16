//! Exercise the actual PipeWire source without a portal, desktop, or camera.
use std::{
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use waypilot_grounding::{Cancellation, inspect_shared_frame};
use waypilot_perception::pipewire::WindowStream;

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn private(dir: &Path, program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("XDG_RUNTIME_DIR", dir)
        .env("PIPEWIRE_RUNTIME_DIR", dir)
        .env("PIPEWIRE_REMOTE", "pipewire-0");
    cmd
}

fn until<T>(mut probe: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "fixture timed out"
        );
        thread::sleep(Duration::from_millis(30));
    }
}

#[test]
#[ignore = "needs PipeWire tools, GStreamer textoverlay, fonts and English Tesseract"]
fn isolated_pipewire_ocr() {
    exercise_window(Fixture::Text);
}

#[test]
#[ignore = "needs PipeWire tools, GStreamer textoverlay, fonts and English Tesseract"]
fn closed_source_revokes_the_last_frame() {
    exercise_window(Fixture::Close);
}

#[test]
#[ignore = "needs PipeWire tools and GStreamer textoverlay"]
fn shared_observations_advance_on_the_same_portal_ticket() {
    exercise_window(Fixture::Changing);
}

enum Fixture {
    Text,
    Close,
    Changing,
}

fn exercise_window(fixture: Fixture) {
    let close_source = matches!(fixture, Fixture::Close);
    let changing = matches!(fixture, Fixture::Changing);
    let runtime = tempfile::tempdir().unwrap();
    let dir = runtime.path();
    let _daemon = Process(
        private(dir, "pipewire")
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let socket = dir.join("pipewire-0");
    until(|| socket.exists().then_some(()));
    // Center the same phrase on a vertical OCR tile seam in the wider fixture.
    let width = if close_source { 640 } else { 1024 };
    let caps = format!("video/x-raw,format=BGRx,width={width},height=360,framerate=5/1");
    let source = Process(
        private(dir, "gst-launch-1.0")
            .args([
                "-q",
                "videotestsrc",
                if changing {
                    "pattern=blink"
                } else {
                    "pattern=white"
                },
                "is-live=true",
                "!",
                &caps,
                "!",
                "textoverlay",
                "text=waypilot for the win",
                "font-desc=Liberation Sans 24",
                "auto-resize=false",
                "color=0xff000000",
                "halignment=center",
                "valignment=center",
                "!",
                "pipewiresink",
                "mode=provide",
                "stream-properties=props,node.name=waypilot-fixture",
            ])
            .spawn()
            .unwrap(),
    );
    let node = until(|| {
        let dump = private(dir, "pw-dump").output().unwrap();
        let objects: Vec<serde_json::Value> = serde_json::from_slice(&dump.stdout).unwrap();
        objects
            .iter()
            .find(|o| o["info"]["props"]["node.name"] == "waypilot-fixture")?["id"]
            .as_u64()
    });
    let fd = UnixStream::connect(socket).unwrap();
    let (stream, mut finished) = WindowStream::open(fd.into(), node as u32);
    // No session manager runs in the fixture. Link only the private test ports.
    let input = until(|| {
        let ports = private(dir, "pw-link").arg("-iI").output().unwrap();
        String::from_utf8(ports.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .map(str::to_string)
    });
    assert!(
        private(dir, "pw-link")
            .args(["waypilot-fixture:output_1", &input])
            .status()
            .unwrap()
            .success()
    );
    if changing {
        // Keep the ticket across updates, just like a tucked one-shot watcher.
        let ticket = until(|| stream.snapshot().ok());
        let (_, first_grid, first_stamp) = stream.snapshot().unwrap().observation().unwrap();
        let first = first_grid.samples[0];
        until(|| (ticket.luma_grid().unwrap().samples[0].abs_diff(first) > 200).then_some(()));
        let (frame, grid, stamp) = ticket.observation().unwrap();
        assert!(stamp.number > first_stamp.number);
        assert_eq!(frame.size(), grid.size);
        assert!(frame.pixels()[0].abs_diff(grid.samples[0]) < 5);
        drop(stream);
        until(|| finished.try_recv().unwrap()).unwrap();
        return;
    }
    for warm in [false, true] {
        let frame = until(|| stream.snapshot().ok()).decode().unwrap();
        assert_eq!(frame.size(), (width, 360));
        let plan = inspect_shared_frame(
            frame,
            r#"text "waypilot for the win""#,
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(plan.steps.len(), 1, "{}", plan.summary);
        assert!(plan.summary.contains("1 exact match"));
        assert!(
            plan.steps[0]
                .instruction
                .to_lowercase()
                .contains("waypilot for the win")
        );
        assert!(plan.steps[0].annotations.is_empty());
        if warm {
            assert!(
                plan.summary.contains(if close_source {
                    "1/1 tiles cached"
                } else {
                    "2/2 tiles cached"
                }),
                "{}",
                plan.summary
            );
        }
    }
    if close_source {
        let queued = stream.snapshot().unwrap();
        drop(source);
        // Simulate Hyprland's closewindow event, without relying on portal Closed or EOS.
        stream.verify_source();
        assert!(stream.snapshot().is_err());
        assert!(until(|| finished.try_recv().unwrap()).is_err());
        assert!(stream.snapshot().is_err());
        assert!(queued.decode().is_err());
    } else {
        // Closing another window must not terminate a healthy source.
        stream.verify_source();
        assert!(stream.snapshot().is_err());
        let fresh = until(|| stream.snapshot().ok()).decode().unwrap();
        assert_eq!(fresh.size(), (width, 360));
        drop(stream);
        until(|| finished.try_recv().unwrap()).unwrap();
    }
    until(|| {
        private(dir, "pw-link")
            .arg("-i")
            .output()
            .unwrap()
            .stdout
            .is_empty()
            .then_some(())
    });
}
