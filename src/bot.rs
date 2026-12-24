use crate::destination::Destination;
use crate::error::{Error, Result};
use crate::service::Service;
use crate::store::Store;
use crate::transport::reaction_code;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct IncomingTelegram {
    pub user_id: i64,
    pub chat_id: i64,
    pub message_id: i64,
    pub text: String,
    pub reply_to_message_id: Option<i64>,
    pub attachment_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotAction {
    Ignore,
    Reply(String),
    Welcome { text: String, show_connect: bool },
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

    pub async fn allowed(&self, user_id: i64) -> bool {
        self.allowed_user_ids.contains(&user_id)
            || self.store.extra_allowed().await.contains(&user_id)
    }

    pub async fn handle(&self, incoming: IncomingTelegram) -> Result<BotAction> {
        if !self.allowed(incoming.user_id).await {
            return Ok(BotAction::Ignore);
        }
        self.store.remember_notify_chat(incoming.chat_id).await?;

        let text = incoming.text.trim();
        if let Some(path) = incoming.attachment_path.as_ref() {
            return self.handle_attachment(&incoming, path, text).await;
        }
        if text.is_empty() {
            return Ok(BotAction::Reply(help_text()));
        }

        if let Some(reply_to) = incoming.reply_to_message_id {
            if let Some(action) = self.handle_reply(&incoming, reply_to, text).await? {
                return Ok(action);
            }
        }

        if text == "/start" {
            return self.welcome().await;
        }
        if text == "/help" {
            return Ok(BotAction::Reply(help_text()));
        }
        if text == "/health" {
            return Ok(BotAction::Reply(self.health_text().await));
        }
        if text == "/chats" {
            return Ok(BotAction::Reply(self.chats_text().await));
        }
        if text == "/aliases" {
            let aliases = self.store.aliases().await;
            if aliases.is_empty() {
                return Ok(BotAction::Reply("no aliases saved".into()));
            }
            return Ok(BotAction::Reply(
                aliases
                    .into_iter()
                    .map(|(name, value)| format!("{name} -> {value}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        if let Some(rest) = text.strip_prefix("/alias ") {
            return self.handle_alias(rest).await;
        }
        if let Some(rest) = text.strip_prefix("/history ") {
            return self.handle_history(rest.trim()).await;
        }
        if let Some(rest) = text.strip_prefix("/send ") {
            return self.handle_send(rest.trim()).await;
        }
        if let Some(rest) = text.strip_prefix("/group ") {
            return self.handle_send(rest.trim()).await;
        }
        if let Some(rest) = text.strip_prefix("/allow ") {
            return self.handle_allow(rest.trim()).await;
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

    async fn handle_attachment(
        &self,
        incoming: &IncomingTelegram,
        path: &std::path::Path,
        caption: &str,
    ) -> Result<BotAction> {
        let destination = if let Some(reply_to) = incoming.reply_to_message_id {
            self.store
                .reply_target(incoming.chat_id, reply_to)
                .await
                .map(|target| target.destination)
        } else if let Some(rest) = caption
            .strip_prefix("/send ")
            .or_else(|| caption.strip_prefix("/group "))
        {
            let (raw, _) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            Some(self.service.resolve_destination(raw).await?)
        } else {
            None
        };
        let Some(destination) = destination else {
            return Ok(BotAction::Reply(
                "reply to a forwarded iMessage with the file, or caption it with /send <handle>"
                    .into(),
            ));
        };
        match self
            .service
            .send_file(&destination.to_string(), path, Some(caption))
            .await
        {
            Ok(_) => Ok(BotAction::Reply(format!("sent file to {destination}"))),
            Err(err) => Ok(BotAction::Reply(err.to_string())),
        }
    }

    async fn handle_reply(
        &self,
        incoming: &IncomingTelegram,
        reply_to: i64,
        text: &str,
    ) -> Result<Option<BotAction>> {
        let Some(target) = self.store.reply_target(incoming.chat_id, reply_to).await else {
            return Ok(None);
        };
        if let Some(kind) = text.strip_prefix("/react ") {
            let Some(guid) = target.guid.as_deref() else {
                return Ok(Some(BotAction::Reply(
                    "that message has no iMessage id to react to".into(),
                )));
            };
            let code = reaction_code(kind).unwrap_or("2000");
            return Ok(Some(
                match self.service.react(&target.destination, guid, code).await {
                    Ok(()) => BotAction::Reply(format!("reacted to {}", target.destination)),
                    Err(err) => BotAction::Reply(err.to_string()),
                },
            ));
        }
        if let Some(new_text) = text.strip_prefix("/edit ") {
            let Some(guid) = target.guid.as_deref() else {
                return Ok(Some(BotAction::Reply(
                    "that message has no iMessage id to edit".into(),
                )));
            };
            return Ok(Some(
                match self.service.edit(&target.destination, guid, new_text).await {
                    Ok(()) => BotAction::Reply("edited".into()),
                    Err(err) => BotAction::Reply(err.to_string()),
                },
            ));
        }
        if text == "/unsend" {
            let Some(guid) = target.guid.as_deref() else {
                return Ok(Some(BotAction::Reply(
                    "that message has no iMessage id to unsend".into(),
                )));
            };
            return Ok(Some(
                match self.service.unsend(&target.destination, guid).await {
                    Ok(()) => BotAction::Reply("unsent".into()),
                    Err(err) => BotAction::Reply(err.to_string()),
                },
            ));
        }
        if text.starts_with('/') {
            return Ok(None);
        }
        Ok(Some(self.send_and_ack(&target.destination, text).await?))
    }

    async fn handle_send(&self, rest: &str) -> Result<BotAction> {
        let Some((raw, text)) = rest.split_once(char::is_whitespace) else {
            return Ok(BotAction::Reply(
                "usage: /send <phone-email-alias-or-group> <text>".into(),
            ));
        };
        let destination = match self.service.resolve_destination(raw).await {
            Ok(destination) => destination,
            Err(err) => return Ok(BotAction::Reply(err.to_string())),
        };
        self.send_and_ack(&destination, text.trim()).await
    }

    async fn handle_alias(&self, rest: &str) -> Result<BotAction> {
        let Some((name, value)) = rest.split_once(char::is_whitespace) else {
            return Ok(BotAction::Reply(
                "usage: /alias <name> <phone-email-or-group>".into(),
            ));
        };
        let destination = Destination::parse(value)?;
        self.store.set_alias(name, &destination.to_string()).await?;
        Ok(BotAction::Reply(format!("saved alias {name}")))
    }

    async fn handle_history(&self, raw: &str) -> Result<BotAction> {
        let destination = self.service.resolve_destination(raw).await?;
        let history = self.store.history(&destination.chat_id()).await;
        if history.is_empty() {
            return Ok(BotAction::Reply("no local history for that chat".into()));
        }
        let lines = history
            .iter()
            .rev()
            .take(15)
            .rev()
            .map(|message| {
                let who = match message.direction {
                    crate::model::Direction::Inbound => message.handle.to_string(),
                    crate::model::Direction::Outbound => "you".into(),
                };
                format!("{who}: {}", message.text)
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(BotAction::Reply(lines))
    }

    async fn handle_allow(&self, raw: &str) -> Result<BotAction> {
        let user_id = raw
            .parse::<i64>()
            .map_err(|_| Error::InvalidMessage("usage: /allow <telegram-user-id>".into()))?;
        self.store.allow_user(user_id).await?;
        Ok(BotAction::Reply(format!("allowed telegram user {user_id}")))
    }

    async fn send_and_ack(&self, destination: &Destination, text: &str) -> Result<BotAction> {
        match self.service.send(&destination.to_string(), text).await {
            Ok(message) => {
                let status = match message.status {
                    crate::model::DeliveryStatus::Sent => "sent",
                    _ => "queued",
                };
                Ok(BotAction::Reply(format!("{status} to {destination}")))
            }
            Err(err) => Ok(BotAction::Reply(err.to_string())),
        }
    }

    pub async fn welcome(&self) -> Result<BotAction> {
        let health = self.service.health().await;
        if health.ok {
            Ok(BotAction::Welcome {
                text: registered_welcome(),
                show_connect: false,
            })
        } else {
            Ok(BotAction::Welcome {
                text: connect_welcome(),
                show_connect: true,
            })
        }
    }

    pub async fn connect_account(&self) -> Result<BotAction> {
        let health = self.service.health().await;
        if health.ok {
            Ok(BotAction::Welcome {
                text: registered_welcome(),
                show_connect: false,
            })
        } else {
            Ok(BotAction::Reply(format!(
                "Apple Account is not connected yet.\n\n{}",
                health.detail
            )))
        }
    }

    async fn health_text(&self) -> String {
        let health = self.service.health().await;
        let state = if health.ok { "ok" } else { "degraded" };
        let renewal = health
            .registration_days_left
            .map(|days| format!("\nregistration days left: {days}"))
            .unwrap_or_default();
        format!(
            "health: {state}\ntransport: {}\n{}{renewal}",
            health.transport, health.detail
        )
    }

    async fn chats_text(&self) -> String {
        let chats = self.store.chats().await;
        if chats.is_empty() {
            return "no chats yet".into();
        }
        chats
            .into_iter()
            .take(20)
            .map(|chat| format!("{} — {}", chat.chat_id, chat.last_text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn format_inbound(destination: &Destination, sender: &str, text: &str) -> String {
        if destination.is_group() {
            format!("iMessage group {}\n{sender}: {text}", destination)
        } else {
            format!("iMessage from {sender}\n{text}")
        }
    }
}

pub fn connect_welcome() -> String {
    "Welcome to iMsgAgent\n\nConnect your Apple Account".into()
}

pub fn registered_welcome() -> String {
    [
        "Welcome to iMsgAgent",
        "",
        "✓ iMessage enabled",
        "✓ Telegram inbox enabled",
        "✓ Delivery tracking enabled",
        "✓ Attachments enabled",
    ]
    .join("\n")
}

pub fn help_text() -> String {
    [
        "Private iMessage bot.",
        "/send +15551234567 hello",
        "/send alice@example.com hello",
        "/group alice@example.com,+15551234567 hello",
        "/history alice@example.com",
        "/alias mom +15551234567",
        "Reply to a forwarded iMessage to answer it.",
        "Reply with /react love, /edit text, or /unsend.",
        "Send a photo or file as a reply to forward it.",
        "/chats",
        "/aliases",
        "/health",
        "/allow <telegram-user-id>",
    ]
    .join("\n")
}

pub fn telegram_error(err: impl std::fmt::Display) -> Error {
    Error::Telegram(err.to_string())
}
