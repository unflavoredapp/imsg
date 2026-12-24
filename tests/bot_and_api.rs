use axum::body::Body;
use axum::http::{Request, StatusCode};
use imsgd::api::{self, ApiState};
use imsgd::bot::{BotEngine, IncomingTelegram};
use imsgd::imsg_cli::ImsgCliTransport;
use imsgd::service::Service;
use imsgd::store::Store;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

fn fixture_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/imsg")
}

struct Harness {
    _dir: tempfile_guard::TempDir,
    log: PathBuf,
    inbound: PathBuf,
    service: Arc<Service>,
    store: Arc<Store>,
}

async fn setup(unreachable: Option<&str>) -> Harness {
    setup_with(unreachable, false).await
}

async fn setup_with(unreachable: Option<&str>, doctor_incomplete: bool) -> Harness {
    let dir = tempfile_guard::TempDir::new();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let log = dir.path().join("imsg.log");
    let inbound = dir.path().join("inbound.txt");
    let mut transport = ImsgCliTransport::new(fixture_bin(), None, dir.path().join("attachments"))
        .with_env("IMSG_TEST_LOG", log.display().to_string())
        .with_env("IMSG_TEST_INBOUND", inbound.display().to_string());
    if let Some(handle) = unreachable {
        transport = transport.with_env("IMSG_TEST_UNREACHABLE", handle);
    }
    if doctor_incomplete {
        transport = transport.with_env("IMSG_TEST_DOCTOR_INCOMPLETE", "1");
    }
    let service = Arc::new(Service::new(Arc::new(transport), store.clone(), false));
    let listener = service.clone();
    tokio::spawn(async move {
        let _ = listener.run_listener().await;
    });
    Harness {
        _dir: dir,
        log,
        inbound,
        service,
        store,
    }
}

fn logged(path: &PathBuf) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[tokio::test]
async fn send_accepts_phone_and_email() {
    let harness = setup(None).await;
    harness
        .service
        .send("+1 (555) 123-4567", "hello phone")
        .await
        .unwrap();
    harness
        .service
        .send("Alice@Example.com", "hello email")
        .await
        .unwrap();
    let output = logged(&harness.log);
    assert!(output.contains("send tel:+15551234567 hello phone"));
    assert!(output.contains("send mailto:alice@example.com hello email"));
}

#[tokio::test]
async fn bot_send_and_reply_route_to_the_same_handle() {
    let harness = setup(None).await;
    let engine = BotEngine::new(
        harness.service.clone(),
        harness.store.clone(),
        HashSet::from([42]),
    );

    let ignored = engine
        .handle(IncomingTelegram {
            user_id: 7,
            chat_id: 7,
            message_id: 1,
            text: "/send alice@example.com hi".into(),
            reply_to_message_id: None,
            attachment_path: None,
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
            attachment_path: None,
        })
        .await
        .unwrap();
    assert_eq!(
        sent,
        imsgd::bot::BotAction::Reply("sent to alice@example.com".into())
    );

    harness
        .store
        .remember_reply_target(
            99,
            50,
            &imsgd::Destination::direct(imsgd::Handle::parse("alice@example.com").unwrap()),
            Some("ABC-123".into()),
        )
        .await
        .unwrap();
    let replied = engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 3,
            text: "replying here".into(),
            reply_to_message_id: Some(50),
            attachment_path: None,
        })
        .await
        .unwrap();
    assert_eq!(
        replied,
        imsgd::bot::BotAction::Reply("sent to alice@example.com".into())
    );
    let output = logged(&harness.log);
    assert_eq!(
        output
            .lines()
            .filter(|line| line.starts_with("send mailto:alice@example.com"))
            .count(),
        2
    );
}

