use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
};

#[test]
fn logs_are_opt_in_private_and_scoped_to_the_last_session() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_waypilot"))
            .args(args)
            .env("XDG_STATE_HOME", dir.path())
            .env("GDK_BACKEND", "waypilot-test-no-display")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .output()
            .unwrap()
    };
    assert!(run(&["gui", "--help"]).status.success());
    let missing = run(&["logs", "--last-session"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("gui --debug"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(
        !run(&["logs", "--follow", "--last-session"])
            .status
            .success()
    );
    let private = dir.path().join("waypilot/diagnostics");
    fs::create_dir_all(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
    let target = dir.path().join("private");
    fs::write(&target, "do not display").unwrap();
    symlink(&target, private.join("last.jsonl")).unwrap();
    let log = run(&["logs", "--last-session"]);
    assert!(!log.status.success());
    assert!(log.stdout.is_empty());
    assert_eq!(fs::read_to_string(target).unwrap(), "do not display");
}
