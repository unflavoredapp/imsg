use axum::body::Body;
use axum::http::{Request, StatusCode};
use imsgd::api::{self, ApiState};
use imsgd::bot::{BotEngine, IncomingTelegram};
use imsgd::mock::MockTransport;
use imsgd::service::Service;
use imsgd::store::Store;
use std::collections::HashSet;
use std::sync::Arc;
use tower::ServiceExt;

fn temp_store() -> (tempfile_guard::TempDir, Arc<Store>) {
    let dir = tempfile_guard::TempDir::new();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    (dir, store)
}

async fn setup() -> (
    tempfile_guard::TempDir,
    Arc<MockTransport>,
    Arc<Service>,
    Arc<Store>,
) {
    let (dir, store) = temp_store();
    let mock = Arc::new(MockTransport::new());
    let service = Arc::new(Service::new(mock.clone(), store.clone(), false));
    let listener = service.clone();
    tokio::spawn(async move {
        let _ = listener.run_listener().await;
    });
    (dir, mock, service, store)
}

#[tokio::test]
async fn send_accepts_phone_and_email() {
    let (_dir, mock, service, _store) = setup().await;
    service
        .send("+1 (555) 123-4567", "hello phone")
        .await
        .unwrap();
    service
        .send("Alice@Example.com", "hello email")
        .await
        .unwrap();
    let sent = mock.sent().await;
    assert_eq!(sent[0].0.to_string(), "+15551234567");
    assert_eq!(sent[1].0.to_string(), "alice@example.com");
}

#[tokio::test]
async fn bot_send_and_reply_route_to_the_same_handle() {
    let (_dir, mock, service, store) = setup().await;
    let engine = BotEngine::new(service.clone(), store.clone(), HashSet::from([42]));

    let ignored = engine
        .handle(IncomingTelegram {
            user_id: 7,
            chat_id: 7,
            message_id: 1,
            text: "/send alice@example.com hi".into(),
            reply_to_message_id: None,
        })
        .await
        .unwrap();
    assert_eq!(ignored, imsgd::bot::BotAction::Ignore);

    let sent = engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 2,
            text: "/send alice@example.com hello from telegram".into(),
            reply_to_message_id: None,
        })
        .await
        .unwrap();
    assert_eq!(
        sent,
        imsgd::bot::BotAction::Reply("sent to alice@example.com".into())
    );

    store
        .remember_reply_target(99, 50, &imsgd::Handle::parse("alice@example.com").unwrap())
        .await
        .unwrap();
    let replied = engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 3,
            text: "replying here".into(),
            reply_to_message_id: Some(50),
        })
        .await
        .unwrap();
    assert_eq!(
        replied,
        imsgd::bot::BotAction::Reply("sent to alice@example.com".into())
    );
    assert_eq!(mock.sent().await.len(), 2);
}

#[tokio::test]
async fn api_send_and_mock_inbound() {
    let (_dir, mock, service, _store) = setup().await;
    let app = api::router(ApiState {
        service: service.clone(),
        api_token: None,
        mock: Some(mock),
    });

    let send = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"to":"+15551234567","text":"hello from api"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(send.status(), StatusCode::CREATED);

    let inbound = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/mock/inbound")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"from":"bob@example.com","text":"ping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(inbound.status(), StatusCode::ACCEPTED);

    let mut history = Vec::new();
    for _ in 0..20 {
        history = service.store().history("bob@example.com").await;
        if !history.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, "ping");
}

#[tokio::test]
async fn unreachable_handle_is_rejected() {
    let (_dir, mock, service, _store) = setup().await;
    let handle = imsgd::Handle::parse("+15550001111").unwrap();
    mock.mark_unreachable(&handle).await;
    let err = service.send("+15550001111", "nope").await.unwrap_err();
    assert!(err.to_string().contains("not reachable"));
}

mod tempfile_guard {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "imsgd-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
