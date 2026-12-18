mod auth;
mod config;
mod db;
mod import;
mod logic;
mod notify;
mod qbit;
mod routes;
mod scheduler;
#[cfg(test)]
mod tests;
mod ui;
mod userscript;

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{DateTime, NaiveDate, Utc};
use config::{Config, Tracker};
use db::Db;
use serde_json::{Value as V, json};
use std::{
    env, fs,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tokio::sync::Mutex as AsyncMutex;

type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
struct Error(StatusCode, String);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"detail":self.1}))).into_response()
    }
}
fn bad(msg: impl Into<String>) -> Error {
    Error(StatusCode::BAD_REQUEST, msg.into())
}
fn missing() -> Error {
    Error(
        StatusCode::NOT_FOUND,
        "Unknown tracker or destination".into(),
    )
}
fn conflict(msg: &str) -> Error {
    Error(StatusCode::CONFLICT, msg.into())
}
fn upstream(msg: &str) -> Error {
    Error(StatusCode::BAD_GATEWAY, msg.into())
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}
fn var(k: &str) -> String {
    // Unit and router tests must never pick up live destinations or secrets.
    if cfg!(test) {
        return String::new();
    }
    env::var(k).unwrap_or_default()
}
fn fallback(s: String, d: &str) -> String {
    if s.is_empty() { d.into() } else { s }
}
fn s(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn yes(v: &V) -> bool {
    v.as_bool().unwrap_or_default()
}
fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}
fn stamp(t: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    t.with_timezone(&tz).format("%Y-%m-%d %H:%M").to_string()
}
fn secret() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}
type App = Arc<Core>;
struct Core {
    db: Db,
    config: config::Store,
    backups: PathBuf,
    token: RwLock<String>,
    token_locked: bool,
    qbit: AsyncMutex<qbit::Runtime>,
    version: String,
    notify_env: Vec<String>,
    dedupe: i64,
    check: AsyncMutex<()>,
    sync: AsyncMutex<()>,
    failures: Mutex<auth::Failures>,
    client: reqwest::Client,
}
impl Core {
    fn open(file: PathBuf, path: PathBuf, backups: PathBuf) -> Result<App> {
        let db = Db::open(&file)?;
        if matches!(var("IDLARR_RESET_AUTH").as_str(), "1" | "true" | "yes") {
            auth::reset(&db)?;
        }
        for key in ["session_secret", "api_key", "idlarr_token"] {
            if db.get(key)?.is_empty() {
                let value = if key == "idlarr_token" {
                    fallback(var("IDLARR_TOKEN"), &secret())
                } else {
                    secret()
                };
                db.set(key, &value)?;
            }
        }
        qbit::seed(&db)?;
        db::secure_backups(&backups)?;
        Ok(Arc::new(Self {
            token: RwLock::new(fallback(var("IDLARR_TOKEN"), &db.get("idlarr_token")?)),
            token_locked: !var("IDLARR_TOKEN").is_empty(),
            qbit: Default::default(),
            db,
            config: config::Store::open(path)?,
            backups,
            version: fallback(var("IDLARR_VERSION"), env!("CARGO_PKG_VERSION")),
            notify_env: var("IDLARR_NOTIFY_URLS")
                .split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(String::from)
                .collect(),
            dedupe: var("IDLARR_DEDUPE_HOURS").parse().unwrap_or(12),
            check: Default::default(),
            sync: Default::default(),
            failures: Default::default(),
            client: client(false)?,
        }))
    }
}
fn client(cookies: bool) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .cookie_store(cookies)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| bad("Cannot initialize HTTP client"))
}
#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let port: u16 = fallback(var("PORT"), "8080").parse()?;
    if matches!(
        env::args().nth(1).as_deref(),
        Some("healthcheck" | "--healthcheck")
    ) {
        let ok = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()?
            .get(format!("http://127.0.0.1:{port}/healthz"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        std::process::exit(if ok { 0 } else { 1 });
    }
    let app = Core::open(
        fallback(var("IDLARR_DB"), "/data/idlarr.db").into(),
        fallback(var("IDLARR_CONFIG"), "/config/trackers.yml").into(),
        fallback(var("IDLARR_BACKUP_DIR"), "/data/backups").into(),
    )
    .map_err(|e| e.1)?;
    let socket = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    eprintln!("Idlarr {} listening on port {port}", app.version);
    if auth::method(&app.db).map_err(|e| e.1)? == "none" {
        eprintln!("Dashboard sign-in is disabled. Anyone with access can change settings.");
    }
    if notify::urls(&app).map_err(|e| e.1)?.is_empty() {
        eprintln!("No notification destinations configured.");
    }
    tokio::spawn(scheduler::run(app.clone()));
    axum::serve(
        socket,
        routes::router(app).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

async fn shutdown() {
    use tokio::signal::{
        ctrl_c,
        unix::{SignalKind, signal},
    };
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {},
        _ = ctrl_c() => {},
    }
}
