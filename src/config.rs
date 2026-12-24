use crate::error::{Error, Result};
use std::collections::HashSet;
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub state_dir: PathBuf,
    pub api_token: Option<String>,
    pub telegram_token: Option<String>,
    pub allowed_user_ids: HashSet<i64>,
    pub imsg_bin: PathBuf,
    pub imsg_state_dir: Option<PathBuf>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let bind = env::var("IMSGD_BIND")
            .unwrap_or_else(|_| "127.0.0.1:8787".into())
            .parse()
            .map_err(|err| Error::Config(format!("invalid IMSGD_BIND: {err}")))?;
        let state_dir = env::var("IMSGD_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("./data"));
        let api_token = Some(load_or_create_api_token(&state_dir)?);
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

fn load_or_create_api_token(state_dir: &PathBuf) -> Result<String> {
    if let Ok(token) = env::var("IMSGD_API_TOKEN") {
        if !token.trim().is_empty() {
            return Ok(token);
        }
    }
    std::fs::create_dir_all(state_dir)?;
    let path = state_dir.join("api_token");
    if path.exists() {
        let token = std::fs::read_to_string(&path)?.trim().to_string();
        if !token.is_empty() {
            return Ok(token);
        }
    }
    let token = uuid::Uuid::new_v4().to_string();
    std::fs::write(&path, &token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(token)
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
