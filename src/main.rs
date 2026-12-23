use imsgd::api::{self, ApiState};
use imsgd::bot::BotEngine;
use imsgd::config::{Config, TransportKind};
use imsgd::imsg_cli::ImsgCliTransport;
use imsgd::mock::MockTransport;
use imsgd::service::Service;
use imsgd::store::Store;
use imsgd::telegram::TelegramRuntime;
use imsgd::transport::Transport;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("imsgd=info".parse()?))
        .init();

    let config = Config::from_env()?;
    let store = Arc::new(Store::open(&config.state_dir)?);

    let mock = if config.transport == TransportKind::Mock {
        Some(Arc::new(MockTransport::new()))
    } else {
        None
    };
    let transport: Arc<dyn Transport> = match config.transport {
        TransportKind::Mock => mock.clone().expect("mock transport"),
        TransportKind::Imsg => Arc::new(ImsgCliTransport::new(
            config.imsg_bin.clone(),
            config.imsg_state_dir.clone(),
        )),
    };

    let telegram_configured = config.telegram_token.is_some();
    let service = Arc::new(Service::new(transport, store.clone(), telegram_configured));

    let listener_service = service.clone();
    tokio::spawn(async move {
        if let Err(err) = listener_service.run_listener().await {
            tracing::error!(error = %err, "listener stopped");
        }
    });

    if let Some(token) = config.telegram_token.clone() {
        let engine = Arc::new(BotEngine::new(
            service.clone(),
            store.clone(),
            config.allowed_user_ids.clone(),
        ));
        let runtime = Arc::new(TelegramRuntime::new(token, engine, service.clone())?);
        tokio::spawn(async move {
            if let Err(err) = runtime.run().await {
                tracing::error!(error = %err, "telegram runtime stopped");
            }
        });
        tracing::info!("telegram bot polling started");
    } else {
        tracing::info!("telegram bot disabled; set TELEGRAM_BOT_TOKEN to enable it");
    }

    let app = api::router(ApiState {
        service,
        api_token: config.api_token,
        mock,
    });
    let listener = TcpListener::bind(config.bind).await?;
    tracing::info!(
        bind = %config.bind,
        transport = ?config.transport,
        "imsgd listening"
    );
    axum::serve(listener, app).await?;
    Ok(())
}
