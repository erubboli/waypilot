use std::process::Command;

#[test]
fn model_mode_cannot_start_demo_or_automatic_capture() {
    for flag in ["--demo", "--scan"] {
        let output = Command::new(env!("CARGO_BIN_EXE_waypilot"))
            .args(["gui", "--ollama", "local", flag])
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
}

#[test]
fn codex_requires_chatgpt_and_excludes_other_capture_modes() {
    for flag in ["--demo", "--scan", "--ollama=local"] {
        let status = Command::new(env!("CARGO_BIN_EXE_waypilot"))
            .args(["gui", "--provider", "codex", flag])
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(status.status.code(), Some(2));
    }
    let output = Command::new(env!("CARGO_BIN_EXE_waypilot"))
        .args(["providers", "test", "codex", "--json"])
        .env_clear()
        .env("PATH", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("Codex CLI")
    );
}

#[test]
fn virtual_pointer_cannot_be_enabled_by_model_or_startup_modes() {
    let demo = Command::new(env!("CARGO_BIN_EXE_waypilot"))
        .args(["--demo", "gui", "--virtual-pointer"])
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(demo.status.code(), Some(2));
    for flag in ["--provider=codex", "--ollama=local", "--demo", "--scan"] {
        let output = Command::new(env!("CARGO_BIN_EXE_waypilot"))
            .args(["gui", "--virtual-pointer", flag])
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
}

#[test]
fn conflicting_capture_modes_are_rejected_before_desktop_access() {
    let output = Command::new(env!("CARGO_BIN_EXE_waypilot"))
        .args(["inspect", "--accessibility-only", "--ocr-only"])
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("--accessibility-only") && error.contains("--ocr-only"));
}
