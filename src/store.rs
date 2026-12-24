use crate::destination::Destination;
use crate::error::{Error, Result};
use crate::model::{ChatMessage, ChatSummary, DeliveryStatus};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplyTarget {
    pub destination: Destination,
    #[serde(default)]
    pub guid: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct DiskState {
    messages: Vec<ChatMessage>,
    notify_chats: Vec<i64>,
    reply_map: HashMap<String, ReplyTarget>,
    #[serde(default)]
    aliases: HashMap<String, String>,
    #[serde(default)]
    extra_allowed: Vec<i64>,
    #[serde(default)]
    groups: Vec<Destination>,
    #[serde(default)]
    last_health_alert: Option<String>,
}

pub struct Store {
    path: PathBuf,
    inner: Mutex<DiskState>,
}

impl Store {
    pub fn open(state_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(state_dir)?;
        let path = state_dir.join("store.json");
        let inner = if path.exists() {
            let raw = std::fs::read_to_string(&path)?;
            serde_json::from_str(&raw)?
        } else {
            DiskState::default()
        };
        Ok(Self {
            path,
            inner: Mutex::new(inner),
        })
    }

    pub async fn add_message(&self, message: ChatMessage) -> Result<()> {
        let mut inner = self.inner.lock().await;
        inner.messages.push(message);
        self.persist(&inner)
    }

    pub async fn chats(&self) -> Vec<ChatSummary> {
        let inner = self.inner.lock().await;
        let mut by_chat: HashMap<String, ChatSummary> = HashMap::new();
        for message in &inner.messages {
            by_chat
                .entry(message.chat_id.clone())
                .and_modify(|summary| {
                    summary.last_text = message.text.clone();
                    summary.last_at = message.created_at;
                    summary.message_count += 1;
                })
                .or_insert_with(|| ChatSummary {
                    chat_id: message.chat_id.clone(),
                    handle: message.handle.clone(),
                    last_text: message.text.clone(),
                    last_at: message.created_at,
                    message_count: 1,
                });
        }
        let mut chats: Vec<_> = by_chat.into_values().collect();
        chats.sort_by_key(|chat| std::cmp::Reverse(chat.last_at));
        chats
    }

    pub async fn history(&self, chat_id: &str) -> Vec<ChatMessage> {
        let inner = self.inner.lock().await;
        inner
            .messages
            .iter()
            .filter(|message| message.chat_id == chat_id)
            .cloned()
            .collect()
    }

    pub async fn update_status(
        &self,
        guid: &str,
        status: DeliveryStatus,
    ) -> Result<Option<ChatMessage>> {
        let mut inner = self.inner.lock().await;
        let mut updated = None;
        for message in &mut inner.messages {
            if message.guid.as_deref() == Some(guid) {
                message.status = status.clone();
                updated = Some(message.clone());
            }
        }
        if updated.is_some() {
            self.persist(&inner)?;
        }
        Ok(updated)
    }

    pub async fn remember_notify_chat(&self, chat_id: i64) -> Result<()> {
        let mut inner = self.inner.lock().await;
        if !inner.notify_chats.contains(&chat_id) {
            inner.notify_chats.push(chat_id);
            self.persist(&inner)?;
        }
        Ok(())
    }

    pub async fn notify_chats(&self) -> Vec<i64> {
        self.inner.lock().await.notify_chats.clone()
    }

    pub async fn remember_reply_target(
        &self,
        telegram_chat_id: i64,
        telegram_message_id: i64,
        destination: &Destination,
        guid: Option<String>,
    ) -> Result<()> {
        let mut inner = self.inner.lock().await;
        inner.reply_map.insert(
            reply_key(telegram_chat_id, telegram_message_id),
            ReplyTarget {
                destination: destination.clone(),
                guid,
            },
        );
        self.persist(&inner)
    }

    pub async fn reply_target(
        &self,
        telegram_chat_id: i64,
        telegram_message_id: i64,
    ) -> Option<ReplyTarget> {
        self.inner
            .lock()
            .await
            .reply_map
            .get(&reply_key(telegram_chat_id, telegram_message_id))
            .cloned()
    }

    pub async fn set_alias(&self, name: &str, destination: &str) -> Result<()> {
        let mut inner = self.inner.lock().await;
        inner.aliases.insert(
            name.trim().to_ascii_lowercase(),
            destination.trim().to_string(),
        );
        self.persist(&inner)
    }

    pub async fn resolve_alias(&self, name: &str) -> Option<String> {
        self.inner
            .lock()
            .await
            .aliases
            .get(&name.trim().to_ascii_lowercase())
            .cloned()
    }

    pub async fn aliases(&self) -> Vec<(String, String)> {
        let mut items: Vec<_> = self
            .inner
            .lock()
            .await
            .aliases
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        items.sort();
        items
    }

    pub async fn allow_user(&self, user_id: i64) -> Result<()> {
        let mut inner = self.inner.lock().await;
        if !inner.extra_allowed.contains(&user_id) {
            inner.extra_allowed.push(user_id);
            self.persist(&inner)?;
        }
        Ok(())
    }

    pub async fn extra_allowed(&self) -> Vec<i64> {
        self.inner.lock().await.extra_allowed.clone()
    }

    pub async fn remember_group(&self, destination: &Destination) -> Result<()> {
        if !destination.is_group() {
            return Ok(());
        }
        let mut inner = self.inner.lock().await;
        if !inner
            .groups
            .iter()
            .any(|group| group.chat_id() == destination.chat_id())
        {
            inner.groups.push(destination.clone());
            self.persist(&inner)?;
        }
        Ok(())
    }

    pub async fn groups_for(&self, handle: &crate::handle::Handle) -> Vec<Destination> {
        self.inner
            .lock()
            .await
            .groups
            .iter()
            .filter(|group| group.contains(handle))
            .cloned()
            .collect()
    }

    pub async fn should_alert(&self, key: &str) -> Result<bool> {
        let mut inner = self.inner.lock().await;
        if inner.last_health_alert.as_deref() == Some(key) {
            return Ok(false);
        }
        inner.last_health_alert = Some(key.to_string());
        self.persist(&inner)?;
        Ok(true)
    }

    fn persist(&self, inner: &DiskState) -> Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        let raw = serde_json::to_vec_pretty(inner)?;
        std::fs::write(&tmp, raw)?;
        std::fs::rename(&tmp, &self.path).map_err(|err| Error::Storage(err.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

fn reply_key(chat_id: i64, message_id: i64) -> String {
    format!("{chat_id}:{message_id}")
}
