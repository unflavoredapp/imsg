use crate::bot::{telegram_error, BotAction, BotEngine, IncomingTelegram};
use crate::destination::Destination;
use crate::error::{Error, Result};
use crate::model::{BackendEvent, DeliveryStatus};
use crate::service::Service;
use reqwest::multipart::{Form, Part};
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub struct TelegramRuntime {
    client: Client,
    token: String,
    engine: Arc<BotEngine>,
    service: Arc<Service>,
    download_dir: PathBuf,
}

impl TelegramRuntime {
    pub fn new(
        token: String,
        engine: Arc<BotEngine>,
        service: Arc<Service>,
        download_dir: PathBuf,
    ) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(40))
            .build()
            .map_err(telegram_error)?;
        std::fs::create_dir_all(&download_dir)?;
        Ok(Self {
            client,
            token,
            engine,
            service,
            download_dir,
        })
    }

    pub async fn run(self: Arc<Self>) -> Result<()> {
        let poll = self.clone();
        let forward = self.clone();
        tokio::select! {
            result = poll.poll_updates() => result,
            result = forward.forward_events() => result,
        }
    }

    pub async fn watch_setup(self: Arc<Self>) -> Result<()> {
        loop {
            let health = self.service.health().await;
            let key = if !health.ok {
                Some(format!("down:{}", health.detail))
            } else if health.registration_days_left.unwrap_or(u64::MAX) <= 14 {
                Some(format!(
                    "renew:{}",
                    health.registration_days_left.unwrap_or(0)
                ))
            } else {
                None
            };
            if let Some(key) = key {
                if self.service.store().should_alert(&key).await? {
                    let text = if health.ok {
                        format!(
                            "iMessage registration expires in {} days. Plan the next Mac signing step.",
                            health.registration_days_left.unwrap_or(0)
                        )
                    } else {
                        format!("iMessage setup needs attention.\n{}", health.detail)
                    };
                    self.broadcast(&text).await?;
                }
            }
            tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        }
    }

    async fn poll_updates(&self) -> Result<()> {
        let mut offset = 0i64;
        loop {
            let updates = self.get_updates(offset).await?;
            for update in updates {
                offset = update.update_id + 1;
                if let Some(message) = update.message {
                    self.handle_message(message).await?;
                }
                if let Some(callback) = update.callback_query {
                    self.handle_callback(callback).await?;
                }
            }
        }
    }

    async fn forward_events(&self) -> Result<()> {
        let mut events = self.service.subscribe();
        loop {
            match events.recv().await {
                Ok(BackendEvent::Message { message })
                    if message.direction == crate::model::Direction::Inbound =>
                {
                    let destination = message
                        .destination
                        .clone()
                        .unwrap_or_else(|| Destination::direct(message.handle.clone()));
                    let text = BotEngine::format_inbound(
                        &destination,
                        &message.handle.to_string(),
                        &message.text,
                    );
                    for chat_id in self.service.store().notify_chats().await {
                        if let Ok(sent_id) = self.send_message(chat_id, &text, None).await {
                            self.service
                                .store()
                                .remember_reply_target(
                                    chat_id,
                                    sent_id,
                                    &destination,
                                    message.guid.clone(),
                                )
                                .await?;
                        }
                        for attachment in &message.attachments {
                            let _ = self.send_local_file(chat_id, Path::new(attachment)).await;
                        }
                    }
                }
                Ok(BackendEvent::Status { guid, status, from }) => {
                    let label = match status {
                        DeliveryStatus::Delivered => "delivered",
                        DeliveryStatus::Read => "read",
                        DeliveryStatus::Failed => "failed",
                        DeliveryStatus::Sent => "sent",
                        DeliveryStatus::Received => "received",
                    };
                    let who = from.unwrap_or_else(|| "recipient".into());
                    self.broadcast(&format!("{label}: {who} ({guid})")).await?;
                }
                Ok(BackendEvent::Notice { text }) => {
                    self.broadcast(&text).await?;
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    return Err(Error::Telegram("event stream closed".into()));
                }
            }
        }
    }

    async fn handle_message(&self, message: TelegramMessage) -> Result<()> {
        let Some(user) = message.from.clone() else {
            return Ok(());
        };
        let attachment_path = self.download_attachment(&message).await?;
        let text = message
            .text
            .clone()
            .or(message.caption.clone())
            .unwrap_or_default();
        if text.is_empty() && attachment_path.is_none() {
            if self.engine.allowed(user.id).await {
                let _ = self
                    .send_message(
                        message.chat.id,
                        "send text, a photo, or a file.",
                        Some(message.message_id),
                    )
                    .await;
            }
            return Ok(());
        }
        let action = self
            .engine
            .handle(IncomingTelegram {
                user_id: user.id,
                chat_id: message.chat.id,
                message_id: message.message_id,
                text,
                reply_to_message_id: message.reply_to_message.map(|reply| reply.message_id),
                attachment_path,
            })
            .await?;
        self.dispatch_action(message.chat.id, Some(message.message_id), action)
            .await
    }

    async fn handle_callback(&self, callback: TelegramCallback) -> Result<()> {
        let Some(user) = callback.from else {
            return Ok(());
        };
        self.answer_callback(&callback.id).await?;
        if !self.engine.allowed(user.id).await {
            return Ok(());
        }
        let Some(chat) = callback.message.as_ref().map(|message| message.chat.id) else {
            return Ok(());
        };
        if callback.data.as_deref() == Some("connect_account") {
            let action = self.engine.connect_account().await?;
            self.dispatch_action(chat, None, action).await?;
        }
        Ok(())
    }

    async fn dispatch_action(
        &self,
        chat_id: i64,
        reply_to: Option<i64>,
        action: BotAction,
    ) -> Result<()> {
        match action {
            BotAction::Ignore => {}
            BotAction::Reply(reply) => {
                let sent_id = self.send_message(chat_id, &reply, reply_to).await?;
                if let Some(target) = self.reply_destination_from_text(&reply).await {
                    self.service
                        .store()
                        .remember_reply_target(chat_id, sent_id, &target, None)
                        .await?;
                }
            }
            BotAction::Welcome { text, show_connect } => {
                self.send_welcome(chat_id, &text, show_connect, reply_to)
                    .await?;
            }
        }
        Ok(())
    }

    async fn reply_destination_from_text(&self, reply: &str) -> Option<Destination> {
        let raw = reply
            .strip_prefix("sent to ")
            .or_else(|| reply.strip_prefix("sent file to "))?;
        self.service.resolve_destination(raw).await.ok()
    }

    async fn broadcast(&self, text: &str) -> Result<()> {
        for chat_id in self.service.store().notify_chats().await {
            let _ = self.send_message(chat_id, text, None).await;
        }
        Ok(())
    }

    async fn download_attachment(&self, message: &TelegramMessage) -> Result<Option<PathBuf>> {
        let file_id = message
            .document
            .as_ref()
            .map(|doc| doc.file_id.clone())
            .or_else(|| {
                message
                    .photo
                    .as_ref()
                    .and_then(|photos| photos.last())
                    .map(|photo| photo.file_id.clone())
            });
        let Some(file_id) = file_id else {
            return Ok(None);
        };
        let file: TelegramResponse<TelegramFile> = self
            .client
            .get(self.method("getFile"))
            .query(&[("file_id", file_id)])
            .send()
            .await
            .map_err(telegram_error)?
            .json()
            .await
            .map_err(telegram_error)?;
        let Some(path) = file.result.and_then(|item| item.file_path) else {
            return Ok(None);
        };
        let bytes = self
            .client
            .get(format!(
                "https://api.telegram.org/file/bot{}/{}",
                self.token, path
            ))
            .send()
            .await
            .map_err(telegram_error)?
            .bytes()
            .await
            .map_err(telegram_error)?;
        let name = Path::new(&path)
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("attachment");
        let out = self
            .download_dir
            .join(format!("{}-{name}", message.message_id));
        std::fs::write(&out, bytes)?;
        Ok(Some(out))
    }

    async fn send_local_file(&self, chat_id: i64, path: &Path) -> Result<()> {
        let bytes = std::fs::read(path)?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("attachment");
        let part = Part::bytes(bytes).file_name(name.to_string());
        let form = Form::new()
            .text("chat_id", chat_id.to_string())
            .part("document", part);
        let response = self
            .client
            .post(self.method("sendDocument"))
            .multipart(form)
            .send()
            .await
            .map_err(telegram_error)?;
        let body: TelegramResponse<TelegramMessage> =
            response.json().await.map_err(telegram_error)?;
        if body.ok {
            Ok(())
        } else {
            Err(Error::Telegram(
                body.description
                    .unwrap_or_else(|| "sendDocument failed".into()),
            ))
        }
    }

    async fn get_updates(&self, offset: i64) -> Result<Vec<TelegramUpdate>> {
        let response = self
            .client
            .get(self.method("getUpdates"))
            .query(&[
                ("timeout", "25".to_string()),
                ("offset", offset.to_string()),
                (
                    "allowed_updates",
                    "[\"message\",\"callback_query\"]".to_string(),
                ),
            ])
            .send()
            .await
            .map_err(telegram_error)?;
        let body: TelegramResponse<Vec<TelegramUpdate>> =
            response.json().await.map_err(telegram_error)?;
        if body.ok {
            Ok(body.result.unwrap_or_default())
        } else {
            Err(Error::Telegram(
                body.description
                    .unwrap_or_else(|| "getUpdates failed".into()),
            ))
        }
    }

    async fn send_welcome(
        &self,
        chat_id: i64,
        text: &str,
        show_connect: bool,
        reply_to: Option<i64>,
    ) -> Result<i64> {
        let mut payload = json!({
            "chat_id": chat_id,
            "text": text,
        });
        if let Some(reply_to) = reply_to {
            payload["reply_to_message_id"] = json!(reply_to);
        }
        if show_connect {
            payload["reply_markup"] = json!({
                "inline_keyboard": [[{
                    "text": "Connect Account",
                    "callback_data": "connect_account"
                }]]
            });
        }
        self.post_message(payload).await
    }

    async fn answer_callback(&self, callback_id: &str) -> Result<()> {
        let response = self
            .client
            .post(self.method("answerCallbackQuery"))
            .json(&json!({ "callback_query_id": callback_id }))
            .send()
            .await
            .map_err(telegram_error)?;
        let body: TelegramResponse<bool> = response.json().await.map_err(telegram_error)?;
        if body.ok {
            Ok(())
        } else {
            Err(Error::Telegram(
                body.description
                    .unwrap_or_else(|| "answerCallbackQuery failed".into()),
            ))
        }
    }

    async fn send_message(&self, chat_id: i64, text: &str, reply_to: Option<i64>) -> Result<i64> {
        let mut payload = json!({
            "chat_id": chat_id,
            "text": text,
        });
        if let Some(reply_to) = reply_to {
            payload["reply_to_message_id"] = json!(reply_to);
        }
        self.post_message(payload).await
    }

    async fn post_message(&self, payload: serde_json::Value) -> Result<i64> {
        let response = self
            .client
            .post(self.method("sendMessage"))
            .json(&payload)
            .send()
            .await
            .map_err(telegram_error)?;
        let body: TelegramResponse<TelegramMessage> =
            response.json().await.map_err(telegram_error)?;
        if body.ok {
            body.result
                .map(|message| message.message_id)
                .ok_or_else(|| Error::Telegram("sendMessage returned no message".into()))
        } else {
            Err(Error::Telegram(
                body.description
                    .unwrap_or_else(|| "sendMessage failed".into()),
            ))
        }
    }

    fn method(&self, name: &str) -> String {
        format!("https://api.telegram.org/bot{}/{name}", self.token)
    }
}

