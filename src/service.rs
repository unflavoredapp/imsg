use crate::destination::Destination;
use crate::error::{Error, Result};
use crate::model::{BackendEvent, ChatMessage, Direction, HealthStatus};
use crate::store::Store;
use crate::transport::{first_url, validate_text, InboundEvent, Transport};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};

pub struct Service {
    transport: Arc<dyn Transport>,
    store: Arc<Store>,
    events: broadcast::Sender<BackendEvent>,
    telegram_configured: bool,
}

impl Service {
    pub fn new(
        transport: Arc<dyn Transport>,
        store: Arc<Store>,
        telegram_configured: bool,
    ) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            transport,
            store,
            events,
            telegram_configured,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.events.subscribe()
    }

    pub fn store(&self) -> Arc<Store> {
        self.store.clone()
    }

    pub async fn health(&self) -> HealthStatus {
        let mut status = self.transport.health().await;
        status.telegram_configured = self.telegram_configured;
        status
    }

    pub async fn resolve_destination(&self, raw: &str) -> Result<Destination> {
        if let Some(alias) = self.store.resolve_alias(raw).await {
            return Destination::parse(&alias);
        }
        Destination::parse(raw)
    }

    pub async fn send(&self, raw_destination: &str, text: &str) -> Result<ChatMessage> {
        let destination = self.resolve_destination(raw_destination).await?;
        let text = validate_text(text)?.to_string();
        self.ensure_reachable(&destination).await?;
        let preview = first_url(&text);
        let _ = self.transport.typing(&destination, true).await;
        let sent = self
            .transport
            .send_text(&destination, &text, preview.as_deref())
            .await?;
        let _ = self.transport.typing(&destination, false).await;
        self.store.remember_group(&destination).await?;
        let mut message = ChatMessage::new(destination, Direction::Outbound, text);
        message.guid = sent.guid;
        self.store.add_message(message.clone()).await?;
        let _ = self.events.send(BackendEvent::Message {
            message: message.clone(),
        });
        Ok(message)
    }

    pub async fn send_file(
        &self,
        raw_destination: &str,
        path: &Path,
        caption: Option<&str>,
    ) -> Result<ChatMessage> {
        let destination = self.resolve_destination(raw_destination).await?;
        self.ensure_reachable(&destination).await?;
        let sent = self
            .transport
            .send_file(&destination, path, caption)
            .await?;
        self.store.remember_group(&destination).await?;
        let label = caption
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("attachment")
                    .to_string()
            });
        let mut message = ChatMessage::new(destination, Direction::Outbound, label);
        message.guid = sent.guid;
        message.attachments = vec![path.display().to_string()];
        self.store.add_message(message.clone()).await?;
        let _ = self.events.send(BackendEvent::Message {
            message: message.clone(),
        });
        Ok(message)
    }

    pub async fn react(&self, destination: &Destination, guid: &str, reaction: &str) -> Result<()> {
        self.transport
            .react(destination.primary(), guid, reaction)
            .await
    }

    pub async fn edit(&self, destination: &Destination, guid: &str, text: &str) -> Result<()> {
        let text = validate_text(text)?;
        self.transport.edit(destination.primary(), guid, text).await
    }

    pub async fn unsend(&self, destination: &Destination, guid: &str) -> Result<()> {
        self.transport.unsend(destination.primary(), guid).await
    }

    pub async fn ingest(&self, event: InboundEvent) -> Result<()> {
        match event {
            InboundEvent::Message {
                handle,
                text,
                remote_id,
                attachments,
            } => {
                let groups = self.store.groups_for(&handle).await;
                let destination = if groups.len() == 1 {
                    groups[0].clone()
                } else {
                    Destination::direct(handle.clone())
                };
                let body = if text.trim().is_empty() && !attachments.is_empty() {
                    "attachment".to_string()
                } else {
                    text
                };
                if body.trim().is_empty() {
                    return Err(Error::InvalidMessage("inbound text is empty".into()));
                }
                let mut message = ChatMessage::new(destination, Direction::Inbound, body);
                message.guid = remote_id.clone();
                message.attachments = attachments
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect();
                self.store.add_message(message.clone()).await?;
                if let Some(guid) = remote_id {
                    let _ = self.transport.mark_read(&handle, &guid).await;
                }
                let _ = self.events.send(BackendEvent::Message { message });
            }
            InboundEvent::Status { guid, status, from } => {
                let _ = self.store.update_status(&guid, status.clone()).await?;
                let _ = self
                    .events
                    .send(BackendEvent::Status { guid, status, from });
            }
            InboundEvent::Notice { text } => {
                let _ = self.events.send(BackendEvent::Notice { text });
            }
        }
        Ok(())
    }

    pub async fn run_listener(self: Arc<Self>) -> Result<()> {
        let (tx, mut rx) = mpsc::channel(64);
        let transport = self.transport.clone();
        let listen = tokio::spawn(async move { transport.listen(tx).await });
        while let Some(event) = rx.recv().await {
            if let Err(err) = self.ingest(event).await {
                tracing::warn!(error = %err, "dropped inbound event");
            }
        }
        listen
            .await
            .map_err(|err| Error::Transport(err.to_string()))?
    }

    async fn ensure_reachable(&self, destination: &Destination) -> Result<()> {
        for handle in destination.handles() {
            if !self.transport.reachable(handle).await? {
                return Err(Error::Unreachable(handle.to_string()));
            }
        }
        Ok(())
    }
}
