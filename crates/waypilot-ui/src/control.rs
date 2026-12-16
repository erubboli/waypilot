use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Out-of-band IPC command sent via `waypilot stop` / Hyprland keybindings to an active GUI session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlCommand {
    Stop,
    ToggleDemo,
    ToggleHud,
    Continue,
    Ping,
}

#[derive(Debug, Error)]
pub enum ControlError {
    #[error("No active Waypilot session socket at {0}")]
    NotRunning(PathBuf),
    #[error("Control socket I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Control serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn control_socket_path() -> PathBuf {
    if let Ok(dir) = env::var("XDG_RUNTIME_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir).join("waypilot.sock");
    }
    PathBuf::from("/tmp/waypilot.sock")
}

/// Sends a synchronous out-of-band command (such as `Stop`) to a running Waypilot session.
pub fn send_control_command(cmd: &ControlCommand) -> Result<String, ControlError> {
    let path = control_socket_path();
    if !path.exists() {
        return Err(ControlError::NotRunning(path));
    }
    let mut stream = UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;

    let mut line = serde_json::to_string(cmd)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    let _ = reader.read_line(&mut reply);
    Ok(reply.trim().to_string())
}

/// Spawns a lightweight background listener thread for instant `waypilot stop` handling.
pub fn spawn_control_listener() -> Option<Receiver<ControlCommand>> {
    let path = control_socket_path();
    if path.exists() {
        // Check if another live instance owns the socket before unlinking stale socket.
        if send_control_command(&ControlCommand::Ping).is_ok() {
            return None;
        }
        let _ = fs::remove_file(&path);
    }

    let listener = UnixListener::bind(&path).ok()?;
    let (tx, rx) = mpsc::channel();

    thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let mut reader = BufReader::new(&incoming);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok()
                && let Ok(cmd) = serde_json::from_str::<ControlCommand>(line.trim())
            {
                let ack = match cmd {
                    ControlCommand::Ping => "pong\n",
                    ControlCommand::Stop => "stopped\n",
                    ControlCommand::ToggleDemo => "toggled\n",
                    ControlCommand::ToggleHud | ControlCommand::Continue => "queued\n",
                };
                if !matches!(cmd, ControlCommand::Ping) {
                    let _ = tx.send(cmd);
                }
                let mut writer = incoming;
                let _ = writer.write_all(ack.as_bytes());
            }
        }
    });

    Some(rx)
}
