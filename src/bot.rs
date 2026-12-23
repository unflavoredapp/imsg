use crate::error::{Error, Result};
use crate::handle::Handle;
use crate::service::Service;
use crate::store::Store;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct IncomingTelegram {
    pub user_id: i64,
    pub chat_id: i64,
    #[allow(dead_code)]
    pub message_id: i64,
    pub text: String,
    pub reply_to_message_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotAction {
    Ignore,
    Reply(String),
}

pub struct BotEngine {
    service: Arc<Service>,
    store: Arc<Store>,
    allowed_user_ids: HashSet<i64>,
}

impl BotEngine {
    pub fn new(service: Arc<Service>, store: Arc<Store>, allowed_user_ids: HashSet<i64>) -> Self {
        Self {
            service,
            store,
            allowed_user_ids,
        }
    }

    pub fn allowed(&self, user_id: i64) -> bool {
        self.allowed_user_ids.contains(&user_id)
    }

    pub async fn handle(&self, incoming: IncomingTelegram) -> Result<BotAction> {
        if !self.allowed(incoming.user_id) {
            return Ok(BotAction::Ignore);
        }
        self.store.remember_notify_chat(incoming.chat_id).await?;

        let text = incoming.text.trim();
        if text.is_empty() {
            return Ok(BotAction::Reply(help_text()));
        }

        if let Some(reply_to) = incoming.reply_to_message_id {
            if !text.starts_with('/') {
                if let Some(handle) = self.store.reply_target(incoming.chat_id, reply_to).await {
                    return self.send_and_ack(&handle, text).await;
                }
            }
        }

        if text == "/start" || text == "/help" {
            return Ok(BotAction::Reply(help_text()));
        }
        if text == "/health" {
            let health = self.service.health().await;
            let state = if health.ok { "ok" } else { "degraded" };
            return Ok(BotAction::Reply(format!(
                "health: {state}\ntransport: {}\n{}",
                health.transport, health.detail
            )));
        }
        if text == "/chats" {
            let chats = self.store.chats().await;
            if chats.is_empty() {
                return Ok(BotAction::Reply("no chats yet".into()));
            }
            let lines = chats
                .into_iter()
                .take(20)
                .map(|chat| format!("{} — {}", chat.handle, chat.last_text))
                .collect::<Vec<_>>()
                .join("\n");
            return Ok(BotAction::Reply(lines));
        }
        if let Some(rest) = text.strip_prefix("/send") {
            return self.handle_send(rest.trim()).await;
        }
        if text.starts_with('/') {
            return Ok(BotAction::Reply(
                "unknown command. send /help for usage.".into(),
            ));
        }

        Ok(BotAction::Reply(
            "reply to a forwarded iMessage, or use /send <phone-or-email> <text>".into(),
        ))
    }

    async fn handle_send(&self, rest: &str) -> Result<BotAction> {
        let Some((raw_handle, text)) = rest.split_once(char::is_whitespace) else {
            return Ok(BotAction::Reply(
                "usage: /send <phone-or-email> <text>".into(),
            ));
        };
        let handle = match Handle::parse(raw_handle) {
            Ok(handle) => handle,
            Err(err) => return Ok(BotAction::Reply(err.to_string())),
        };
        self.send_and_ack(&handle, text.trim()).await
    }

    async fn send_and_ack(&self, handle: &Handle, text: &str) -> Result<BotAction> {
        match self.service.send(&handle.to_string(), text).await {
            Ok(_) => Ok(BotAction::Reply(format!("sent to {handle}"))),
            Err(err) => Ok(BotAction::Reply(err.to_string())),
        }
    }

    pub fn format_inbound(handle: &Handle, text: &str) -> String {
        format!("iMessage from {handle}\n{text}")
    }
}

pub fn help_text() -> String {
    [
        "Private iMessage bot.",
        "/send +15551234567 hello",
        "/send alice@example.com hello",
        "Reply to a forwarded iMessage to answer that number or email.",
        "/chats",
        "/health",
    ]
    .join("\n")
}

pub fn telegram_error(err: impl std::fmt::Display) -> Error {
    Error::Telegram(err.to_string())
}
