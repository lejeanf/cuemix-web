use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::DefaultBodyLimit;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{Sink, SinkExt};
use rust_embed::RustEmbed;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::limits::{deadline_body, WriteDeadline};
use crate::config::Config;
use crate::engine::{EngineHandle, Origin, Shutdown};
use crate::state::{Command, ServerEvent};

#[derive(RustEmbed)]
#[folder = "frontend/dist/"]
struct Assets;

const MAX_MESSAGE_BYTES: usize = 256 * 1024;
const PING_EVERY: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(2);
const METER_MIN_INTERVAL: Duration = Duration::from_micros(16_667);
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const BODY_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAX_CONNECTIONS: usize = 256;
pub const MAX_WS_TOTAL: usize = 64;
pub const MAX_WS_PER_IP: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebConfig {
    pub trust_forwarded_headers: bool,
    pub allowed_origins: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub mdns_hostname: String,
    pub admin_token: Option<super::admin::AdminToken>,
    pub update: crate::config::Update,
    pub update_prefs_file: std::path::PathBuf,
}

impl WebConfig {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            trust_forwarded_headers: cfg.web.trust_forwarded_headers,
            allowed_origins: cfg.web.allowed_origins.clone(),
            allowed_hosts: cfg.web.allowed_hosts.clone(),
            mdns_hostname: cfg.network.mdns_hostname.clone(),
            admin_token: None,
            update: cfg.update.clone(),
            update_prefs_file: cfg.storage.update_prefs_file.clone(),
        }
    }
}

#[derive(Clone)]
pub(super) struct AppState {
    pub(super) engine: EngineHandle,
    pub(super) cfg: WebConfig,
    pub(super) gate: std::sync::Arc<super::update::Cooldown>,
    pub(super) check_gate: std::sync::Arc<super::update::Cooldown>,
    ws_slots: std::sync::Arc<WsSlots>,
}

#[derive(Debug, Default)]
struct WsSlots {
    open: std::sync::Mutex<std::collections::HashMap<IpAddr, usize>>,
}

struct WsSlot {
    slots: std::sync::Arc<WsSlots>,
    ip: IpAddr,
}

impl WsSlots {
    fn take(self: &std::sync::Arc<Self>, ip: IpAddr) -> Option<WsSlot> {
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        let total: usize = open.values().sum();
        let mine = open.get(&ip).copied().unwrap_or(0);
        if total >= MAX_WS_TOTAL || mine >= MAX_WS_PER_IP {
            return None;
        }
        open.insert(ip, mine + 1);
        Some(WsSlot {
            slots: self.clone(),
            ip,
        })
    }
}

impl Drop for WsSlot {
    fn drop(&mut self) {
        let mut open = self.slots.open.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = open.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                open.remove(&self.ip);
            }
        }
    }
}

pub fn router(engine: EngineHandle, cfg: WebConfig) -> Router {
    let state = AppState {
        engine,
        cfg,
        gate: std::sync::Arc::new(super::update::Cooldown::new(
            super::update::INSTALL_COOLDOWN,
        )),
        check_gate: std::sync::Arc::new(super::update::Cooldown::new(
            super::update::CHECK_COOLDOWN,
        )),
        ws_slots: std::sync::Arc::default(),
    };
    Router::new()
        .route("/ws", get(ws_handler))
        .route("/api/health", get(health))
        .route("/api/v1/summary", get(super::api::summary))
        .route(
            "/api/v1/command",
            post(super::api::command).layer(DefaultBodyLimit::max(super::api::MAX_BODY_BYTES)),
        )
        .route(
            "/api/update",
            get(super::update::status)
                .post(super::update::install)
                .layer(DefaultBodyLimit::max(super::update::MAX_BODY_BYTES)),
        )
        .route(
            "/api/update/check",
            post(super::update::check).layer(DefaultBodyLimit::max(super::update::MAX_BODY_BYTES)),
        )
        .route(
            "/api/update/prefs",
            put(super::update::put_prefs)
                .layer(DefaultBodyLimit::max(super::update::MAX_BODY_BYTES)),
        )
        .route("/api/admin", get(super::admin::status))
        .route(
            "/api/admin/pair",
            post(super::admin::pair).layer(DefaultBodyLimit::max(super::admin::MAX_BODY_BYTES)),
        )
        .route("/api/admin/unpair", post(super::admin::unpair))
        .fallback(get(static_handler))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            host_guard,
        ))
        .with_state(state)
}

