use super::*;
use waypilot_core::demo::synthetic_guidance_plan;

fn live_fixture() -> (LiveTarget, WindowInfo) {
    let win = waypilot_core::demo::synthetic_desktop_context()
        .active_window
        .unwrap();
    (
        LiveTarget {
            ribbon: Default::default(),
            pointer_scope: None,
            started: std::time::Instant::now(),
            address: win.address.clone(),
            pid: win.pid,
            app_id: win.app_id.clone(),
            query: "Export".into(),
        },
        win,
    )
}

#[test]
fn desktop_change_cancels_live_worker() {
    let mut runtime = Runtime::default();
    let token = pending(&mut runtime);
    runtime.live_target = Some(live_fixture().0);
    runtime.invalidate_desktop();
    assert!(token.check().is_err());
    assert_eq!(runtime.state().phase, SessionPhase::Idle);
    assert!(runtime.poll().is_none());
}

#[test]
fn live_resume_requires_original_target_and_new_scan() {
    let mut runtime = Runtime::default();
    let (target, window) = live_fixture();
    runtime.show_demo(synthetic_guidance_plan("", (800., 600.)));
    runtime.live_target = Some(target);
    runtime.invalidate_desktop();
    runtime.invalidate_desktop();
    assert_eq!(runtime.state().phase, SessionPhase::Paused);
    assert!(runtime.state().current_annotations().is_empty());
    let mut other = window.clone();
    other.pid = None;
    assert_eq!(runtime.resume(Some(&other)), Resume::Unavailable);
    assert_eq!(runtime.resume(None), Resume::Unavailable);
    assert_eq!(
        runtime.resume(Some(&window)),
        Resume::Rescan("Export".into())
    );
    assert!(runtime.state().active_plan.is_none());
    assert_eq!(runtime.resume(Some(&window)), Resume::Unavailable);
}

#[test]
fn shield_removes_paused_live_target() {
    let mut runtime = Runtime::default();
    let (target, window) = live_fixture();
    runtime.show_demo(synthetic_guidance_plan("", (800., 600.)));
    runtime.live_target = Some(target);
    assert!(runtime.pause());
    runtime.apply_shield(ShieldVerdict::Paused {
        reason: "fixture".into(),
    });
    runtime.apply_shield(ShieldVerdict::Allowed);
    assert!(runtime.live_target.is_none());
    assert_eq!(runtime.resume(Some(&window)), Resume::Unavailable);
}

#[test]
fn stream_end_cancels_pending_ocr_and_drops_displayed_results() {
    let mut runtime = Runtime::default();
    runtime.sharing_started();
    let token = pending(&mut runtime);
    runtime.sharing_ended();
    assert!(token.check().is_err());
    assert!(runtime.poll().is_none());
    runtime.show_demo(synthetic_guidance_plan("", (800., 600.)));
    runtime.sharing_ended();
    assert!(runtime.state().active_plan.is_none());
    runtime.emergency_stop();
    runtime.sharing_ended();
    assert_eq!(runtime.state().phase, SessionPhase::Stopped);
}

#[test]
fn rechecking_shared_window_cancels_ocr_without_reverting_to_region_mode() {
    let mut runtime = Runtime::default();
    runtime.sharing_started();
    let token = pending(&mut runtime);
    runtime.sharing_started();
    assert!(token.check().is_err());
    assert!(runtime.poll().is_none());
    assert_eq!(runtime.state().phase, SessionPhase::Sharing);
    runtime.sharing_ended();
    assert_eq!(runtime.state().phase, SessionPhase::Idle);
}

#[test]
fn continuous_permission_ends_on_pause_stop_or_replacement() {
    for reset in [
        Runtime::sharing_ended,
        Runtime::emergency_stop,
        Runtime::sharing_started,
        Runtime::clear_annotations,
    ] {
        let mut rt = Runtime {
            automation: Some(Automation::new(Mode::Continuous)),
            ..Default::default()
        };
        reset(&mut rt);
        assert_eq!(rt.mode(), Mode::Manual);
    }
    let mut rt = Runtime::default();
    rt.show_demo(synthetic_guidance_plan("", (800., 600.)));
    rt.automation = Some(Automation::new(Mode::Continuous));
    rt.pause();
    assert_eq!(rt.mode(), Mode::Manual);
    rt.automation = Some(Automation::new(Mode::Continuous));
    rt.apply_shield(ShieldVerdict::Paused {
        reason: "test".into(),
    });
    assert_eq!(rt.mode(), Mode::Manual);
}

