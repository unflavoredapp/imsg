use crate::destination::Destination;
use crate::error::{Error, Result};
use crate::handle::Handle;
use crate::model::{DeliveryStatus, HealthStatus};
use crate::transport::{InboundEvent, SendResult, Transport};
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

/// Talks to an already configured local `imsg` CLI. This process never stores
/// Apple ID passwords; the CLI owns that session directory.
pub struct ImsgCliTransport {
    bin: PathBuf,
    state_dir: Option<PathBuf>,
    attachments_dir: PathBuf,
    extra_env: HashMap<String, String>,
}

impl ImsgCliTransport {
    pub fn new(
        bin: impl Into<PathBuf>,
        state_dir: Option<PathBuf>,
        attachments_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            bin: bin.into(),
            state_dir,
            attachments_dir: attachments_dir.into(),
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

    async fn run_ok(&self, args: &[&str]) -> Result<String> {
        let output = self.run(args).await?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(Error::Transport(format!(
                "imsg {} failed: {}",
                args.first().copied().unwrap_or("command"),
                stderr.trim()
            )))
        }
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
                    registration_days_left: registration_days_left(&stdout),
                }
            }
            Err(err) => HealthStatus {
                ok: false,
                transport: self.name().into(),
                detail: err.to_string(),
                telegram_configured: false,
                registration_days_left: None,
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

    async fn send_text(
        &self,
        destination: &Destination,
        text: &str,
        preview_url: Option<&str>,
    ) -> Result<SendResult> {
        let uri = destination.uri_csv();
        let mut args = vec!["send", uri.as_str(), text, "--retry-5032", "--wait", "5"];
        if let Some(url) = preview_url {
            args.extend(["--url-preview", url]);
        }
        let stdout = self.run_ok(&args).await?;
        Ok(SendResult {
            guid: parse_guid(&stdout),
        })
    }

    async fn send_file(
        &self,
        destination: &Destination,
        path: &Path,
        caption: Option<&str>,
    ) -> Result<SendResult> {
        let uri = destination.uri_csv();
        let path = path
            .to_str()
            .ok_or_else(|| Error::InvalidMessage("attachment path is not valid UTF-8".into()))?;
        let mut args = vec!["send-file", uri.as_str(), path, "--wait", "5"];
        if let Some(caption) = caption.filter(|value| !value.trim().is_empty()) {
            args.extend(["--caption", caption]);
        }
        let stdout = self.run_ok(&args).await?;
        Ok(SendResult {
            guid: parse_guid(&stdout),
        })
    }

    async fn react(&self, handle: &Handle, guid: &str, reaction: &str) -> Result<()> {
        let uri = handle.uri();
        self.run_ok(&["react", &uri, guid, reaction]).await?;
        Ok(())
    }

    async fn edit(&self, handle: &Handle, guid: &str, text: &str) -> Result<()> {
        let uri = handle.uri();
        self.run_ok(&["edit", &uri, guid, text]).await?;
        Ok(())
    }

    async fn unsend(&self, handle: &Handle, guid: &str) -> Result<()> {
        let uri = handle.uri();
        self.run_ok(&["unsend", &uri, guid]).await?;
        Ok(())
    }

    async fn typing(&self, destination: &Destination, on: bool) -> Result<()> {
        let uri = destination.primary().uri();
        let state = if on { "on" } else { "off" };
        self.run_ok(&["typing", &uri, state]).await?;
        Ok(())
    }

    async fn mark_read(&self, handle: &Handle, guid: &str) -> Result<()> {
        let uri = handle.uri();
        self.run_ok(&["receipt", &uri, guid, "read"]).await?;
        Ok(())
    }

    async fn listen(&self, tx: mpsc::Sender<InboundEvent>) -> Result<()> {
        std::fs::create_dir_all(&self.attachments_dir)?;
        let attachments = self.attachments_dir.to_string_lossy().into_owned();
        let mut child = self
            .command()
            .args([
                "listen",
                "--interval",
                "5",
                "--download-attachments",
                &attachments,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| Error::Transport(format!("failed to start imsg listen: {err}")))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Transport("imsg listen stdout missing".into()))?;
        let mut lines = BufReader::new(stdout).lines();
        let mut pending: Option<PendingMessage> = None;
        loop {
            let next =
                tokio::time::timeout(std::time::Duration::from_millis(400), lines.next_line())
                    .await;
            let line = match next {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => break,
                Ok(Err(err)) => return Err(err.into()),
                Err(_) => {
                    if let Some(message) = pending.take() {
                        if tx.send(message.into_event()).await.is_err() {
                            break;
                        }
                    }
                    continue;
                }
            };
            if let Some(saved) = parse_file_saved(&line) {
                if let Some(message) = pending.as_mut() {
                    message.attachments.push(saved);
                }
                continue;
            }
            if line.trim_start().starts_with("[file]") {
                continue;
            }
            if let Some(message) = pending.take() {
                if tx.send(message.into_event()).await.is_err() {
                    break;
                }
            }
            if let Some(message) = parse_message_line(&line) {
                pending = Some(message);
                continue;
            }
            if let Some(event) = parse_status_line(&line) {
                if tx.send(event).await.is_err() {
                    break;
                }
            }
        }
        if let Some(message) = pending.take() {
            let _ = tx.send(message.into_event()).await;
        }
        let status = child.wait().await?;
        Err(Error::Transport(format!(
            "imsg listen exited with {status}"
        )))
    }
}