pub async fn serve(
    listener: tokio::net::TcpListener,
    engine: EngineHandle,
    cfg: WebConfig,
    mut shutdown: Shutdown,
) -> anyhow::Result<()> {
    tracing::info!(
        hosts = %accepted_hosts(&cfg),
        "web UI answers for these host names (others get 421; add yours to [web] allowed_hosts)"
    );
    let app = router(engine, cfg);
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(());
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(pair) => pair,
                Err(e) => {
                    tracing::warn!(error = %e, "cannot accept a connection");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            () = shutdown.wait() => break,
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            tracing::debug!(peer = %peer.ip(), "too many connections, closing a new one");
            continue;
        };
        let app = app.clone();
        let mut stop = stop_rx.clone();
        tokio::spawn(async move {
            serve_connection(stream, peer, app, &mut stop).await;
            drop(permit);
        });
    }
    drop(listener);
    drop(stop_rx);
    stop_tx.send_replace(());
    let _ = tokio::time::timeout(Duration::from_secs(5), stop_tx.closed()).await;
    Ok(())
}

async fn serve_connection(
    stream: tokio::net::TcpStream,
    peer: SocketAddr,
    app: Router,
    stop: &mut tokio::sync::watch::Receiver<()>,
) {
    use hyper_util::rt::{TokioIo, TokioTimer};
    use hyper_util::service::TowerToHyperService;
    use tower::ServiceExt;

    let service = app.map_request(move |req: axum::http::Request<hyper::body::Incoming>| {
        let mut req = req.map(|body| deadline_body(axum::body::Body::new(body), BODY_TIMEOUT));
        req.extensions_mut().insert(ConnectInfo(peer));
        req
    });
    let conn = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .serve_connection(
            TokioIo::new(WriteDeadline::new(stream, RESPONSE_TIMEOUT)),
            TowerToHyperService::new(service),
        )
        .with_upgrades();
    let mut conn = std::pin::pin!(conn);
    let mut stopping = false;
    loop {
        tokio::select! {
            result = conn.as_mut() => {
                if let Err(e) = result {
                    tracing::trace!(error = %e, "connection ended with an error");
                }
                break;
            }
            changed = stop.changed(), if !stopping => {
                let _ = changed;
                stopping = true;
                conn.as_mut().graceful_shutdown();
            }
        }
    }
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "api": crate::engine::API_VERSION,
    }))
}

pub(super) fn host_part(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.len() > 300
        || raw
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "/?#@\\,\"<>".contains(c))
    {
        return None;
    }
    let valid_port = |p: &str| {
        !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok()
    };
    if let Some(v6) = raw.strip_prefix('[') {
        let (addr, tail) = v6.split_once(']')?;
        if !(tail.is_empty() || tail.strip_prefix(':').is_some_and(valid_port)) {
            return None;
        }
        addr.parse::<Ipv6Addr>().ok()?;
        return Some(format!("[{}]", addr.to_ascii_lowercase()));
    }
    let host = match raw.split_once(':') {
        Some((h, p)) if valid_port(p) => h,
        Some(_) => return None,
        None => raw,
    };
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

pub(super) fn host_allowed(host: &str, cfg: &WebConfig) -> bool {
    if host.starts_with('[') || host.parse::<Ipv4Addr>().is_ok() || host == "localhost" {
        return true;
    }
    if host.len() > ".local".len() && host.ends_with(".local") {
        return true;
    }
    let mdns = cfg.mdns_hostname.trim().to_ascii_lowercase();
    if !mdns.is_empty() && host == mdns {
        return true;
    }
    extra_hosts(cfg).any(|h| h == host)
}

