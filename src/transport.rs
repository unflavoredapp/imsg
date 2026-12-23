use crate::error::Result;
use crate::handle::Handle;
use crate::model::HealthStatus;
use async_trait::async_trait;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct InboundText {
    pub handle: Handle,
    pub text: String,
    pub remote_id: Option<String>,
}

#[async_trait]
pub trait Transport: Send + Sync {
    fn name(&self) -> &'static str;
    async fn health(&self) -> HealthStatus;
    async fn reachable(&self, handle: &Handle) -> Result<bool>;
    async fn send_text(&self, handle: &Handle, text: &str) -> Result<()>;
    async fn listen(&self, tx: mpsc::Sender<InboundText>) -> Result<()>;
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
