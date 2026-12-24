use crate::error::Error;
use crate::service::Service;
use axum::extract::{Path, Request, State};
use axum::http::{header::AUTHORIZATION, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Html;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use std::convert::Infallible;
use std::sync::Arc;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

#[derive(Clone)]
pub struct ApiState {
    pub service: Arc<Service>,
    pub api_token: Option<String>,
}

pub fn router(state: ApiState) -> Router {
    let protected = Router::new()
        .route("/health", get(health))
        .route("/v1/messages", post(send_message))
        .route("/v1/chats", get(list_chats))
        .route("/v1/chats/{chat_id}/messages", get(chat_history))
        .route("/v1/events", get(events))
        .layer(middleware::from_fn_with_state(state.clone(), require_token));

    let public = Router::new()
        .route("/", get(panel))
        .route("/public/status", get(public_status));

    Router::new()
        .merge(public)
        .merge(protected)
        .with_state(state)
}

async fn panel() -> Html<&'static str> {
    Html(include_str!("panel.html"))
}

async fn public_status(State(state): State<ApiState>) -> impl IntoResponse {
    let health = state.service.health().await;
    Json(serde_json::json!({
        "registered": health.ok,
        "imessage": health.ok,
        "telegram": health.telegram_configured,
        "delivery": health.ok,
        "attachments": health.ok,
        "registration_days_left": health.registration_days_left,
    }))
}

async fn require_token(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    let Some(expected) = &state.api_token else {
        return (StatusCode::UNAUTHORIZED, "API token is required").into_response();
    };
    let provided = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if provided == Some(expected.as_str()) {
        next.run(request).await
    } else {
        (StatusCode::UNAUTHORIZED, "missing or invalid API token").into_response()
    }
}

async fn health(State(state): State<ApiState>) -> impl IntoResponse {
    Json(state.service.health().await)
}

#[derive(Deserialize)]
struct SendBody {
    to: String,
    text: String,
}

async fn send_message(
    State(state): State<ApiState>,
    Json(body): Json<SendBody>,
) -> Result<impl IntoResponse, ApiError> {
    let message = state.service.send(&body.to, &body.text).await?;
    Ok((StatusCode::CREATED, Json(message)))
}

async fn list_chats(State(state): State<ApiState>) -> impl IntoResponse {
    Json(state.service.store().chats().await)
}

async fn chat_history(
    State(state): State<ApiState>,
    Path(chat_id): Path<String>,
) -> impl IntoResponse {
    Json(state.service.store().history(&chat_id).await)
}

async fn events(
    State(state): State<ApiState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.service.subscribe();
    let stream = BroadcastStream::new(receiver).filter_map(|event| match event {
        Ok(event) => {
            let data = serde_json::to_string(&event).ok()?;
            Some(Ok(Event::default().event("message").data(data)))
        }
        Err(_) => None,
    });
    let hello = stream::once(async { Ok(Event::default().comment("connected")) });
    Sse::new(hello.chain(stream)).keep_alive(KeepAlive::default())
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl From<Error> for ApiError {
    fn from(err: Error) -> Self {
        let status = match err {
            Error::InvalidHandle(_) | Error::InvalidMessage(_) => StatusCode::BAD_REQUEST,
            Error::Unreachable(_) => StatusCode::NOT_FOUND,
            _ => StatusCode::BAD_GATEWAY,
        };
        Self {
            status,
            message: err.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}