#[derive(Debug, Deserialize)]
struct TelegramResponse<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TelegramUpdate {
    update_id: i64,
    message: Option<TelegramMessage>,
    callback_query: Option<TelegramCallback>,
}

#[derive(Debug, Deserialize)]
struct TelegramCallback {
    id: String,
    from: Option<TelegramUser>,
    data: Option<String>,
    message: Option<TelegramMessage>,
}

#[derive(Clone, Debug, Deserialize)]
struct TelegramMessage {
    message_id: i64,
    chat: TelegramChat,
    from: Option<TelegramUser>,
    text: Option<String>,
    caption: Option<String>,
    photo: Option<Vec<TelegramPhoto>>,
    document: Option<TelegramDocument>,
    reply_to_message: Option<Box<TelegramMessage>>,
}

#[derive(Clone, Debug, Deserialize)]
struct TelegramPhoto {
    file_id: String,
}

#[derive(Clone, Debug, Deserialize)]
struct TelegramDocument {
    file_id: String,
}

#[derive(Clone, Debug, Deserialize)]
struct TelegramChat {
    id: i64,
}

#[derive(Clone, Debug, Deserialize)]
struct TelegramUser {
    id: i64,
}

#[derive(Debug, Deserialize)]
struct TelegramFile {
    file_path: Option<String>,
}
