use imsgd::api::{self, ApiState};
use imsgd::bot::BotEngine;
use imsgd::config::Config;
use imsgd::imsg_cli::ImsgCliTransport;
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
    let attachments_dir = config.state_dir.join("attachments");
    let transport: Arc<dyn Transport> = Arc::new(ImsgCliTransport::new(
        config.imsg_bin.clone(),
        config.imsg_state_dir.clone(),
        attachments_dir.clone(),
    ));

    let telegram_configured = config.telegram_token.is_some();
    let service = Arc::new(Service::new(transport, store.clone(), telegram_configured));

    let listener_service = service.clone();
    tokio::spawn(async move {
        loop {
            let health = listener_service.health().await;
            if !health.ok {
                tracing::warn!(detail = %health.detail, "waiting for a usable imsg session");
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                continue;
            }
            if let Err(err) = listener_service.clone().run_listener().await {
                tracing::error!(error = %err, "imsg listen stopped; retrying");
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
    });

    if let Some(token) = config.telegram_token.clone() {
        let engine = Arc::new(BotEngine::new(
            service.clone(),
            store.clone(),
            config.allowed_user_ids.clone(),
        ));
        let runtime = Arc::new(TelegramRuntime::new(
            token,
            engine,
            service.clone(),
            attachments_dir.join("telegram"),
        )?);
        let watch = runtime.clone();
        tokio::spawn(async move {
            if let Err(err) = runtime.run().await {
                tracing::error!(error = %err, "telegram runtime stopped");
            }
        });
        tokio::spawn(async move {
            if let Err(err) = watch.watch_setup().await {
                tracing::error!(error = %err, "setup watch stopped");
            }
        });
        tracing::info!("telegram bot polling started");
    } else {
        tracing::info!("telegram bot disabled; set TELEGRAM_BOT_TOKEN to enable it");
    }

    let health = service.health().await;
    if health.ok {
        tracing::info!(detail = %health.detail, "imsg session is ready");
    } else {
        tracing::warn!(detail = %health.detail, "imsg session is not ready");
    }

    let app = api::router(ApiState {
        service,
        api_token: config.api_token,
    });
    let listener = TcpListener::bind(config.bind).await?;
    tracing::info!(bind = %config.bind, bin = %config.imsg_bin.display(), "imsgd listening");
    axum::serve(listener, app).await?;
    Ok(())
}
