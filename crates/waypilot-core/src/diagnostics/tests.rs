use super::input::question;
use super::*;

#[test]
fn hud_question_is_bounded_and_redacted_before_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let (sink, worker) = writer(&path).unwrap();
    sink.emit(Event::Hud {
        control: Hud::Enter,
    });
    let goal = "increase zoom to 150% · 東京";
    sink.emit(question(Route::LocalPointer, goal, true));
    for (q, allowed) in [
        ("hidden text", false),
        ("my password is hunter2", true),
        ("paste sk-12345678", true),
        ("api_key=example", true),
        ("a\nb", true),
        ("hello@example.org", true),
    ] {
        sink.emit(question(Route::ChatGptPreview, q, allowed));
    }
    sink.emit(question(Route::Ollama, &"a ".repeat(4096), true));
    drop(sink);
    worker.join().unwrap().unwrap();
    let mut out = vec![];
    read_log(&path, false, &mut out).unwrap();
    let log = String::from_utf8(out).unwrap();
    assert_eq!(log, fs::read_to_string(path.join(NAME)).unwrap());
    let rows: Vec<serde_json::Value> = log
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows[0]["control"], "enter");
    assert_eq!(rows[1]["text"], goal);
    assert!(rows[2..].iter().all(|r| r["text"].is_null()));
}

#[test]
fn timed_action_events_round_trip_and_stop_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let (sink, worker) = writer(&path).unwrap();
    for i in 0..=MAX {
        let event = match i {
            0 => Event::Observation {
                width: 2048,
                height: 1152,
                elements: 43,
                cached: 2,
                elapsed_ms: 200,
            },
            1 => Event::Inference {
                provider: Code::Codex,
                state: Code::Ended,
                elapsed_ms: 421,
            },
            2 => Event::Worker {
                generation: 5,
                state: Code::Ended,
                elapsed_ms: 800,
            },
            3 => Event::Review {
                action: Code::Group,
                state: Code::Approved,
            },
            4 => Event::Pointer {
                state: Code::GestureQueued,
            },
            _ => Event::Verify {
                step: 2,
                state: Code::Satisfied,
            },
        };
        sink.tx
            .send(Some(Record {
                unix_ms: 1,
                since_start_ms: i as u64,
                dropped: 0,
                event,
            }))
            .unwrap();
    }
    worker.join().unwrap().unwrap();
    let mut out = vec![];
    read_log(&path, false, &mut out).unwrap();
    let records = String::from_utf8(out).unwrap();
    assert_eq!(records.lines().count(), MAX + 1);
    assert!(records.lines().last().unwrap().contains("limit"));
    assert!(records.contains("gesture_queued"));
    assert!(records.contains("\"elapsed_ms\":421"));
}

#[test]
fn private_session_roundtrip_replacement_lock_and_redaction() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("logs");
    let (sink, worker) = writer(&dir).unwrap();
    assert!(writer(&dir).is_err());
    sink.emit(Event::Readout {
        candidates: 1,
        confidence: Some(0.42),
        state: Code::LowConfidence,
    });
    drop(sink);
    worker.join().unwrap().unwrap();
    let file = dir.join(NAME);
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    let mut out = vec![];
    read_log(&dir, false, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("low_confidence"));
    let (sink, worker) = writer(&dir).unwrap();
    sink.emit(Event::Session {
        state: Code::Started,
    });
    drop(sink);
    worker.join().unwrap().unwrap();
    let mut out = vec![];
    read_log(&dir, false, &mut out).unwrap();
    assert!(!String::from_utf8(out).unwrap().contains("low_confidence"));
    fs::write(&file, "private document contents\n").unwrap();
    let mut out = vec![];
    assert!(read_log(&dir, false, &mut out).is_err());
    assert!(out.is_empty());
}