fn extra_hosts(cfg: &WebConfig) -> impl Iterator<Item = String> + '_ {
    cfg.allowed_hosts.iter().filter_map(|h| host_part(h)).chain(
        cfg.allowed_origins
            .iter()
            .filter_map(|o| parse_origin(o))
            .map(|(_, h, _)| h),
    )
}

pub(super) fn last_value(v: &str) -> &str {
    v.rsplit(',').next().unwrap_or(v).trim()
}

fn requested_host<'a>(headers: &'a HeaderMap, uri: &'a Uri, cfg: &WebConfig) -> Option<&'a str> {
    let forwarded = cfg
        .trust_forwarded_headers
        .then(|| headers.get("x-forwarded-host"))
        .flatten();
    match forwarded.or_else(|| headers.get(header::HOST)) {
        Some(v) => Some(v.to_str().map(last_value).unwrap_or("\u{0}")),
        None => uri.authority().map(|a| a.as_str()),
    }
}

fn accepted_hosts(cfg: &WebConfig) -> String {
    let mut names = vec![
        "IP addresses".to_owned(),
        "localhost".to_owned(),
        "*.local".to_owned(),
    ];
    let mdns = cfg.mdns_hostname.trim().to_ascii_lowercase();
    if !mdns.is_empty() {
        names.push(mdns);
    }
    names.extend(extra_hosts(cfg));
    names.dedup();
    names.join(", ")
}

pub(super) fn security_headers(headers: &mut HeaderMap, host: Option<&str>) {
    let ws = host
        .filter(|h| {
            !h.is_empty()
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.:[]_".contains(&b))
        })
        .map(|h| format!(" ws://{h} wss://{h}"))
        .unwrap_or_default();
    let csp = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; font-src 'self' data:; media-src 'self' blob:; \
         connect-src 'self'{ws}; object-src 'none'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    );
    if let Ok(v) = HeaderValue::from_str(&csp) {
        headers.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin"),
    );
}

async fn host_guard(State(app): State<AppState>, req: Request, next: Next) -> Response {
    let raw = requested_host(req.headers(), req.uri(), &app.cfg).map(str::to_owned);
    if let Some(raw) = &raw {
        if !host_part(raw).is_some_and(|h| host_allowed(&h, &app.cfg)) {
            let shown: String = raw
                .chars()
                .take(64)
                .flat_map(char::escape_default)
                .collect();
            tracing::info!(host = %shown, "refused a request for an unknown host name (add it to [web] allowed_hosts if it is yours)");
            let mut resp = (
                StatusCode::MISDIRECTED_REQUEST,
                "unknown host name: add it to [web] allowed_hosts in config.toml",
            )
                .into_response();
            security_headers(resp.headers_mut(), None);
            return resp;
        }
    }
    let mut resp = next.run(req).await;
    security_headers(resp.headers_mut(), raw.as_deref());
    resp
}

async fn static_handler(uri: Uri) -> Response {
    let raw = uri.path().trim_start_matches('/');
    let suspicious = raw.contains("..") || raw.contains('\\') || raw.contains('\0');
    let path = if raw.is_empty() || suspicious {
        "index.html"
    } else {
        raw
    };

    if let Some(resp) = embedded(path) {
        return resp;
    }
    if path.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    embedded("index.html").unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
}

fn embedded(path: &str) -> Option<Response> {
    let file = Assets::get(path)?;
    let cache = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else if path == "index.html" {
        "no-cache"
    } else {
        "public, max-age=3600"
    };
    let mut resp = Response::new(axum::body::Body::from(file.data.into_owned()));
    let headers = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(file.metadata.mimetype()) {
        headers.insert(header::CONTENT_TYPE, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Some(resp)
}

fn client_ip(peer: SocketAddr, headers: &HeaderMap, trust: bool) -> IpAddr {
    if trust {
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| last_value(v).parse::<IpAddr>().ok())
        {
            return ip;
        }
    }
    peer.ip()
}

fn parse_origin(raw: &str) -> Option<(String, String, u16)> {
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    if rest.is_empty()
        || rest
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "/?#@\\".contains(c))
    {
        return None;
    }
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (addr, tail) = v6.split_once(']')?;
        let port = match tail {
            "" => default_port,
            t => t.strip_prefix(':')?.parse().ok()?,
        };
        (format!("[{}]", addr.to_ascii_lowercase()), port)
    } else {
        match rest.split_once(':') {
            Some((h, p)) => (h.to_ascii_lowercase(), p.parse().ok()?),
            None => (rest.to_ascii_lowercase(), default_port),
        }
    };
    if host.is_empty() || host == "[]" {
        return None;
    }
    Some((scheme, host, port))
}

