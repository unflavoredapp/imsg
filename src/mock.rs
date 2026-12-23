use crate::error::Result;
use crate::handle::Handle;
use crate::model::HealthStatus;
use crate::transport::{InboundText, Transport};
use async_trait::async_trait;
use std::collections::HashSet;
use tokio::sync::{mpsc, Mutex};

/// Offline transport used for local development and tests.
pub struct MockTransport {
    unreachable: Mutex<HashSet<String>>,
    inbound_rx: Mutex<Option<mpsc::Receiver<InboundText>>>,
    inbound_tx: mpsc::Sender<InboundText>,
    sent: Mutex<Vec<(Handle, String)>>,
}

impl MockTransport {
    pub fn new() -> Self {
        let (inbound_tx, inbound_rx) = mpsc::channel(64);
        Self {
            unreachable: Mutex::new(HashSet::new()),
            inbound_rx: Mutex::new(Some(inbound_rx)),
            inbound_tx,
            sent: Mutex::new(Vec::new()),
        }
    }

    pub async fn inject(&self, inbound: InboundText) -> Result<()> {
        self.inbound_tx
            .send(inbound)
            .await
            .map_err(|err| crate::error::Error::Transport(err.to_string()))
    }

    pub async fn sent(&self) -> Vec<(Handle, String)> {
        self.sent.lock().await.clone()
    }

    pub async fn mark_unreachable(&self, handle: &Handle) {
        self.unreachable.lock().await.insert(handle.chat_id());
    }
}

impl Default for MockTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Transport for MockTransport {
    fn name(&self) -> &'static str {
        "mock"
    }

    async fn health(&self) -> HealthStatus {
        HealthStatus {
            ok: true,
            transport: self.name().into(),
            detail: "mock transport is ready".into(),
            telegram_configured: false,
        }
    }

    async fn reachable(&self, handle: &Handle) -> Result<bool> {
        Ok(!self.unreachable.lock().await.contains(&handle.chat_id()))
    }

    async fn send_text(&self, handle: &Handle, text: &str) -> Result<()> {
        if !self.reachable(handle).await? {
            return Err(crate::error::Error::Unreachable(handle.to_string()));
        }
        self.sent
            .lock()
            .await
            .push((handle.clone(), text.to_string()));
        Ok(())
    }

    async fn listen(&self, tx: mpsc::Sender<InboundText>) -> Result<()> {
        let mut rx = self.inbound_rx.lock().await.take().ok_or_else(|| {
            crate::error::Error::Transport("mock listener already started".into())
        })?;
        while let Some(event) = rx.recv().await {
            if tx.send(event).await.is_err() {
                break;
            }
        }
        Ok(())
    }
}
