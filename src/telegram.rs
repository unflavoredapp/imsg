use crate::bot::{telegram_error, BotAction, BotEngine, IncomingTelegram};
use crate::error::{Error, Result};
use crate::model::BackendEvent;
use crate::service::Service;
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

pub struct TelegramRuntime {
    client: Client,
    token: String,
    engine: Arc<BotEngine>,
    service: Arc<Service>,
}

impl TelegramRuntime {
    pub fn new(token: String, engine: Arc<BotEngine>, service: Arc<Service>) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(40))
            .build()
            .map_err(telegram_error)?;
        Ok(Self {
            client,
            token,
            engine,
            service,
        })
    }

    pub async fn run(self: Arc<Self>) -> Result<()> {
        let poll = self.clone();
        let forward = self.clone();
        tokio::select! {
            result = poll.poll_updates() => result,
            result = forward.forward_inbound() => result,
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
            }
        }
    }

    async fn forward_inbound(&self) -> Result<()> {
        let mut events = self.service.subscribe();
        loop {
            match events.recv().await {
                Ok(BackendEvent::Message { message })
                    if message.direction == crate::model::Direction::Inbound =>
                {
                    let chats = self.service.store().notify_chats().await;
                    let text = BotEngine::format_inbound(&message.handle, &message.text);
                    for chat_id in chats {
                        if let Ok(sent_id) = self.send_message(chat_id, &text, None).await {
                            self.service
                                .store()
                                .remember_reply_target(chat_id, sent_id, &message.handle)
                                .await?;
                        }
                    }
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
        let Some(user) = message.from else {
            return Ok(());
        };
        let Some(text) = message.text else {
            if self.engine.allowed(user.id) {
                let _ = self
                    .send_message(
                        message.chat.id,
                        "send text, a phone number, or an email.",
                        Some(message.message_id),
                    )
                    .await;
            }
            return Ok(());
        };
        let action = self
            .engine
            .handle(IncomingTelegram {
                user_id: user.id,
                chat_id: message.chat.id,
                message_id: message.message_id,
                text,
                reply_to_message_id: message.reply_to_message.map(|reply| reply.message_id),
            })
            .await?;
        if let BotAction::Reply(reply) = action {
            self.send_message(message.chat.id, &reply, Some(message.message_id))
                .await?;
        }
        Ok(())
    }

    async fn get_updates(&self, offset: i64) -> Result<Vec<TelegramUpdate>> {
        let response = self
            .client
            .get(self.method("getUpdates"))
            .query(&[
                ("timeout", "25".to_string()),
                ("offset", offset.to_string()),
                ("allowed_updates", "[\"message\"]".to_string()),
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

    async fn send_message(&self, chat_id: i64, text: &str, reply_to: Option<i64>) -> Result<i64> {
        let mut payload = json!({
            "chat_id": chat_id,
            "text": text,
        });
        if let Some(reply_to) = reply_to {
            payload["reply_to_message_id"] = json!(reply_to);
        }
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
}

#[derive(Debug, Deserialize)]
struct TelegramMessage {
    message_id: i64,
    chat: TelegramChat,
    from: Option<TelegramUser>,
    text: Option<String>,
    reply_to_message: Option<Box<TelegramMessage>>,
}

#[derive(Debug, Deserialize)]
struct TelegramChat {
    id: i64,
}

#[derive(Debug, Deserialize)]
struct TelegramUser {
    id: i64,
}