pub(super) fn origin_allowed(headers: &HeaderMap, cfg: &WebConfig) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true; // non-browser client
    };
    let Some(parsed) = origin.to_str().ok().and_then(parse_origin) else {
        return false;
    };
    let (scheme, host, port) = &parsed;
    let request_host = if cfg.trust_forwarded_headers {
        headers
            .get("x-forwarded-host")
            .or_else(|| headers.get(header::HOST))
    } else {
        headers.get(header::HOST)
    }
    .and_then(|v| v.to_str().ok())
    .map(|h| last_value(h).to_ascii_lowercase());
    if let Some(h) = request_host {
        let default_port = matches!((scheme.as_str(), *port), ("http", 80) | ("https", 443));
        if h == format!("{host}:{port}") || (default_port && h == *host) {
            return true;
        }
    }
    cfg.allowed_origins
        .iter()
        .filter_map(|o| parse_origin(o))
        .any(|allowed| allowed == parsed)
}

async fn ws_handler(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers, &app.cfg) {
        let origin = headers
            .get(header::ORIGIN)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default();
        tracing::info!(%origin, peer = %peer.ip(), "rejected websocket: origin not allowed");
        return StatusCode::FORBIDDEN.into_response();
    }
    let ip = client_ip(peer, &headers, app.cfg.trust_forwarded_headers);
    let admin = super::admin::is_admin(&headers, &app.cfg);
    let Some(slot) = app.ws_slots.take(ip) else {
        tracing::info!(%ip, "refused websocket: too many open connections");
        return (StatusCode::SERVICE_UNAVAILABLE, "too many open connections").into_response();
    };
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let id = app.engine.next_client_id();
            tracing::info!(client = id, %ip, "websocket connected");
            session(socket, app.engine, Origin::Web(id), admin).await;
            drop(slot);
            tracing::info!(client = id, %ip, "websocket disconnected");
        })
}

fn parse_ws_command(text: &str) -> Result<Command, String> {
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(format!("message is larger than {MAX_MESSAGE_BYTES} bytes"));
    }
    if super::body::has_forbidden_control(text) {
        return Err("invalid command: control characters are not allowed".into());
    }
    let command: Command =
        serde_json::from_str(text).map_err(|e| format!("invalid command: {e}"))?;
    command.validate()?;
    Ok(command)
}

#[derive(Debug, PartialEq, Eq)]
struct SendFailed;

async fn send_msg<S>(sink: &mut S, msg: Message, limit: Duration) -> Result<(), SendFailed>
where
    S: Sink<Message> + Unpin,
{
    match tokio::time::timeout(limit, sink.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(SendFailed),
        Err(_) => {
            tracing::info!("websocket send timed out, closing slow client");
            Err(SendFailed)
        }
    }
}

async fn send_event(socket: &mut WebSocket, event: &ServerEvent) -> Result<(), SendFailed> {
    match serde_json::to_string(event) {
        Ok(text) => send_msg(socket, Message::Text(text.into()), SEND_TIMEOUT).await,
        Err(e) => {
            tracing::error!(error = %e, "cannot serialise event");
            Ok(())
        }
    }
}

async fn send_initial(socket: &mut WebSocket, engine: &EngineHandle) -> Result<(), SendFailed> {
    let events = engine.initial_events().await.map_err(|_| SendFailed)?;
    for ev in &events {
        send_event(socket, ev).await?;
    }
    Ok(())
}

