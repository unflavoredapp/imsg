use crate::destination::Destination;
use crate::error::Result;
use crate::handle::Handle;
use crate::model::{DeliveryStatus, HealthStatus};
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub enum InboundEvent {
    Message {
        handle: Handle,
        text: String,
        remote_id: Option<String>,
        attachments: Vec<PathBuf>,
    },
    Status {
        guid: String,
        status: DeliveryStatus,
        from: Option<String>,
    },
    Notice {
        text: String,
    },
}

#[derive(Clone, Debug)]
pub struct SendResult {
    pub guid: Option<String>,
}

#[async_trait]
pub trait Transport: Send + Sync {
    fn name(&self) -> &'static str;
    async fn health(&self) -> HealthStatus;
    async fn reachable(&self, handle: &Handle) -> Result<bool>;
    async fn send_text(
        &self,
        destination: &Destination,
        text: &str,
        preview_url: Option<&str>,
    ) -> Result<SendResult>;
    async fn send_file(
        &self,
        destination: &Destination,
        path: &Path,
        caption: Option<&str>,
    ) -> Result<SendResult>;
    async fn react(&self, handle: &Handle, guid: &str, reaction: &str) -> Result<()>;
    async fn edit(&self, handle: &Handle, guid: &str, text: &str) -> Result<()>;
    async fn unsend(&self, handle: &Handle, guid: &str) -> Result<()>;
    async fn typing(&self, destination: &Destination, on: bool) -> Result<()>;
    async fn mark_read(&self, handle: &Handle, guid: &str) -> Result<()>;
    async fn listen(&self, tx: mpsc::Sender<InboundEvent>) -> Result<()>;
}

pub fn validate_text(text: &str) -> Result<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(crate::error::Error::InvalidMessage(
            "message text is empty".into(),
        ));
    }
    if trimmed.len() > 4000 {
        return Err(crate::error::Error::InvalidMessage(
            "message text is longer than 4000 characters".into(),
        ));
    }
    Ok(trimmed)
}

pub fn reaction_code(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "love" | "heart" | "❤️" | "❤" => Some("2000"),
        "like" | "thumbsup" | "👍" => Some("2001"),
        "dislike" | "thumbsdown" | "👎" => Some("2002"),
        "laugh" | "haha" | "😂" => Some("2003"),
        "emphasize" | "!!" | "‼️" => Some("2004"),
        "question" | "?" | "❓" => Some("2005"),
        _ => None,
    }
}

pub fn first_url(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|part| {
        let trimmed = part
            .trim_matches(|ch: char| matches!(ch, '.' | ',' | ')' | ']' | '!' | '?' | '"' | '\''));
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            Some(trimmed.to_string())
        } else {
            None
        }
    })
}
