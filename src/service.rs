use crate::error::{Error, Result};
use crate::handle::Handle;
use crate::model::{BackendEvent, ChatMessage, Direction, HealthStatus};
use crate::store::Store;
use crate::transport::{validate_text, InboundText, Transport};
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

    pub fn transport_name(&self) -> &'static str {
        self.transport.name()
    }

    pub async fn health(&self) -> HealthStatus {
        let mut status = self.transport.health().await;
        status.telegram_configured = self.telegram_configured;
        status
    }

    pub async fn send(&self, raw_handle: &str, text: &str) -> Result<ChatMessage> {
        let handle = Handle::parse(raw_handle)?;
        let text = validate_text(text)?.to_string();
        if !self.transport.reachable(&handle).await? {
            return Err(Error::Unreachable(handle.to_string()));
        }
        self.transport.send_text(&handle, &text).await?;
        let message = ChatMessage::new(handle, Direction::Outbound, text);
        self.store.add_message(message.clone()).await?;
        let _ = self.events.send(BackendEvent::Message {
            message: message.clone(),
        });
        Ok(message)
    }

    pub async fn ingest(&self, inbound: InboundText) -> Result<ChatMessage> {
        let text = inbound.text.trim();
        if text.is_empty() {
            return Err(Error::InvalidMessage("inbound text is empty".into()));
        }
        let message = ChatMessage::new(inbound.handle, Direction::Inbound, text);
        self.store.add_message(message.clone()).await?;
        let _ = self.events.send(BackendEvent::Message {
            message: message.clone(),
        });
        Ok(message)
    }

    pub async fn run_listener(self: Arc<Self>) -> Result<()> {
        let (tx, mut rx) = mpsc::channel(64);
        let transport = self.transport.clone();
        let listen = tokio::spawn(async move { transport.listen(tx).await });
        while let Some(inbound) = rx.recv().await {
            if let Err(err) = self.ingest(inbound).await {
                tracing::warn!(error = %err, "dropped inbound message");
            }
        }
        listen
            .await
            .map_err(|err| Error::Transport(err.to_string()))?
    }
}
