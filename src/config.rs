use crate::error::{Error, Result};
use std::collections::HashSet;
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub transport: TransportKind,
    pub state_dir: PathBuf,
    pub api_token: Option<String>,
    pub telegram_token: Option<String>,
    pub allowed_user_ids: HashSet<i64>,
    pub imsg_bin: PathBuf,
    pub imsg_state_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportKind {
    Mock,
    Imsg,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let bind = env::var("IMSGD_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8787".into())
            .parse()
            .map_err(|err| Error::Config(format!("invalid IMSGD_BIND: {err}")))?;
        let transport = match env::var("IMSGD_TRANSPORT")
            .unwrap_or_else(|_| "mock".into())
            .to_ascii_lowercase()
            .as_str()
        {
            "mock" => TransportKind::Mock,
            "imsg" => TransportKind::Imsg,
            other => {
                return Err(Error::Config(format!(
                    "IMSGD_TRANSPORT must be mock or imsg, got {other}"
                )))
            }
        };
        let state_dir = env::var("IMSGD_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("./data"));
        let api_token = env::var("IMSGD_API_TOKEN").ok().filter(|v| !v.is_empty());
        let telegram_token = env::var("TELEGRAM_BOT_TOKEN")
            .ok()
            .filter(|v| !v.is_empty());
        let allowed_user_ids = parse_ids(env::var("TELEGRAM_ALLOWED_USER_IDS").ok())?;
        if telegram_token.is_some() && allowed_user_ids.is_empty() {
            return Err(Error::Config(
                "TELEGRAM_ALLOWED_USER_IDS is required when TELEGRAM_BOT_TOKEN is set".into(),
            ));
        }
        Ok(Self {
            bind,
            transport,
            state_dir,
            api_token,
            telegram_token,
            allowed_user_ids,
            imsg_bin: env::var("IMSG_BIN")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("imsg")),
            imsg_state_dir: env::var("IMSG_STATE_DIR").ok().map(PathBuf::from),
        })
    }
}

fn parse_ids(raw: Option<String>) -> Result<HashSet<i64>> {
    let Some(raw) = raw.filter(|v| !v.trim().is_empty()) else {
        return Ok(HashSet::new());
    };
    let mut ids = HashSet::new();
    for part in raw.split(',') {
        let id = part
            .trim()
            .parse::<i64>()
            .map_err(|_| Error::Config(format!("invalid Telegram user id: {part}")))?;
        ids.insert(id);
    }
    Ok(ids)
}
