use crate::destination::Destination;
use crate::handle::Handle;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Inbound,
    Outbound,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    #[default]
    Received,
    Sent,
    Delivered,
    Read,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub chat_id: String,
    pub handle: Handle,
    #[serde(default)]
    pub destination: Option<Destination>,
    pub direction: Direction,
    pub text: String,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub guid: Option<String>,
    #[serde(default)]
    pub status: DeliveryStatus,
    #[serde(default)]
    pub attachments: Vec<String>,
}

impl ChatMessage {
    pub fn new(destination: Destination, direction: Direction, text: impl Into<String>) -> Self {
        let handle = destination.primary().clone();
        let status = if matches!(direction, Direction::Inbound) {
            DeliveryStatus::Received
        } else {
            DeliveryStatus::Sent
        };
        Self {
            id: Uuid::new_v4().to_string(),
            chat_id: destination.chat_id(),
            handle,
            destination: Some(destination),
            direction,
            text: text.into(),
            created_at: Utc::now(),
            guid: None,
            status,
            attachments: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatSummary {
    pub chat_id: String,
    pub handle: Handle,
    pub last_text: String,
    pub last_at: DateTime<Utc>,
    pub message_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BackendEvent {
    Message {
        message: ChatMessage,
    },
    Status {
        guid: String,
        status: DeliveryStatus,
        from: Option<String>,
    },
    Notice {
        text: String,
    },
    Health {
        status: HealthStatus,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthStatus {
    pub ok: bool,
    pub transport: String,
    pub detail: String,
    pub telegram_configured: bool,
    #[serde(default)]
    pub registration_days_left: Option<u64>,
}
