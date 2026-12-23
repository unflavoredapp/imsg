use crate::error::{Error, Result};
use crate::handle::Handle;
use crate::model::HealthStatus;
use crate::transport::{InboundText, Transport};
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

/// Talks to an already configured local `imsg` CLI. This process never stores
/// Apple ID passwords; the CLI owns that session directory.
pub struct ImsgCliTransport {
    bin: PathBuf,
    state_dir: Option<PathBuf>,
    extra_env: HashMap<String, String>,
}

impl ImsgCliTransport {
    pub fn new(bin: impl Into<PathBuf>, state_dir: Option<PathBuf>) -> Self {
        Self {
            bin: bin.into(),
            state_dir,
            extra_env: HashMap::new(),
        }
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_env.insert(key.into(), value.into());
        self
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.bin);
        if let Some(dir) = &self.state_dir {
            cmd.env("IMSG_STATE_DIR", dir);
        }
        for (key, value) in &self.extra_env {
            cmd.env(key, value);
        }
        cmd
    }

    async fn run(&self, args: &[&str]) -> Result<std::process::Output> {
        self.command()
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|err| Error::Transport(format!("failed to run {}: {err}", self.bin.display())))
    }
}

#[async_trait]
impl Transport for ImsgCliTransport {
    fn name(&self) -> &'static str {
        "imsg"
    }

    async fn health(&self) -> HealthStatus {
        match self.run(&["doctor"]).await {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let ready = output.status.success()
                    && !stdout.contains("[MISSING]")
                    && !stdout.contains("incomplete");
                HealthStatus {
                    ok: ready,
                    transport: self.name().into(),
                    detail: doctor_detail(
                        &output.stdout,
                        if ready {
                            "imsg doctor reported a usable session"
                        } else {
                            "imsg doctor reported an incomplete session"
                        },
                    ),
                    telegram_configured: false,
                }
            }
            Err(err) => HealthStatus {
                ok: false,
                transport: self.name().into(),
                detail: err.to_string(),
                telegram_configured: false,
            },
        }
    }

    async fn reachable(&self, handle: &Handle) -> Result<bool> {
        let uri = handle.uri();
        let output = self.run(&["query", &uri]).await?;
        if !output.status.success() {
            return Ok(false);
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().any(|line| line.contains(" | token=")))
    }

    async fn send_text(&self, handle: &Handle, text: &str) -> Result<()> {
        let uri = handle.uri();
        let output = self
            .run(&["send", &uri, text, "--retry-5032", "--wait", "5"])
            .await?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(Error::Transport(format!(
                "imsg send failed: {}",
                stderr.trim()
            )))
        }
    }

    async fn listen(&self, tx: mpsc::Sender<InboundText>) -> Result<()> {
        let mut child = self
            .command()
            .args(["listen", "--interval", "5"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| Error::Transport(format!("failed to start imsg listen: {err}")))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Transport("imsg listen stdout missing".into()))?;
        let mut lines = BufReader::new(stdout).lines();
        while let Some(line) = lines.next_line().await? {
            if let Some(inbound) = parse_listen_line(&line) {
                if tx.send(inbound).await.is_err() {
                    break;
                }
            }
        }
        let status = child.wait().await?;
        Err(Error::Transport(format!(
            "imsg listen exited with {status}"
        )))
    }
}

fn doctor_detail(stdout: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(stdout);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.starts_with("[OK]")
                || line.starts_with("[MISSING]")
                || line.starts_with("[WARN]")
                || line.starts_with("All core checks")
                || line.contains("step(s) incomplete")
        })
        .take(12)
        .collect();
    if lines.is_empty() {
        fallback.to_string()
    } else {
        lines.join("; ")
    }
}

pub fn parse_listen_line(line: &str) -> Option<InboundText> {
    let rest = line.strip_prefix("[msg] ")?;
    let (sender, rest) = rest.split_once(" (")?;
    let (meta, text) = rest.split_once("): ")?;
    let remote_id = meta.split(',').next().map(str::trim).map(str::to_string);
    let handle = Handle::parse(sender).ok()?;
    Some(InboundText {
        handle,
        text: text.to_string(),
        remote_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listen_message_line() {
        let line = "[msg] mailto:alice@example.com (ABC-123, verified=Some(true), attachments=0): hello there";
        let parsed = parse_listen_line(line).unwrap();
        assert_eq!(parsed.handle.to_string(), "alice@example.com");
        assert_eq!(parsed.text, "hello there");
        assert_eq!(parsed.remote_id.as_deref(), Some("ABC-123"));
    }

    #[test]
    fn ignores_non_message_lines() {
        assert!(parse_listen_line("[delivered] uuid=1").is_none());
    }
}