#[tokio::test]
async fn api_send_and_listen_inbound() {
    let harness = setup(None).await;
    let app = api::router(ApiState {
        service: harness.service.clone(),
        api_token: Some("test-token".into()),
    });

    let send = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .header("authorization", "Bearer test-token")
                .body(Body::from(
                    r#"{"to":"+15551234567","text":"hello from api"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(send.status(), StatusCode::CREATED);

    std::fs::write(
        &harness.inbound,
        "[msg] mailto:bob@example.com (ABC-123, verified=Some(true), attachments=0): ping\n",
    )
    .unwrap();

    let mut history = Vec::new();
    for _ in 0..40 {
        history = harness.service.store().history("bob@example.com").await;
        if !history.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, "ping");
}

#[tokio::test]
async fn incomplete_doctor_is_unhealthy() {
    let harness = setup_with(None, true).await;
    let health = harness.service.health().await;
    assert!(!health.ok);
    assert!(health.detail.contains("[MISSING]"));
}

#[tokio::test]
async fn alias_group_and_history_work() {
    let harness = setup(None).await;
    let engine = BotEngine::new(
        harness.service.clone(),
        harness.store.clone(),
        HashSet::from([42]),
    );
    let alias = engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 1,
            text: "/alias mom +15551234567".into(),
            reply_to_message_id: None,
            attachment_path: None,
        })
        .await
        .unwrap();
    assert_eq!(
        alias,
        imsgd::bot::BotAction::Reply("saved alias mom".into())
    );

    engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 2,
            text: "/send mom hello mom".into(),
            reply_to_message_id: None,
            attachment_path: None,
        })
        .await
        .unwrap();
    engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 3,
            text: "/group alice@example.com,+15551234567 hello group".into(),
            reply_to_message_id: None,
            attachment_path: None,
        })
        .await
        .unwrap();
    let history = engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 4,
            text: "/history mom".into(),
            reply_to_message_id: None,
            attachment_path: None,
        })
        .await
        .unwrap();
    match history {
        imsgd::bot::BotAction::Reply(text) => assert!(text.contains("hello mom")),
        other => panic!("unexpected action {other:?}"),
    }
    let log = logged(&harness.log);
    assert!(log.contains("send tel:+15551234567 hello mom"));
    assert!(log.contains("send mailto:alice@example.com,tel:+15551234567 hello group"));
}

#[tokio::test]
async fn panel_and_public_status_do_not_require_a_token() {
    let harness = setup_with(None, true).await;
    let app = api::router(ApiState {
        service: harness.service.clone(),
        api_token: Some("test-token".into()),
    });
    let panel = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(panel.status(), StatusCode::OK);

    let status = app
        .oneshot(
            Request::builder()
                .uri("/public/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status.status(), StatusCode::OK);
}

#[tokio::test]
async fn api_rejects_missing_token() {
    let harness = setup(None).await;
    let app = api::router(ApiState {
        service: harness.service.clone(),
        api_token: Some("test-token".into()),
    });
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn start_shows_connect_welcome_until_registered() {
    let incomplete = setup_with(None, true).await;
    let engine = BotEngine::new(
        incomplete.service.clone(),
        incomplete.store.clone(),
        HashSet::from([42]),
    );
    let welcome = engine
        .handle(IncomingTelegram {
            user_id: 42,
            chat_id: 99,
            message_id: 1,
            text: "/start".into(),
            reply_to_message_id: None,
            attachment_path: None,
        })
        .await
        .unwrap();
    assert_eq!(
        welcome,
        imsgd::bot::BotAction::Welcome {
            text: imsgd::bot::connect_welcome(),
            show_connect: true,
        }
    );

    let ready = setup(None).await;
    let engine = BotEngine::new(
        ready.service.clone(),
        ready.store.clone(),
        HashSet::from([42]),
    );
    let welcome = engine.welcome().await.unwrap();
    assert_eq!(
        welcome,
        imsgd::bot::BotAction::Welcome {
            text: imsgd::bot::registered_welcome(),
            show_connect: false,
        }
    );
}

#[tokio::test]
async fn unreachable_handle_is_rejected() {
    let harness = setup(Some("tel:+15550001111")).await;
    let err = harness
        .service
        .send("+15550001111", "nope")
        .await
        .unwrap_err();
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