async fn session(mut socket: WebSocket, engine: EngineHandle, me: Origin, admin: bool) {
    let mut rx = engine.subscribe();
    if send_initial(&mut socket, &engine).await.is_err() {
        return;
    }

    let mut ping = tokio::time::interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let mut last_meter: Option<Instant> = None;

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let Some(Ok(msg)) = incoming else { break };
                match msg {
                    Message::Text(text) => match parse_ws_command(text.as_str()) {
                        Ok(cmd) if !admin && super::admin::needs_admin(&cmd) => {
                            let err = ServerEvent::Error { message: super::admin::NOT_PAIRED.into() };
                            if send_event(&mut socket, &err).await.is_err() {
                                break;
                            }
                        }
                        Ok(cmd) => {
                            if engine.command(me, cmd).await.is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let err = ServerEvent::Error { message: e };
                            if send_event(&mut socket, &err).await.is_err() {
                                break;
                            }
                        }
                    },
                    Message::Close(_) => break,
                    Message::Binary(_) | Message::Ping(_) | Message::Pong(_) => {}
                }
            }
            ev = rx.recv() => match ev {
                Ok(env) => {
                    if !env.is_for(me) {
                        continue;
                    }
                    match &env.event {
                        ServerEvent::Changed { .. } if env.origin == me => continue,
                        ServerEvent::Meters { .. } | ServerEvent::MeterRaw { .. } => {
                            let now = Instant::now();
                            if last_meter.is_some_and(|t| now.duration_since(t) < METER_MIN_INTERVAL) {
                                continue;
                            }
                            last_meter = Some(now);
                        }
                        _ => {}
                    }
                    if send_event(&mut socket, &env.event).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(n)) => {
                    tracing::warn!(skipped = n, "websocket client lagged, resyncing");
                    if send_initial(&mut socket, &engine).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Closed) => break,
            },
            _ = ping.tick() => {
                if send_msg(&mut socket, Message::Ping(Vec::new().into()), SEND_TIMEOUT).await.is_err() {
                    break;
                }
            }
        }
    }
    let close = Message::Close(Some(CloseFrame {
        code: 1000,
        reason: "bye".into(),
    }));
    let _ = send_msg(&mut socket, close, SEND_TIMEOUT).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ip_prefers_forwarded_only_when_trusted() {
        let peer: SocketAddr = "192.0.2.1:5000".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.9, 198.51.100.7"),
        );
        assert_eq!(client_ip(peer, &h, true).to_string(), "198.51.100.7");
        assert_eq!(client_ip(peer, &h, false).to_string(), "192.0.2.1");
        h.insert("x-forwarded-for", HeaderValue::from_static("garbage"));
        assert_eq!(client_ip(peer, &h, true).to_string(), "192.0.2.1");
    }

    fn hm(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn origin_rules() {
        let cfg = WebConfig {
            trust_forwarded_headers: false,
            allowed_origins: vec!["https://Mixer.Example.com".into()],
            ..WebConfig::default()
        };
        let ok = |p: &[(&'static str, &'static str)]| origin_allowed(&hm(p), &cfg);
        assert!(ok(&[("host", "pi.local:8080")]));
        assert!(ok(&[
            ("host", "pi.local:8080"),
            ("origin", "http://pi.local:8080")
        ]));
        assert!(ok(&[
            ("host", "PI.local"),
            ("origin", "http://pi.LOCAL:80")
        ]));
        assert!(!ok(&[
            ("host", "pi.local:8080"),
            ("origin", "http://evil.example")
        ]));
        assert!(!ok(&[
            ("host", "pi.local:8080"),
            ("origin", "http://pi.local")
        ]));
        assert!(ok(&[
            ("host", "x"),
            ("origin", "https://mixer.example.com")
        ]));
        assert!(!ok(&[
            ("host", "x"),
            ("origin", "http://mixer.example.com")
        ]));
        assert!(!ok(&[("host", "x"), ("origin", "null")]));
        assert!(!ok(&[("host", "x"), ("origin", "http://x/path")]));
        assert!(!ok(&[("host", "x"), ("origin", "ftp://x")]));
        assert!(!ok(&[("host", "x"), ("origin", "http://")]));
        let fwd = [
            ("host", "internal"),
            ("x-forwarded-host", "pub.example"),
            ("origin", "https://pub.example"),
        ];
        assert!(!ok(&fwd));
        let trusted = WebConfig {
            trust_forwarded_headers: true,
            ..cfg
        };
        assert!(origin_allowed(&hm(&fwd), &trusted));
    }

    struct Stalled;
    impl Sink<Message> for Stalled {
        type Error = ();
        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), ()>> {
            std::task::Poll::Pending
        }
        fn start_send(self: std::pin::Pin<&mut Self>, _: Message) -> Result<(), ()> {
            Ok(())
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), ()>> {
            std::task::Poll::Pending
        }
        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), ()>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn send_to_stalled_sink_times_out() {
        let mut sink = Stalled;
        let r = send_msg(
            &mut sink,
            Message::Text("x".into()),
            Duration::from_millis(100),
        )
        .await;
        assert_eq!(r, Err(SendFailed));
    }

    #[test]
    fn host_names_an_outside_attacker_could_own_are_refused() {
        let cfg = WebConfig {
            mdns_hostname: "Cuemix-Web".into(),
            allowed_hosts: vec!["mixer.example.net".into(), "Proxy.Example.org:443".into()],
            allowed_origins: vec!["https://studio.example.com:8443".into()],
            ..WebConfig::default()
        };
        let ok = |raw: &str| host_part(raw).is_some_and(|h| host_allowed(&h, &cfg));
        for good in [
            "192.0.2.10:8080",
            "127.0.0.1",
            "[::1]:8080",
            "[FE80::1]",
            "localhost:8080",
            "cuemix-web.local",
            "CUEMIX-WEB.LOCAL.:8080",
            "other-box.local",
            "cuemix-web",
            "mixer.example.net:8080",
            "proxy.example.org",
            "studio.example.com",
        ] {
            assert!(ok(good), "{good}");
        }
        for bad in [
            "rebind.attacker.example",
            "rebind.attacker.example:8080",
            "cuemix-web.local.attacker.example",
            "localhost.attacker.example",
            ".local",
            "local",
            "127.0.0.1.nip.io",
            "mixer.example.net.attacker.example",
            "",
            "a b",
            "x:y:z",
            "127.0.0.1:70000",
            "127.0.0.1:",
            "[::1",
            "[::1]x",
            "[nothex]",
            "u@127.0.0.1",
            "127.0.0.1/x",
            "\u{0}",
        ] {
            assert!(!ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn security_headers_name_only_this_server_for_websockets() {
        let csp_of = |host: Option<&str>| {
            let mut h = HeaderMap::new();
            security_headers(&mut h, host);
            assert_eq!(
                h.get(header::X_FRAME_OPTIONS).map(|v| v.as_bytes()),
                Some(&b"DENY"[..])
            );
            h.get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let csp = csp_of(Some("cuemix-web.local:8080"));
        assert!(
            csp.contains(
                "connect-src 'self' ws://cuemix-web.local:8080 wss://cuemix-web.local:8080;"
            ),
            "{csp}"
        );
        assert!(csp.contains("frame-ancestors 'none'"));
        let csp = csp_of(Some("x; script-src *"));
        assert!(csp.contains("connect-src 'self';"), "{csp}");
        assert!(!csp.contains("script-src *"), "{csp}");
    }

    #[test]
    fn websocket_frames_are_checked_before_dispatch() {
        assert!(parse_ws_command(r#"{"cmd":"list_presets"}"#).is_ok());
        assert!(parse_ws_command("{\"cmd\":\n\"list_presets\"}").is_ok());
        for bad in [
            "",
            "null",
            "[]",
            "{}",
            r#"{"cmd":"list_presets"} x"#,
            r#"{"cmd":"load_preset","name":"../x"}"#,
            r#"{"cmd":"load_preset","name":"a/b"}"#,
            r#"{"cmd":"save_preset","name":"a\u0000b"}"#,
            r#"{"cmd":"save_preset","name":"\u202egnp"}"#,
            r#"{"cmd":"import_preset","name":"..","text":"{}"}"#,
            r#"{"cmd":"set_label","ch":0,"label":{"name":"a\u202eb","color":null}}"#,
            r#"{"cmd":"set_label","ch":0,"label":{"name":"ok","color":"red"}}"#,
            r#"{"cmd":"set","param":"main_vol","db":"x"}"#,
            "{\"cmd\":\"list_presets\"}\0",
            "{\"cmd\":\"list_\x1bpresets\"}",
        ] {
            assert!(parse_ws_command(bad).is_err(), "{bad:?}");
        }
        let big = format!(
            r#"{{"cmd":"import_preset","name":"x","text":"{}"}}"#,
            "a".repeat(MAX_MESSAGE_BYTES)
        );
        assert!(parse_ws_command(&big).is_err());
    }

    #[test]
    fn host_parsing_table() {
        let long = "a".repeat(300);
        let too_long = "a".repeat(301);
        for (raw, want) in [
            ("example.org", Some("example.org")),
            (" Example.ORG. ", Some("example.org")),
            ("example.org:8080", Some("example.org")),
            ("example.org:65535", Some("example.org")),
            ("example.org:65536", None),
            ("example.org:", None),
            ("example.org:+80", None),
            ("example.org:80:80", None),
            ("192.0.2.1:80", Some("192.0.2.1")),
            ("[2001:DB8::1]", Some("[2001:db8::1]")),
            ("[2001:db8::1]:8080", Some("[2001:db8::1]")),
            ("[2001:db8::1]8080", None),
            ("[2001:db8::1]:", None),
            ("[2001:db8::1", None),
            ("[example.org]", None),
            ("", None),
            ("   ", None),
            (".", None),
            (":80", None),
            ("a b", None),
            ("a\tb", None),
            ("a\u{1b}b", None),
            ("a/b", None),
            ("a?b", None),
            ("a#b", None),
            ("a@b", None),
            ("a\\b", None),
            ("a,b", None),
            ("a\"b", None),
            ("a<b", None),
            ("a>b", None),
            (long.as_str(), Some(long.as_str())),
            (too_long.as_str(), None),
        ] {
            assert_eq!(host_part(raw).as_deref(), want, "{raw:?}");
        }
    }

    #[test]
    fn every_web_setting_reaches_the_server() {
        let cfg: Config = toml::from_str(
            r#"
            [web]
            trust_forwarded_headers = true
            allowed_origins = ["https://a.example"]
            allowed_hosts = ["b.example"]
            admin_token = "auto"
            [network]
            mdns_hostname = "c-mixer"
            [storage]
            update_prefs_file = "prefs.json"
            [update]
            channel = "prerelease"
            status_file = "status.json"
            "#,
        )
        .expect("config");
        assert_eq!(cfg.web.admin_token, "auto");
        let web = WebConfig::from_config(&cfg);
        assert!(web.trust_forwarded_headers);
        assert_eq!(web.allowed_origins, ["https://a.example"]);
        assert_eq!(web.allowed_hosts, ["b.example"]);
        assert_eq!(web.mdns_hostname, "c-mixer");
        assert_eq!(
            web.update_prefs_file,
            std::path::PathBuf::from("prefs.json")
        );
        assert_eq!(web.update.channel, "prerelease");
        assert_eq!(
            web.update.status_file,
            std::path::PathBuf::from("status.json")
        );
    }

    #[test]
    fn websocket_slots_are_counted_and_released() {
        let slots = std::sync::Arc::new(WsSlots::default());
        let ip = |n: u8| IpAddr::V4(Ipv4Addr::new(192, 0, 2, n));
        let mut held = Vec::new();
        for n in 0..4 {
            for _ in 0..16 {
                held.push(slots.take(ip(n)).expect("free slot"));
            }
            assert!(slots.take(ip(n)).is_none(), "per address");
        }
        assert!(slots.take(ip(9)).is_none(), "64 in total");
        held.pop();
        let again = slots.take(ip(9)).expect("released");
        drop(again);
        held.clear();
        assert!(slots.open.lock().expect("lock").is_empty());
    }
}
