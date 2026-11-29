mod alert;
mod api;
mod checker;
mod db;
mod models;
mod scheduler;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tracing::{info, warn};

use crate::db::Db;

pub struct Config {
    pub addr: String,
    pub db_path: String,
    pub web_dir: PathBuf,
    pub token: Option<String>,
    pub discord_webhook: Option<String>,
    pub retention_days: i64,
}

impl Config {
    fn from_env() -> Result<Config> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Ok(Config {
            addr: var("PULSE_ADDR").unwrap_or_else(|| "127.0.0.1:7070".into()),
            db_path: var("PULSE_DB").unwrap_or_else(|| "pulse.db".into()),
            web_dir: var("PULSE_WEB_DIR").unwrap_or_else(|| "web/dist".into()).into(),
            token: var("PULSE_TOKEN"),
            discord_webhook: var("PULSE_DISCORD_WEBHOOK"),
            retention_days: match var("PULSE_RETENTION_DAYS") {
                Some(v) => v.parse().context("PULSE_RETENTION_DAYS must be a number")?,
                None => 30,
            },
        })
    }
}

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub http: reqwest::Client,
    pub config: Arc<Config>,
    /// Consecutive failures per monitor (in memory, resets on restart).
    pub streaks: Arc<Mutex<HashMap<i64, u32>>>,
    /// Monitors with a check currently running.
    pub in_flight: Arc<Mutex<HashSet<i64>>>,
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("PULSE_LOG").unwrap_or_else(|_| "info".into()),
        )
        .init();

    let config = Config::from_env()?;
    let db = Db::open(&config.db_path).with_context(|| format!("opening database {}", config.db_path))?;

    let http = reqwest::Client::builder()
        .user_agent(concat!("pulse/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(10))
        .build()?;

    if config.token.is_none() && !config.addr.starts_with("127.0.0.1") && !config.addr.starts_with("localhost") {
        warn!("PULSE_TOKEN is not set: anyone who can reach {} can add or delete monitors", config.addr);
    }

    let index = config.web_dir.join("index.html");
    if !index.exists() {
        warn!(dir = %config.web_dir.display(), "dashboard not found, only the API is served (build it with `npm run build` in web/)");
    }
    let static_files = ServeDir::new(&config.web_dir).not_found_service(ServeFile::new(index));

    let state = AppState {
        db: Arc::new(db),
        http,
        config: Arc::new(config),
        streaks: Arc::default(),
        in_flight: Arc::default(),
    };

    tokio::spawn(scheduler::run(state.clone()));

    let app = api::router()
        .fallback_service(static_files)
        .layer(CorsLayer::permissive())
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind(&state.config.addr)
        .await
        .with_context(|| format!("binding {}", state.config.addr))?;
    info!("pulse is running on http://{}", state.config.addr);

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("shutting down");
        })
        .await?;
    Ok(())
}
