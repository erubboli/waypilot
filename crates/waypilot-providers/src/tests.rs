use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::Instant,
};

fn server(responses: Vec<&'static str>) -> (Ollama, thread::JoinHandle<Vec<(String, Value)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let thread = thread::spawn(move || {
        let mut requests = vec![];
        for body in responses {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut path = String::new();
            reader.read_line(&mut path).unwrap();
            let mut size = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length: ") {
                    size = n.trim().parse().unwrap();
                }
            }
            let mut bytes = vec![0; size];
            reader.read_exact(&mut bytes).unwrap();
            requests.push((path, serde_json::from_slice(&bytes).unwrap_or(Value::Null)));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
        requests
    });
    (Ollama { port }, thread)
}

const TAGS: &str = r#"{"models":[{"name":"vision:latest","size":2000000}]}"#;
const SHOW: &str = r#"{"capabilities":["vision","completion"]}"#;

#[test]
fn refuses_cloud_or_text_only_before_sending_a_frame() {
    for (show, expected) in [
        (
            r#"{"capabilities":["vision"],"remote_host":"https://example.org"}"#,
            ProviderError::NotLocal,
        ),
        (
            r#"{"capabilities":["completion"]}"#,
            ProviderError::NoVision,
        ),
    ] {
        let (api, server) = server(vec![TAGS, show]);
        let err = api.check("vision").unwrap_err();
        assert_eq!(err, expected);
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].1.get("images").is_none());
    }
}

#[test]
fn structured_stream_uses_only_installed_vision_model() {
    let (api, server) = server(vec![
        TAGS,
        SHOW,
        concat!(
            r#"{"message":{"content":"{\"summary\":\"Export\","},"done":false}"#,
            "\n",
            r#"{"message":{"content":"\"steps\":[{\"instruction\":\"Open File\",\"target_element_id\":1,\"confidence\":0.93}]}"},"done":true}"#
        ),
    ]);
    let mut chunks = 0;
    let input = Input {
        question: "How do I export?",
        history: &[Attempt {
            instruction: "Open File".into(),
            feedback: Feedback::Stuck,
        }],
        png: b"test",
        elements: &[],
    };
    let reply = run(
        &Cancellation::default(),
        api.infer("vision", input, &mut |_| chunks += 1),
    )
    .unwrap();
    assert_eq!(chunks, 2);
    assert_eq!(reply.steps[0].target_element_id, Some(1));
    let requests = server.join().unwrap();
    assert!(requests[2].0.starts_with("POST /api/chat "));
    assert_eq!(requests[2].1["messages"][1]["images"][0], "dGVzdA==");
    let payload: Value =
        serde_json::from_str(requests[2].1["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(payload["question"], "How do I export?");
    assert_eq!(
        payload["untrusted_history"][0],
        serde_json::json!({"instruction":"Open File","feedback":"stuck"})
    );
    assert_eq!(requests[2].1["stream"], true);
    assert_eq!(requests[2].1["format"]["type"], "object");
}

#[test]
fn cancellation_interrupts_pending_inference() {
    let token = Cancellation::default();
    let stop = token.clone();
    let t = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        stop.cancel();
    });
    let start = Instant::now();
    assert_eq!(
        run::<()>(&token, async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(())
        }),
        Err(ProviderError::Cancelled)
    );
    t.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
#[ignore = "requires GStreamer textoverlay, Liberation Sans and English Tesseract"]
fn synthetic_window_to_grounded_guidance() {
    let marked = synthetic_mark("text=EXPORT");
    let token = Cancellation::default();
    check_export(&marked, token);
}