fn pending(runtime: &mut Runtime) -> Cancellation {
    let (tx, rx) = mpsc::channel();
    runtime.start(move |cancel| {
        tx.send(cancel.clone()).unwrap();
        Ok(synthetic_guidance_plan("", (800., 600.)))
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap()
}

#[test]
fn automatic_handoff_is_single_use_and_assisted_never_approves() {
    for mode in [Mode::Assisted, Mode::Continuous] {
        let mut runtime = Runtime::default();
        let cancel = pending(&mut runtime);
        let mut lease = Automation::new(mode);
        assert!(lease.reserve(std::time::Instant::now()));
        runtime.automation = Some(lease);
        let (tx, rx) = mpsc::channel();
        runtime.pending.as_mut().unwrap().approval = Some(tx);
        assert_eq!(runtime.approve_automatic(), mode == Mode::Continuous);
        if mode == Mode::Continuous {
            assert!(rx.try_recv().unwrap().unwrap() > std::time::Instant::now());
            assert!(!runtime.approve_automatic());
        } else {
            assert!(runtime.awaiting_approval());
            assert!(rx.try_recv().is_err());
        }
        runtime.end_mode();
        assert!(cancel.check().is_err());
        assert!(runtime.poll().is_none());
    }
}

#[test]
fn new_questions_drop_the_lease_before_frame_loading() {
    let mut runtime = Runtime {
        automation: Some(Automation::new(Mode::Continuous)),
        ..Default::default()
    };
    runtime.start_turn(
        Request::Codex(Default::default()),
        Prompt::New("New goal".into()),
        |_, _| Err(RuntimeError::WorkerExited),
    );
    assert_eq!(runtime.mode(), Mode::Manual);
    assert!(!runtime.approve_automatic());
}

#[test]
fn approval_is_bound_to_one_preview_and_revoked_on_stop() {
    let mut runtime = Runtime::default();
    for approve in [false, true] {
        let (tx, rx) = mpsc::channel();
        pending(&mut runtime);
        runtime.pending.as_mut().unwrap().preview = Some(rx);
        runtime.approve_preview(); // No pre-authorization before a preview exists.
        let worker = thread::spawn(move || {
            await_consent(
                tx,
                b"marked",
                PreviewInfo::new(FrameStamp::default(), false),
            )
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(bytes) = runtime.take_preview() {
                assert_eq!(bytes, b"marked");
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(runtime.awaiting_approval());
        assert!(!worker.is_finished());
        if approve {
            runtime.approve_preview();
        } else {
            runtime.emergency_stop();
        }
        assert!(!runtime.awaiting_approval());
        assert_eq!(worker.join().unwrap().is_ok(), approve);
    }
}

#[test]
fn automatic_local_followups_never_send_stale_frames() {
    let mut runtime = Runtime::default();
    let provider = || Request::Ollama("vision".into());
    runtime.show_demo(synthetic_guidance_plan("", (800., 600.)));
    runtime.walk = runtime.prepare(Prompt::New("Export".into()), provider().label());
    let original = Arc::new(LumaGrid {
        size: (320, 180),
        samples: [50; LumaGrid::LEN],
    });
    runtime.baseline = Some(original.clone());
    for feedback in [Feedback::Continue, Feedback::Changed, Feedback::Stuck] {
        runtime.start_turn(provider(), Prompt::Follow(feedback), move |_, base| {
            if feedback == Feedback::Stuck {
                assert!(base.is_none());
                return Err(RuntimeError::WorkerExited);
            }
            let base = base.unwrap();
            watch::verify(base, base, base)?;
            panic!("reused a stale frame");
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let result = loop {
            assert!(runtime.take_preview().is_none());
            if let Some(result) = runtime.poll() {
                break result;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        };
        if feedback == Feedback::Stuck {
            assert!(matches!(result, Err(RuntimeError::WorkerExited)));
        } else {
            assert!(matches!(result, Err(RuntimeError::Unchanged)));
        }
        assert_eq!(runtime.goal(), Some("Export"));
        assert!(runtime.recent().is_empty());
        assert!(Arc::ptr_eq(runtime.baseline.as_ref().unwrap(), &original));
        assert!(!runtime.awaiting_approval());
    }
    runtime.sharing_ended();
    assert!(runtime.baseline.is_none());
}

#[test]
#[ignore = "requires English Tesseract"]
fn followup_prepares_a_new_preview_but_never_inherits_approval() {
    let mut runtime = Runtime::default();
    let provider = Request::Codex(Default::default());
    runtime.show_demo(synthetic_guidance_plan("", (800., 600.)));
    runtime.walk = runtime.prepare(Prompt::New("Export".into()), provider.label());
    runtime.next_step();
    let current = runtime.state.active_plan.as_ref().unwrap().steps[1]
        .instruction
        .clone();
    runtime.baseline = Some(Arc::new(LumaGrid {
        size: (320, 180),
        samples: [0; LumaGrid::LEN],
    }));
    runtime.start_turn(provider, Prompt::Follow(Feedback::Continue), |_, base| {
        assert!(
            base.is_none(),
            "manual preview must not depend on the watch threshold"
        );
        Ok((
            waypilot_perception::Frame::rgb(320, 180, vec![255; 320 * 180 * 3]).unwrap(),
            LumaGrid {
                size: (320, 180),
                samples: [0; LumaGrid::LEN],
            },
            FrameStamp {
                number: 42,
                age: Duration::from_secs(3),
            },
        ))
    });
    assert!(runtime.state.active_plan.is_none());
    assert_eq!(runtime.goal(), Some("Export"));
    assert_eq!(runtime.recent()[0].instruction, current);
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let png = loop {
        if let Some(png) = runtime.take_preview() {
            break png;
        }
        assert!(runtime.poll().is_none());
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    assert!(png.starts_with(b"\x89PNG"));
    assert!(runtime.awaiting_approval());
    let caption = runtime.preview_caption().unwrap();
    assert!(caption.contains("#42") && caption.contains("similar"));
    runtime.start_turn(
        Request::Codex(Default::default()),
        Prompt::Retake,
        |_, _| {
            Ok((
                waypilot_perception::Frame::rgb(320, 180, vec![0; 320 * 180 * 3]).unwrap(),
                LumaGrid {
                    size: (320, 180),
                    samples: [255; LumaGrid::LEN],
                },
                FrameStamp {
                    number: 55,
                    age: Duration::ZERO,
                },
            ))
        },
    );
    assert!(!runtime.awaiting_approval());
    assert_eq!(runtime.recent().len(), 1);
    assert_eq!(runtime.recent()[0].instruction, current);
    loop {
        if let Some(next) = runtime.take_preview() {
            assert_ne!(next, png);
            break;
        }
        assert!(runtime.poll().is_none());
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(runtime.preview_caption().unwrap().contains("#55"));
    assert!(runtime.awaiting_approval());
    runtime.sharing_ended();
    assert!(!runtime.awaiting_approval());
    assert!(runtime.goal().is_none());
    assert!(runtime.poll().is_none());
}

#[test]
fn stop_discards_results_and_invalidates_workers() {
    let mut runtime = Runtime::default();
    let token = pending(&mut runtime);
    runtime.emergency_stop();
    assert!(token.check().is_err());
    assert!(runtime.poll().is_none());
    assert_eq!(runtime.state().phase, SessionPhase::Stopped);
}

#[test]
fn replacement_and_target_change_cancel_prior_work() {
    let mut runtime = Runtime::default();
    let first = pending(&mut runtime);
    let second = pending(&mut runtime);
    assert!(first.check().is_err());
    assert!(second.check().is_ok());
    runtime.clear_annotations();
    assert!(second.check().is_err());
    assert!(runtime.poll().is_none());
    assert_eq!(runtime.state().phase, SessionPhase::Idle);
}

#[test]
fn shield_blocks_both_pending_and_new_requests() {
    let mut runtime = Runtime::default();
    let token = pending(&mut runtime);
    runtime.apply_shield(ShieldVerdict::Paused {
        reason: "fixture".into(),
    });
    runtime.start(|_| panic!("should not run"));
    assert!(runtime.pending.is_none());
    assert!(token.check().is_err());
    runtime.apply_shield(ShieldVerdict::Allowed);
    assert!(runtime.poll().is_none());
    assert!(runtime.state().active_plan.is_none());
}

#[test]
fn completed_request_is_applied_once() {
    let mut runtime = Runtime::default();
    pending(&mut runtime);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(result) = runtime.poll() {
            result.unwrap();
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(runtime.poll().is_none());
    assert_eq!(runtime.state().phase, SessionPhase::Guiding);
}
