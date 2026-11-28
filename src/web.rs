//! The web page and its JSON API. Reading is open to the local network; starting, stopping and restarting
//! services needs the password (auth.rs), and only for the services the configuration marks `control = true`.

use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::{Stream, StreamExt};

use crate::auth::{self, Auth, LoginError};
use crate::collector::Event;
use crate::config::Config;
use crate::live::{Live, BYE};
use crate::store::Store;
use crate::{query, sys, Result, VERSION};

const INDEX: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const STYLE: &str = include_str!("../web/style.css");
const FAVICON: &str = include_str!("../web/favicon.svg");
/// Apache ECharts, minified and gzipped (web/vendor, see its license file there).
const ECHARTS_GZ: &[u8] = include_bytes!("../web/vendor/echarts.min.js.gz");

#[derive(Clone)]
struct App {
    cfg: Arc<Config>,
    live: Arc<Live>,
    auth: Arc<Auth>,
    started: i64,
}

/// Serves until `stop` completes; then gives open connections 3 seconds to finish.
pub async fn serve(cfg: Arc<Config>, live: Arc<Live>, started: i64, stop: impl Future<Output = ()> + Send + 'static) -> Result<()> {
    let listen = cfg.listen.clone();
    let app = Router::new()
        .route("/", get(index))
        .route("/app.js", get(|| async { asset("text/javascript; charset=utf-8", APP_JS) }))
        .route("/style.css", get(|| async { asset("text/css; charset=utf-8", STYLE) }))
        .route("/favicon.svg", get(|| async { asset("image/svg+xml", FAVICON) }))
        .route("/echarts.min.js", get(echarts))
        .route("/api/meta", get(meta))
        .route("/api/now", get(now))
        .route("/api/series", get(series))
        .route("/api/events", get(events))
        .route("/api/live", get(live_stream))
        .route("/api/session", get(session))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/action", post(action))
        .with_state(App { cfg, live, auth: Arc::new(Auth::from_env()), started });
    let listener = tokio::net::TcpListener::bind(&listen).await.map_err(|e| format!("{listen}: {e}"))?;
    eprintln!("web page on http://{listen}/");
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(async {
        let _ = rx.await;
    });
    tokio::select! {
        r = server => r?,
        _ = async {
            stop.await;
            let _ = tx.send(());
            tokio::time::sleep(Duration::from_secs(3)).await;
        } => {}
    }
    Ok(())
}