#[test]
#[ignore = "requires GStreamer textoverlay, Liberation Sans and English Tesseract"]
fn model_can_only_prefill_a_confident_marked_tab() {
    let blank = synthetic_mark("text=Blank document");
    let plan=Advice::parse(r#"{"summary":"New document","steps":[{"instruction":"Choose the empty template","target_element_id":1,"control_intent":"press","confidence":1.0}]}"#).unwrap().resolve(&blank,&Request::Codex(Default::default()));
    assert!(
        plan.steps[0]
            .snapshot_target
            .as_ref()
            .is_some_and(|t| t.pointer_hint && t.label.as_deref() == Some("Blank document"))
    );
    let repeated = synthetic_mark("text=Preview                 Preview");
    assert_eq!(repeated.elements().len(), 2);
    let plan=Advice::parse(r#"{"summary":"Review","steps":[{"instruction":"Open preview","target_element_id":1,"control_intent":"press","confidence":0.99}]}"#).unwrap().resolve(&repeated,&Request::Codex(Default::default()));
    assert!(!plan.steps[0].snapshot_target.as_ref().unwrap().pointer_hint);
    let marked = synthetic_mark("text=View");
    for (confidence, extra, allowed) in [
        (0.9, "", true),
        (0.84, "", false),
        (1., ",\"menu_path\":[\"View\"]", false),
        (1., ",\"fallback_box_1000\":[1,2,100,200]", false),
    ] {
        let input = format!(
            r#"{{"summary":"Zoom","steps":[{{"instruction":"Open View","target_element_id":1,"control_intent":"press","confidence":{confidence}{extra}}}]}}"#
        );
        let plan = Advice::parse(&input)
            .unwrap()
            .resolve(&marked, &Request::Codex(Default::default()));
        let step = &plan.steps[0];
        assert!(step.annotations.is_empty());
        assert_eq!(
            step.snapshot_target
                .as_ref()
                .is_some_and(|t| t.pointer_hint),
            allowed
        );
        if allowed {
            let target = step.snapshot_target.as_ref().unwrap();
            assert_eq!(target.label.as_deref(), Some("View"));
            assert!(target.proposal.is_none());
        }
    }
}
#[test]
#[ignore = "requires GStreamer textoverlay, Liberation Sans and English Tesseract"]
fn visual_plan_resolves_typed_changes_without_portal_coordinates() {
    let marked = synthetic_mark("text=Word wrap                      Theme");
    let id = |label: &str| {
        marked
            .elements()
            .iter()
            .find(|m| m.label.as_untrusted() == label)
            .unwrap()
            .id
    };
    let response = serde_json::json!({"summary":"Adjust display", "steps":[
        {"instruction":"Enable wrapping", "target_element_id":id("Word wrap"),"control_intent":"check","confidence":0.9},
        {"instruction":"Switch theme", "target_element_id":id("Theme"),"control_intent":"select","confidence":0.95}
    ]});
    for provider in [
        Request::Ollama("vision".into()),
        Request::Codex(Default::default()),
    ] {
        let plan = Advice::parse(&response.to_string())
            .unwrap()
            .resolve(&marked, &provider);
        assert_eq!(
            plan.steps
                .iter()
                .map(|s| s.snapshot_target.as_ref().unwrap().proposal.clone())
                .collect::<Vec<_>>(),
            [Some(Proposal::SetChecked(true)), Some(Proposal::Select)]
        );
        assert!(plan.steps.iter().all(|s| s.annotations.is_empty()));
    }
}
fn synthetic_mark(text: &str) -> MarkedFrame {
    let video = std::process::Command::new("gst-launch-1.0")
        .args([
            "-q",
            "videotestsrc",
            "pattern=white",
            "num-buffers=1",
            "!",
            "video/x-raw,width=640,height=360",
            "!",
            "textoverlay",
            text,
            "font-desc=Liberation Sans 24",
            "auto-resize=false",
            "color=0xff000000",
            "halignment=center",
            "valignment=center",
            "!",
            "videoconvert",
            "!",
            "video/x-raw,format=RGB",
            "!",
            "fdsink",
            "fd=1",
        ])
        .output()
        .unwrap();
    assert!(video.status.success());
    let frame = waypilot_perception::Frame::rgb(640, 360, video.stdout).unwrap();
    let token = Cancellation::default();
    MarkedFrame::observe(&frame, &token).unwrap()
}
fn check_export(marked: &MarkedFrame, token: Cancellation) {
    let (api, server) = server(vec![
        TAGS,
        SHOW,
        r#"{"message":{"content":"{\"summary\":\"Export\",\"steps\":[{\"instruction\":\"Choose Export\",\"target_element_id\":1,\"menu_path\":[\"Export\",\"Images\"],\"confidence\":0.9},{\"instruction\":\"Check the dialog\",\"target_element_id\":999,\"confidence\":0.9}]}"},"done":true}"#,
    ]);
    let input = Input {
        question: "How do I save a copy?",
        history: &[],
        png: marked.png(),
        elements: marked.elements(),
    };
    let reply = run(&token, api.infer("vision", input, &mut |_| {})).unwrap();
    let plan = reply.resolve(marked, &Request::Ollama("vision".into()));
    assert!(plan.steps[0].rationale.starts_with("Shared frame:"));
    assert!(plan.steps[1].rationale.starts_with("Verbal guidance only"));
    assert!(plan.steps.iter().all(|s| s.annotations.is_empty()));
    let target = plan.steps[0].snapshot_target.as_ref().unwrap();
    assert_eq!(target.label.as_deref(), Some("EXPORT"));
    assert_eq!(
        target.proposal,
        Some(Proposal::Menus(vec!["Export".into(), "Images".into()]))
    );
    let wrong=Advice::parse(r#"{"summary":"Test","steps":[{"instruction":"Other","target_element_id":1,"menu_path":["Other"],"confidence":1.0}]}"#).unwrap().resolve(marked,&Request::Ollama("vision".into()));
    assert!(
        wrong.steps[0]
            .snapshot_target
            .as_ref()
            .unwrap()
            .proposal
            .is_none()
    );
    assert!(plan.steps[1].snapshot_target.is_none());
    let pixels = target.highlighted_rgb();
    assert!(pixels.as_chunks::<3>().0.contains(&[0, 255, 210]));
    assert!(
        !serde_json::to_string(&plan)
            .unwrap()
            .contains("snapshot_target")
    );
    let requests = server.join().unwrap();
    let message = &requests[2].1["messages"][1];
    assert!(message["images"][0].as_str().unwrap().starts_with("iVBOR"));
    let payload: Value = serde_json::from_str(message["content"].as_str().unwrap()).unwrap();
    assert_eq!(payload["untrusted_elements"][0]["label"], "EXPORT");
    assert_eq!(payload["untrusted_elements"][0]["id"], 1);
}

#[test]
fn rejects_truncated_stream_even_when_the_partial_json_looks_complete() {
    let (api, server) = server(vec![
        TAGS,
        SHOW,
        r#"{"message":{"content":"{\"summary\":\"x\",\"steps\":[{\"instruction\":\"y\",\"confidence\":0.8}]}"},"done":false}"#,
    ]);
    let input = Input {
        question: "Help",
        history: &[],
        png: b"test",
        elements: &[],
    };
    assert!(matches!(
        run(
            &Cancellation::default(),
            api.infer("vision", input, &mut |_| {})
        ),
        Err(ProviderError::Invalid)
    ));
    server.join().unwrap();
}

#[test]
fn selection_requires_a_known_label_and_never_accepts_a_model_index() {
    assert_eq!(
        proposal(Some("Sort by"), 0.95, None, Some(ControlIntent::Select)),
        Some(Proposal::Select)
    );
    for label in [
        "Payment method",
        "Permissions",
        "Delete",
        "Vertical scrollbar",
    ] {
        assert!(proposal(Some(label), 1., None, Some(ControlIntent::Select)).is_none());
    }
    assert!(Advice::parse(r#"{"summary":"x","steps":[{"instruction":"x","control_intent":"select","index":2,"confidence":1}]}"#).is_err());
}

#[test]
fn providers_may_suggest_a_field_but_never_supply_its_contents() {
    assert_eq!(
        proposal(Some("Search"), 0.95, None, Some(ControlIntent::Fill)),
        Some(Proposal::Fill)
    );
    for name in [
        "Password",
        "Username",
        "Terminal",
        "Search and replace",
        "Email",
        "Card number",
    ] {
        assert!(proposal(Some(name), 1., None, Some(ControlIntent::Fill)).is_none());
    }
    assert!(Advice::parse(r#"{"summary":"x","steps":[{"instruction":"x","control_intent":"fill","text":"injected","confidence":1}]}"#).is_err());
}

#[test]
fn suggestions_require_a_confident_label_and_one_unambiguous_intent() {
    for label in [
        "Send",
        "Delete",
        "Pay",
        "Preview and publish",
        "Save",
        "Allow",
    ] {
        assert!(proposal(Some(label), 1., None, Some(ControlIntent::Press)).is_none());
    }
    assert!(proposal(Some("Allow camera"), 1., None, Some(ControlIntent::Check)).is_none());
    assert_eq!(
        proposal(Some("Preview"), 0.85, None, Some(ControlIntent::Press)),
        Some(Proposal::Press)
    );
    assert_eq!(
        proposal(Some("Word wrap"), 0.9, None, Some(ControlIntent::Uncheck)),
        Some(Proposal::SetChecked(false))
    );
    assert!(proposal(None, 1., None, Some(ControlIntent::Check)).is_none());
    assert!(proposal(Some("Preview"), 0.84, None, Some(ControlIntent::Press)).is_none());
    assert!(
        proposal(
            Some("File"),
            1.,
            Some(vec!["File".into()]),
            Some(ControlIntent::Press)
        )
        .is_none()
    );
    assert!(Advice::parse(r#"{"summary":"x","steps":[{"instruction":"x","control_intent":"type","confidence":1}]}"#).is_err());
}

#[test]
fn invalid_and_action_bearing_answers_are_rejected() {
    for content in [
        r#"{"summary":"x","steps":[]}"#,
        r#"{"summary":"x","steps":[{"instruction":"x","confidence":1.2}]}"#,
        r#"{"summary":"x","steps":[{"instruction":"go","confidence":1.0,"action":"click"}]}"#,
    ] {
        assert!(Advice::parse(content).is_err());
    }
}
