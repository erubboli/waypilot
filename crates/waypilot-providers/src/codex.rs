//! One ephemeral ChatGPT request. Authentication belongs to the Codex CLI.
use super::{
    Advice, Cancellation, Delta, Duration, InferenceProvider, Input, ProviderError,
    ProviderLocality, run,
};
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::json;
use std::{path::Path, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use waypilot_core::policy::CloudConsentGate;

pub(super) struct Codex<'a> {
    pub(super) consent: &'a CloudConsentGate,
    pub(super) executable: &'a Path,
}

pub fn check_codex() -> Result<(), ProviderError> {
    run(&Cancellation::default(), async {
        let dir = workspace()?;
        login(Path::new("codex"), dir.path()).await
    })
}

fn workspace() -> Result<tempfile::TempDir, ProviderError> {
    // Never fall back to a persistent temporary directory for a shared frame.
    tempfile::Builder::new()
        .prefix("waypilot-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/dev/shm")
        .map_err(|_| ProviderError::Workspace)
}

fn command(exe: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .current_dir(dir)
        .kill_on_drop(true)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in [
        "HOME",
        "PATH",
        "CODEX_HOME",
        "LANG",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

// The installed executable can be a launcher with a separate CLI child.
struct Group(Option<Pid>);
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

async fn invoke(
    cmd: &mut Command,
    input: &[u8],
    seconds: u64,
) -> Result<(bool, Vec<u8>, Vec<u8>), ProviderError> {
    let mut child = cmd.spawn().map_err(|_| ProviderError::NoCodex)?;
    let mut group = Group(child.id().and_then(|id| Pid::from_raw(id as i32)));
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let read = async |pipe: &mut (dyn tokio::io::AsyncRead + Unpin + Send)| {
        let mut data = Vec::new();
        pipe.take(65537)
            .read_to_end(&mut data)
            .await
            .map_err(|_| ProviderError::CodexFailed)?;
        if data.len() > 65536 {
            return Err(ProviderError::Invalid);
        }
        Ok(data)
    };
    let job = async {
        let write = async move {
            stdin
                .write_all(input)
                .await
                .map_err(|_| ProviderError::CodexFailed)?;
            drop(stdin);
            Ok(())
        };
        let mut out = stdout;
        let mut err = stderr;
        let (_, output, diagnostic) = tokio::try_join!(write, read(&mut out), read(&mut err))?;
        let status = child.wait().await.map_err(|_| ProviderError::CodexFailed)?;
        group.0 = None;
        Ok((status.success(), output, diagnostic))
    };
    tokio::time::timeout(Duration::from_secs(seconds), job)
        .await
        .map_err(|_| ProviderError::Timeout)?
}

async fn login(exe: &Path, dir: &Path) -> Result<(), ProviderError> {
    let (ok, out, err) = invoke(command(exe, dir).args(["login", "status"]), b"", 12).await?;
    if ok
        && [out, err]
            .iter()
            .any(|b| b.trim_ascii() == b"Logged in using ChatGPT")
    {
        Ok(())
    } else {
        Err(ProviderError::Login)
    }
}

fn schema() -> serde_json::Value {
    let mut value = super::ollama::schema();
    let item = &mut value["properties"]["steps"]["items"];
    item["required"] = json!([
        "instruction",
        "confidence",
        "target_element_id",
        "menu_path",
        "control_intent",
        "fallback_box_1000"
    ]);
    for key in [
        "target_element_id",
        "fallback_box_1000",
        "menu_path",
        "control_intent",
    ] {
        let property = &mut item["properties"][key];
        let original = property.take();
        *property = json!({"anyOf":[original,{"type":"null"}]});
    }
    value
}

#[async_trait::async_trait]
impl InferenceProvider for Codex<'_> {
    async fn infer(
        &self,
        _model: &str,
        input: Input<'_>,
        delta: &mut Delta<'_>,
    ) -> Result<Advice, ProviderError> {
        if !self
            .consent
            .can_transmit_frame("codex", ProviderLocality::CloudExternal)
        {
            return Err(ProviderError::Consent);
        }
        if input.question.trim().is_empty() || input.question.chars().count() > 4096 {
            return Err(ProviderError::Question);
        }
        let dir = workspace()?;
        login(self.executable, dir.path()).await?;
        let payload = input.payload();
        let prompt = format!(
            "{}\nDo not use any tools. Use null for absent targets or boxes.\n{payload}",
            super::SYSTEM
        );
        std::fs::write(dir.path().join("schema.json"), schema().to_string())
            .and_then(|_| std::fs::write(dir.path().join("frame.png"), input.png))
            .map_err(|_| ProviderError::Workspace)?;
        let mut cmd = command(self.executable, dir.path());
        cmd.args([
            "exec",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--disable",
            "shell_tool",
            "--disable",
            "unified_exec",
            "--disable",
            "multi_agent",
            "--enable",
            "skip_host_skill_discovery",
            "-c",
            "forced_login_method=\"chatgpt\"",
            "-c",
            "approval_policy=\"never\"",
            "-c",
            "web_search=\"disabled\"",
            "--output-schema",
            "schema.json",
            "--image",
            "frame.png",
            "--",
            "-",
        ]);
        // The lease may have expired while the login check was running.
        if !self
            .consent
            .can_transmit_frame("codex", ProviderLocality::CloudExternal)
        {
            return Err(ProviderError::Consent);
        }
        let (success, out, _) = invoke(&mut cmd, prompt.as_bytes(), 120).await?;
        if !success {
            return Err(ProviderError::CodexFailed);
        }
        let text = std::str::from_utf8(&out).map_err(|_| ProviderError::Invalid)?;
        let answer = Advice::parse(text)?;
        delta(text);
        Ok(answer)
    }
}

#[cfg(test)]
mod tests;