fn asset(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

async fn index() -> Response {
    let body = INDEX.replace("__VERSION__", VERSION);
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

async fn echarts() -> Response {
    let mut r = ECHARTS_GZ.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=86400"));
    r
}

fn error(code: StatusCode, msg: impl ToString) -> Response {
    (code, msg.to_string()).into_response()
}

/// Runs a database read on the blocking pool, with a read-only connection.
async fn with_db<T: Send + 'static>(app: &App, f: impl FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static) -> Result<T> {
    let path = app.cfg.db_path.clone();
    tokio::task::spawn_blocking(move || {
        let conn = Store::open_read_only(&path)?;
        f(&conn)
    })
    .await
    .map_err(|e| format!("database task: {e}"))?
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

async fn meta(State(app): State<App>) -> Response {
    let first = with_db(&app, query::first_ts).await.unwrap_or(None);
    let mem = std::fs::read_to_string("/proc/meminfo").map(|t| sys::parse_meminfo(&t)).unwrap_or_default();
    let stat = std::fs::read_to_string("/proc/stat").map(|t| sys::parse_stat(&t)).unwrap_or_default();
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").map(|h| h.trim().to_string()).unwrap_or_default();
    let cfg = &app.cfg;
    Json(json!({
        "version": VERSION,
        "host": host,
        "interval": cfg.interval_secs,
        "live_hours": cfg.live_hours,
        "started": app.started,
        "boot": stat.btime,
        "first": first,
        "now": unix_now(),
        "cores": stat.cores.len(),
        "mem_total": mem.total,
        "swap_total": mem.swap_total,
        "interfaces": cfg.interfaces,
        "disks": cfg.disks.iter().map(|d| json!({
            "name": d.name, "label": d.label.as_deref().unwrap_or(&d.name), "mount": d.mount,
        })).collect::<Vec<_>>(),
        "services": cfg.services.iter().map(|s| json!({
            "name": s.name, "label": s.label.as_deref().unwrap_or(&s.name), "group": s.group, "unit": s.unit,
            "containers": s.containers, "on_demand": s.on_demand, "control": s.control,
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

async fn now(State(app): State<App>) -> Response {
    Json(app.live.latest_json()).into_response()
}

#[derive(Deserialize)]
struct SeriesQ {
    keys: String,
    from: Option<i64>,
    to: Option<i64>,
    points: Option<i64>,
    step: Option<i64>,
}

async fn series(State(app): State<App>, Query(q): Query<SeriesQ>) -> Response {
    let keys: Vec<String> = q.keys.split(',').filter(|k| !k.is_empty()).map(str::to_string).collect();
    if keys.is_empty() || keys.len() > 64 || keys.iter().any(|k| k.len() > 100) {
        return error(StatusCode::BAD_REQUEST, "keys: 1 to 64 metric names, comma separated");
    }
    let to = q.to.unwrap_or_else(unix_now);
    let from = q.from.unwrap_or(to - 3600);
    if from >= to || to - from > 100 * 366 * 86400 {
        return error(StatusCode::BAD_REQUEST, "from must be before to");
    }
    let interval = app.cfg.interval_secs as i64;
    let step = match q.step {
        Some(s) if s >= interval => s,
        _ => query::choose_step(to - from, q.points.unwrap_or(800).clamp(10, 5000), interval),
    };
    let live = app.live.clone();
    match with_db(&app, move |c| query::series(c, &live, &keys, from, to, step, interval)).await {
        Ok(out) => Json(out).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct EventsQ {
    from: Option<i64>,
    to: Option<i64>,
    subjects: Option<String>,
    limit: Option<i64>,
}

async fn events(State(app): State<App>, Query(q): Query<EventsQ>) -> Response {
    let to = q.to.unwrap_or_else(|| unix_now() + 60);
    let from = q.from.unwrap_or(0);
    let subjects: Vec<String> =
        q.subjects.unwrap_or_default().split(',').filter(|s| !s.is_empty()).take(64).map(str::to_string).collect();
    let limit = q.limit.unwrap_or(200).clamp(1, 5000);
    match with_db(&app, move |c| query::events(c, from, to, &subjects, limit)).await {
        Ok(out) => Json(out).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Server-sent events: one `sample` message per sample (values and new events).
async fn live_stream(State(app): State<App>) -> Sse<impl Stream<Item = std::result::Result<SseEvent, Infallible>>> {
    let stream = BroadcastStream::new(app.live.tx.subscribe())
        .filter_map(|m| m.ok())
        .take_while(|m| &**m != BYE)
        .map(|m| Ok(SseEvent::default().event("sample").data(&*m)));
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}

// ---------------------------------------------------------------- actions (phase 3)

fn token(headers: &HeaderMap) -> Option<&str> {
    auth::cookie_token(headers.get(header::COOKIE).and_then(|v| v.to_str().ok()))
}

async fn session(State(app): State<App>, headers: HeaderMap) -> Response {
    Json(json!({ "control": app.auth.enabled(), "logged_in": app.auth.check(token(&headers)) })).into_response()
}

#[derive(Deserialize)]
struct LoginQ {
    password: String,
}

async fn login(State(app): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Json(q): Json<LoginQ>) -> Response {
    if q.password.len() > 1024 {
        return error(StatusCode::BAD_REQUEST, "password too long");
    }
    let auth = app.auth.clone();
    // argon2 takes a few hundred milliseconds on a Pi: off the async thread.
    let r = tokio::task::spawn_blocking(move || auth.login(&q.password)).await;
    match r {
        Ok(Ok(t)) => {
            eprintln!("login from {}", peer.ip());
            let cookie = format!("{}={t}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", auth::COOKIE, auth::SESSION_SECS);
            ([(header::SET_COOKIE, cookie)], Json(json!({ "logged_in": true }))).into_response()
        }
        Ok(Err(LoginError::Disabled)) => error(StatusCode::FORBIDDEN, "no password set: actions are off (monipi set-password)"),
        Ok(Err(LoginError::Wrong)) => {
            eprintln!("wrong password from {}", peer.ip());
            error(StatusCode::UNAUTHORIZED, "wrong password")
        }
        Ok(Err(LoginError::Locked(s))) => error(StatusCode::TOO_MANY_REQUESTS, format!("too many wrong passwords: wait {s} s")),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> Response {
    app.auth.logout(token(&headers));
    let cookie = format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", auth::COOKIE);
    ([(header::SET_COOKIE, cookie)], Json(json!({ "logged_in": false }))).into_response()
}

#[derive(Deserialize)]
struct ActionQ {
    service: String,
    action: String,
}

/// Starts, stops or restarts a service's unit through systemd, as the monipi user: the polkit rule
/// (example: deploy/50-monipi.rules) allows only a fixed list of units, on top of the `control` check here.
async fn action(State(app): State<App>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(q): Json<ActionQ>) -> Response {
    // A cross-site form cannot set this header (it would need a CORS preflight, which is refused).
    if headers.get("x-monipi").and_then(|v| v.to_str().ok()) != Some("1") {
        return error(StatusCode::FORBIDDEN, "missing X-MoniPI header");
    }
    if !app.auth.check(token(&headers)) {
        return error(StatusCode::UNAUTHORIZED, "log in first");
    }
    let Some(svc) = app.cfg.services.iter().find(|s| s.name == q.service) else {
        return error(StatusCode::NOT_FOUND, "unknown service");
    };
    if !svc.control {
        return error(StatusCode::FORBIDDEN, "this service cannot be controlled from the page (control = false)");
    }
    if !["start", "stop", "restart"].contains(&q.action.as_str()) {
        return error(StatusCode::BAD_REQUEST, "action: start, stop or restart");
    }
    let (unit, name, verb) = (svc.unit.clone(), svc.name.clone(), q.action.clone());
    let db = app.cfg.db_path.clone();
    let who = peer.ip().to_string();
    let r = tokio::task::spawn_blocking(move || -> Result<()> {
        // --no-block: queue the job and return (a backup started now runs for minutes).
        let out = std::process::Command::new("systemctl")
            .args(["--no-block", "--no-ask-password", &verb, "--", &unit])
            .output()?;
        let ok = out.status.success();
        let detail = if ok {
            format!("{verb} asked from {who}")
        } else {
            format!("{verb} refused ({})", String::from_utf8_lossy(&out.stderr).trim())
        };
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        if let Err(e) = Store::append_event(&db, &Event::new(ts, "action", &name, detail.clone())) {
            eprintln!("cannot record the action: {e}");
        }
        eprintln!("{name}: {detail}");
        if ok {
            Ok(())
        } else {
            Err(detail.into())
        }
    })
    .await;
    match r {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => error(StatusCode::BAD_GATEWAY, e),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}