struct PendingMessage {
    handle: Handle,
    text: String,
    remote_id: Option<String>,
    attachments: Vec<PathBuf>,
}

impl PendingMessage {
    fn into_event(self) -> InboundEvent {
        InboundEvent::Message {
            handle: self.handle,
            text: self.text,
            remote_id: self.remote_id,
            attachments: self.attachments,
        }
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

pub fn registration_days_left(stdout: &str) -> Option<u64> {
    let line = stdout
        .lines()
        .find(|line| line.contains("IDS registration certificate"))?;
    let marker = "valid, ";
    let start = line.find(marker)? + marker.len();
    let rest = &line[start..];
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn parse_guid(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        line.split_whitespace().find_map(|part| {
            part.strip_prefix("guid=")
                .map(|guid| guid.trim().to_string())
        })
    })
}

fn parse_message_line(line: &str) -> Option<PendingMessage> {
    let rest = line.strip_prefix("[msg] ")?;
    let (sender, rest) = rest.split_once(" (")?;
    let (meta, text) = rest.split_once("): ")?;
    let remote_id = meta.split(',').next().map(str::trim).map(str::to_string);
    let handle = Handle::parse(sender).ok()?;
    Some(PendingMessage {
        handle,
        text: text.to_string(),
        remote_id,
        attachments: Vec::new(),
    })
}

fn parse_file_saved(line: &str) -> Option<PathBuf> {
    let rest = line.trim().strip_prefix("[file-saved] ")?;
    let path = rest.rsplit_once(" (").map(|(path, _)| path).unwrap_or(rest);
    Some(PathBuf::from(path.trim()))
}

fn parse_status_line(line: &str) -> Option<InboundEvent> {
    if let Some(rest) = line.strip_prefix("[delivered] ") {
        return Some(InboundEvent::Status {
            guid: extract_uuid(rest)?,
            status: DeliveryStatus::Delivered,
            from: extract_from(rest),
        });
    }
    if let Some(rest) = line.strip_prefix("[read] ") {
        return Some(InboundEvent::Status {
            guid: extract_uuid(rest)?,
            status: DeliveryStatus::Read,
            from: extract_from(rest),
        });
    }
    if let Some(rest) = line.strip_prefix("[react] ") {
        return Some(InboundEvent::Notice {
            text: format!("reaction {rest}"),
        });
    }
    if let Some(rest) = line.strip_prefix("[edit] ") {
        return Some(InboundEvent::Notice {
            text: format!("edited {rest}"),
        });
    }
    if let Some(rest) = line.strip_prefix("[unsend] ") {
        return Some(InboundEvent::Notice {
            text: format!("unsent {rest}"),
        });
    }
    if let Some(rest) = line.strip_prefix("[typing] ") {
        return Some(InboundEvent::Notice {
            text: format!("typing {rest}"),
        });
    }
    None
}

fn extract_uuid(rest: &str) -> Option<String> {
    let start = rest.find("uuid=Some(\"")? + "uuid=Some(\"".len();
    let end = rest[start..].find('"')?;
    Some(rest[start..start + end].to_string())
}

fn extract_from(rest: &str) -> Option<String> {
    let start = rest.find("from=Some(\"")? + "from=Some(\"".len();
    let end = rest[start..].find('"')?;
    Some(rest[start..start + end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listen_message_line() {
        let line = "[msg] mailto:alice@example.com (ABC-123, verified=Some(true), attachments=0): hello there";
        let parsed = parse_message_line(line).unwrap();
        assert_eq!(parsed.handle.to_string(), "alice@example.com");
        assert_eq!(parsed.text, "hello there");
        assert_eq!(parsed.remote_id.as_deref(), Some("ABC-123"));
    }

    #[test]
    fn parses_delivery_and_saved_file_lines() {
        let status = parse_status_line(
            "[delivered] uuid=Some(\"ABC-123\") from=Some(\"mailto:bob@example.com\")",
        )
        .unwrap();
        match status {
            InboundEvent::Status { guid, status, .. } => {
                assert_eq!(guid, "ABC-123");
                assert_eq!(status, DeliveryStatus::Delivered);
            }
            _ => panic!("expected status"),
        }
        assert_eq!(
            parse_file_saved("  [file-saved] /tmp/photo.jpg (12 bytes)").unwrap(),
            PathBuf::from("/tmp/photo.jpg")
        );
        assert_eq!(
            registration_days_left("[OK]      IDS registration certificate (valid, 12d left)"),
            Some(12)
        );
    }

    #[test]
    fn ignores_non_message_lines() {
        assert!(parse_message_line("[delivered] uuid=1").is_none());
    }
}
