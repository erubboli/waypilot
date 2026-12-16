use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

fn fake(status: &str, body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codex");
    fs::write(
        &path,
        format!(
            r#"#!/bin/sh
set -eu
if [ "$1" = login ]; then
    test "$2" = status
    test ! -e frame.png
    echo '{status}' >&2
    exit 0
fi
printf '%s' "$PWD" > "$0.cwd"
{body}
"#
        ),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}
fn ask(dir: &Path, grant: &str, token: &Cancellation) -> Result<Advice, ProviderError> {
    let mut consent = CloudConsentGate::default();
    consent.grant_for_session(grant);
    let exe = dir.join("codex");
    let api = Codex {
        consent: &consent,
        executable: &exe,
    };
    run(
        token,
        api.infer(
            "",
            Input {
                question: "export?",
                history: &[crate::Attempt {
                    instruction: "File".into(),
                    feedback: crate::Feedback::Continue,
                }],
                png: b"synthetic",
                elements: &[],
            },
            &mut |_| {},
        ),
    )
}
#[test]
fn only_explicit_codex_consent_and_chatgpt_login_can_send() {
    let dir = fake("Logged in using an API key", "exit 10");
    for grant in ["", "other"] {
        assert!(matches!(
            ask(dir.path(), grant, &Cancellation::default()),
            Err(ProviderError::Consent)
        ));
    }
    assert!(matches!(
        ask(dir.path(), "codex", &Cancellation::default()),
        Err(ProviderError::Login)
    ));
    assert!(!dir.path().join("codex.cwd").exists());
}
#[test]
fn private_frame_and_strict_schema_are_removed_after_request() {
    let dir = fake(
        "Logged in using ChatGPT",
        r#"
    test "$1" = exec
    test "$(cat frame.png)" = synthetic
    test "$(stat -c %a .)" = 700
    test -z "${OPENAI_API_KEY-}${CODEX_API_KEY-}"
    grep -q 'anyOf' schema.json
    prompt=$(cat)
    printf '%s' "$prompt" | grep -q 'export?'
    printf '%s' "$prompt" | grep -q '"feedback":"continue"'
    for flag in --ignore-user-config --ephemeral read-only shell_tool --output-schema --image 'forced_login_method="chatgpt"'; do
        case "$*" in *"$flag"*) ;; *) exit 1;; esac
    done
    printf '%s' '{"summary":"Help","steps":[{"instruction":"Open File","confidence":0.9,"target_element_id":1,"fallback_box_1000":null}]}'
    "#,
    );
    let answer = ask(dir.path(), "codex", &Cancellation::default()).unwrap();
    assert_eq!(answer.steps[0].target_element_id, Some(1));
    let cwd = fs::read_to_string(dir.path().join("codex.cwd")).unwrap();
    assert!(!Path::new(&cwd).exists());
}
#[test]
fn cancellation_removes_frame_and_stops_child() {
    let dir = fake("Logged in using ChatGPT", "sleep 10");
    let token = Cancellation::default();
    let stop = token.clone();
    let path = dir.path().to_owned();
    let job = std::thread::spawn(move || ask(&path, "codex", &token));
    let file = dir.path().join("codex.cwd");
    for _ in 0..200 {
        if file.metadata().is_ok_and(|m| m.len() > 0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    stop.cancel();
    assert!(matches!(job.join().unwrap(), Err(ProviderError::Cancelled)));
    assert!(!Path::new(&fs::read_to_string(file).unwrap()).exists());
}
