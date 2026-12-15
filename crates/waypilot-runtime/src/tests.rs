use super::*;
use waypilot_core::demo::synthetic_guidance_plan;

fn pending(runtime: &mut Runtime) -> Cancellation {
    let (tx, rx) = mpsc::channel();
    runtime.start(move |cancel| {
        tx.send(cancel.clone()).unwrap();
        Ok(synthetic_guidance_plan("", (800., 600.)))
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap()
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
