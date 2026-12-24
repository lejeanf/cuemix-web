use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::body::{check_json_content_type, parse_json, refuse};
use super::server::{origin_allowed, AppState, WebConfig};

pub const INSTALL_HEADER: &str = "x-cuemix-update";

pub(super) const MAX_BODY_BYTES: usize = 1024;
const MAX_RELEASES: usize = 20;
const MAX_TAG_BYTES: usize = 64;
pub(super) const MIN_PIN_VERSION: &str = "1.0.1";
pub(super) const INSTALL_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(30);
const FEATURE_PIN: &str = "pin";
const FEATURE_CHECK: &str = "check";
pub(super) const CHECK_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(30);
const CHECK_REQUEST_NAME: &str = "update-check-request";

async fn read_json(path: &Path) -> Option<Value> {
    let text = tokio::fs::read_to_string(path).await.ok()?;
    serde_json::from_str(&text).ok()
}

async fn read_result(path: &Path) -> Option<Value> {
    let text = tokio::fs::read_to_string(path).await.ok()?;
    let mut parts = text.split_whitespace();
    let code: i32 = parts.next()?.parse().ok()?;
    let at = parts.next().unwrap_or_default();
    let version = parts.next().filter(|t| valid_tag(t));
    let outcome = match code {
        0 => "ok",
        5 => "rolled_back",
        6 => "rollback_failed",
        4 => "busy",
        _ => "failed",
    };
    Some(json!({ "code": code, "outcome": outcome, "at": at, "version": version }))
}

pub(super) fn valid_tag(tag: &str) -> bool {
    if tag.len() > MAX_TAG_BYTES {
        return false;
    }
    let Some(rest) = tag.strip_prefix('v') else {
        return false;
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| {
            !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
        })
}

fn parse_version(v: &str) -> Option<(u64, u64, u64, Vec<&str>)> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, pre.split('.').collect()),
        None => (v, Vec::new()),
    };
    let mut nums = core.split('.').map(|p| p.parse::<u64>().ok());
    let parsed = (nums.next()??, nums.next()??, nums.next()??);
    if nums.next().is_some() {
        return None;
    }
    Some((parsed.0, parsed.1, parsed.2, pre))
}

fn cmp_versions(a: &str, b: &str) -> Ordering {
    let (Some(a), Some(b)) = (parse_version(a), parse_version(b)) else {
        return parse_version(a).is_some().cmp(&parse_version(b).is_some());
    };
    (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)).then_with(|| {
        match (a.3.is_empty(), b.3.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        for (x, y) in a.3.iter().zip(&b.3) {
            let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => x.cmp(y),
            };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        a.3.len().cmp(&b.3.len())
    })
}

#[derive(Debug)]
pub struct Cooldown {
    last: std::sync::Mutex<Option<std::time::Instant>>,
    period: std::time::Duration,
}

impl Cooldown {
    pub fn new(period: std::time::Duration) -> Self {
        Self {
            last: std::sync::Mutex::new(None),
            period,
        }
    }

    fn remaining(&self) -> Option<u64> {
        let last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let wait = self
            .period
            .checked_sub(last.as_ref()?.elapsed())
            .filter(|d| !d.is_zero())?;
        Some(wait.as_secs() + 1)
    }

    fn mark(&self) {
        *self.last.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub prerelease: bool,
    pub published_at: Option<String>,
}

fn valid_timestamp(t: &str) -> bool {
    t.len() <= 40
        && t.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'T' | b'Z' | b'.' | b'+'))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct StatusView {
    releases: Vec<Release>,
    latest_stable: Option<String>,
    latest_pre: Option<String>,
    pinning: bool,
    check_on_request: bool,
    lists_releases: bool,
    floor: String,
}

fn tag_field(status: &Value, key: &str) -> Option<String> {
    status
        .get(key)?
        .as_str()
        .filter(|t| valid_tag(t))
        .map(str::to_owned)
}

fn floor(status: &Value) -> String {
    match tag_field(status, "min_version") {
        Some(t) if cmp_versions(&t, MIN_PIN_VERSION) == Ordering::Greater => {
            t.trim_start_matches('v').to_owned()
        }
        _ => MIN_PIN_VERSION.to_owned(),
    }
}

fn has_feature(status: &Value, name: &str) -> bool {
    status
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|f| f.iter().any(|x| x.as_str() == Some(name)))
}

fn view(status: &Value) -> StatusView {
    let floor = floor(status);
    let releases: Vec<Release> = status
        .get("releases")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|r| {
                    let tag = r.get("tag")?.as_str().filter(|t| valid_tag(t))?;
                    let published_at = r
                        .get("published_at")
                        .and_then(Value::as_str)
                        .filter(|t| valid_timestamp(t))
                        .map(str::to_owned);
                    Some(Release {
                        tag: tag.to_owned(),
                        version: tag.trim_start_matches('v').to_owned(),
                        prerelease: r
                            .get("prerelease")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                            || tag.contains('-'),
                        published_at,
                    })
                })
                .filter(|r| cmp_versions(&r.tag, &floor) != Ordering::Less)
                .take(MAX_RELEASES)
                .collect()
        })
        .unwrap_or_default();
    StatusView {
        lists_releases: status.get("releases").is_some() || status.get("latest_stable").is_some(),
        pinning: has_feature(status, FEATURE_PIN),
        check_on_request: has_feature(status, FEATURE_CHECK),
        latest_stable: tag_field(status, "latest_stable"),
        latest_pre: tag_field(status, "latest_pre"),
        releases,
        floor,
    }
}

fn candidate(view: &StatusView, show_prerelease: bool) -> Option<&str> {
    let stable = view.latest_stable.as_deref();
    let pre = if show_prerelease {
        view.latest_pre.as_deref()
    } else {
        None
    };
    match (stable, pre) {
        (Some(s), Some(p)) => Some(if cmp_versions(p, s) == Ordering::Greater {
            p
        } else {
            s
        }),
        (s, p) => s.or(p),
    }
}

async fn show_prerelease(cfg: &WebConfig) -> bool {
    read_json(&cfg.update_prefs_file)
        .await
        .and_then(|v| v.get("show_prerelease").and_then(Value::as_bool))
        .unwrap_or(matches!(
            cfg.update.channel.as_str(),
            "prerelease" | "pre" | "alpha" | "beta"
        ))
}

async fn pending_version(path: &Path) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut buf = Vec::new();
    file.take(MAX_TAG_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .await
        .ok()?;
    let text = String::from_utf8(buf).ok()?;
    let tag = text.trim();
    valid_tag(tag).then(|| tag.to_owned())
}

pub(super) async fn status_json(cfg: &WebConfig) -> Value {
    let u = &cfg.update;
    let status = read_json(&u.status_file).await;
    let show_pre = show_prerelease(cfg).await;
    let view = status.as_ref().map(view).unwrap_or_default();
    let installed = env!("CARGO_PKG_VERSION");

    let (latest, update_available) = match candidate(&view, show_pre) {
        Some(tag) => (
            Some(tag.to_owned()),
            cmp_versions(tag, installed) == Ordering::Greater,
        ),
        None => {
            let tag = status.as_ref().and_then(|s| tag_field(s, "tag"));
            let flag = status
                .as_ref()
                .and_then(|s| s.get("update_available"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let newer = tag
                .as_deref()
                .is_some_and(|t| cmp_versions(t, installed) == Ordering::Greater);
            (tag, flag && newer)
        }
    };
    let latest = latest.map(|tag| {
        json!({
            "tag": tag,
            "version": tag.trim_start_matches('v'),
            "prerelease": tag.contains('-'),
        })
    });

    json!({
        "installed": installed,
        "channel": if show_pre { "prerelease" } else { "stable" },
        "enabled": status.is_some(),
        "version_pinning": view.pinning,
        "check_now": view.check_on_request,
        "check_pending": tokio::fs::try_exists(check_request_file(u)).await.unwrap_or(false),
        "show_prerelease": show_pre,
        "update_available": update_available,
        "latest": latest,
        "latest_stable": view.latest_stable,
        "latest_pre": view.latest_pre,
        "releases": view.releases,
        "min_version": format!("v{}", if view.floor.is_empty() { MIN_PIN_VERSION } else { &view.floor }),
        "status": status,
        "pending": tokio::fs::try_exists(&u.request_file).await.unwrap_or(false),
        "pending_version": pending_version(&u.request_file).await,
        "last_result": read_result(&u.result_file).await,
    })
}

pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if !origin_allowed(&headers, &app.cfg) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    Json(status_json(&app.cfg).await).into_response()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrefsBody {
    show_prerelease: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallBody {
    version: Option<String>,
}

pub(super) async fn save_prefs(cfg: &WebConfig, body: &[u8]) -> (StatusCode, String) {
    let PrefsBody { show_prerelease } = match parse_json(
        body,
        MAX_BODY_BYTES,
        "expected {\"show_prerelease\": true|false}",
    ) {
        Ok(b) => b,
        Err(refused) => return refused,
    };
    let text = json!({ "show_prerelease": show_prerelease }).to_string();
    if let Some(parent) = cfg.update_prefs_file.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    match crate::presets::write_atomic(&cfg.update_prefs_file, text.as_bytes()).await {
        Ok(()) => (StatusCode::OK, text),
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "cannot save the update preferences");
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot save the update preferences",
            )
        }
    }
}

pub(super) async fn put_prefs(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refused) = write_guard(&app, &headers, &body) {
        return refused;
    }
    if let Err(refused) = check_json_content_type(&headers) {
        return refused.into_response();
    }
    let (code, text) = save_prefs(&app.cfg, &body).await;
    let mut response = (code, text).into_response();
    if code == StatusCode::OK {
        response.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
    }
    response
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

async fn queue_request(path: &Path, content: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "update-request".to_owned());
    let tmp: PathBuf = path.with_file_name(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
    ));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .await?;
    let written = async {
        file.write_all(content.as_bytes()).await?;
        file.sync_all().await?;
        drop(file);
        tokio::fs::hard_link(&tmp, path).await
    }
    .await;
    let _ = tokio::fs::remove_file(&tmp).await;
    written
}

pub(super) async fn queue_install(
    cfg: &WebConfig,
    gate: &Cooldown,
    body: &[u8],
) -> (StatusCode, String) {
    let u = &cfg.update;
    let Some(status) = read_json(&u.status_file).await else {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "updates are not set up on this machine (run the setup script's update units)",
        );
    };
    let version: Option<String> = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        match parse_json::<InstallBody>(
            body,
            MAX_BODY_BYTES,
            "expected {\"version\": \"vX.Y.Z\"} or no body",
        ) {
            Ok(b) => b.version,
            Err(refused) => return refused,
        }
    };
    let content = match &version {
        None => String::new(),
        Some(tag) => {
            if !valid_tag(tag) {
                return refuse(StatusCode::BAD_REQUEST, "not a release tag (vX.Y.Z[-pre])");
            }
            let view = view(&status);
            if !view.pinning {
                return refuse(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "this machine's updater cannot install a chosen version yet: run the setup script's --update (deploy/proxmox-setup.sh --update, or deploy/linux-setup.sh) to refresh it",
                );
            }
            if cmp_versions(tag, &view.floor) == Ordering::Less {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "releases older than v{} cannot be installed: they lack security or serious bug fixes",
                        view.floor
                    ),
                );
            }
            if !view.releases.iter().any(|r| &r.tag == tag) {
                return refuse(StatusCode::BAD_REQUEST, "that release is not in the list");
            }
            if cmp_versions(tag, env!("CARGO_PKG_VERSION")) == Ordering::Equal {
                return refuse(StatusCode::BAD_REQUEST, "that version is already installed");
            }
            tag.clone()
        }
    };
    if let Some(secs) = gate.remaining() {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            format!("an install was just requested: try again in {secs} s"),
        );
    }
    match queue_request(&u.request_file, &content).await {
        Ok(()) => {
            gate.mark();
            tracing::info!(version = ?version, "update requested from the web UI");
            (StatusCode::ACCEPTED, "update requested".to_owned())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            refuse(StatusCode::CONFLICT, "an update is already in progress")
        }
        Err(e) => {
            tracing::warn!(error = %e, path = %u.request_file.display(), "cannot create the update request");
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot create the update request",
            )
        }
    }
}

fn write_guard(app: &AppState, headers: &HeaderMap, body: &[u8]) -> Option<Response> {
    if !origin_allowed(headers, &app.cfg) {
        return Some((StatusCode::FORBIDDEN, "origin not allowed").into_response());
    }
    if !headers.contains_key(INSTALL_HEADER) {
        return Some((StatusCode::FORBIDDEN, "missing x-cuemix-update header").into_response());
    }
    if !super::admin::is_admin(headers, &app.cfg) {
        return Some((StatusCode::UNAUTHORIZED, super::admin::NOT_PAIRED).into_response());
    }
    if body.len() > MAX_BODY_BYTES {
        return Some((StatusCode::PAYLOAD_TOO_LARGE, "body is too large").into_response());
    }
    None
}

pub(super) async fn install(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refused) = write_guard(&app, &headers, &body) {
        return refused;
    }
    if !body.iter().all(u8::is_ascii_whitespace) {
        if let Err(refused) = check_json_content_type(&headers) {
            return refused.into_response();
        }
    }
    queue_install(&app.cfg, &app.gate, &body)
        .await
        .into_response()
}

fn check_request_file(u: &crate::config::Update) -> PathBuf {
    u.request_file.with_file_name(CHECK_REQUEST_NAME)
}

pub(super) async fn queue_check(
    cfg: &WebConfig,
    gate: &Cooldown,
    body: &[u8],
) -> (StatusCode, String) {
    let u = &cfg.update;
    let Some(status) = read_json(&u.status_file).await else {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "updates are not set up on this machine (run the setup script's update units)",
        );
    };
    if !body.iter().all(u8::is_ascii_whitespace) {
        return refuse(StatusCode::BAD_REQUEST, "no body expected");
    }
    if !view(&status).check_on_request {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "this machine's updater cannot check on request yet: run the setup script's --update (deploy/proxmox-setup.sh --update, or deploy/linux-setup.sh) to refresh it",
        );
    }
    let checked_at = status
        .get("checked_at")
        .and_then(Value::as_str)
        .filter(|t| valid_timestamp(t));
    let path = check_request_file(u);
    if let Some(secs) = gate.remaining() {
        let pending = tokio::fs::try_exists(&path).await.unwrap_or(false);
        let answer = json!({
            "requested": false,
            "pending": pending,
            "retry_after": secs,
            "checked_at": checked_at,
        });
        return (StatusCode::OK, answer.to_string());
    }
    match queue_request(&path, "").await {
        Ok(()) => tracing::info!("release check requested from the web UI"),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "cannot create the check request");
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "cannot create the check request",
            );
        }
    }
    gate.mark();
    let answer = json!({ "requested": true, "pending": true, "checked_at": checked_at });
    (StatusCode::ACCEPTED, answer.to_string())
}

pub(super) async fn check(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !origin_allowed(&headers, &app.cfg) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    if !headers.contains_key(INSTALL_HEADER) {
        return (StatusCode::FORBIDDEN, "missing x-cuemix-update header").into_response();
    }
    if !super::admin::is_admin(&headers, &app.cfg) {
        return (StatusCode::UNAUTHORIZED, super::admin::NOT_PAIRED).into_response();
    }
    if body.len() > MAX_BODY_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "body is too large").into_response();
    }
    let (code, text) = queue_check(&app.cfg, &app.check_gate, &body).await;
    let mut response = (code, text).into_response();
    if code.is_success() {
        response.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Update;
    use crate::test_tmp::{test_dir, TestDir};

    fn cfg_in(dir: &Path) -> WebConfig {
        WebConfig {
            update: Update {
                channel: "stable".into(),
                status_file: dir.join("update-status.json"),
                request_file: dir.join("update-request"),
                result_file: dir.join("update-result"),
            },
            update_prefs_file: dir.join("update-prefs.json"),
            ..WebConfig::default()
        }
    }

    fn status_text(installed: &str, pin: bool) -> String {
        json!({
            "installed": installed,
            "latest": "9.0.0", "tag": "v9.0.0", "channel": "stable",
            "update_available": true,
            "checked_at": "2026-11-25T10:00:00Z",
            "release_url": "https://example.test/r",
            "features": if pin { json!(["pin"]) } else { json!([]) },
            "latest_stable": "v9.0.0",
            "latest_pre": "v9.1.0-alpha.2",
            "releases": [
                {"tag":"v9.1.0-alpha.2","version":"9.1.0-alpha.2","prerelease":true,"published_at":"2026-11-25T09:00:00Z"},
                {"tag":"v9.0.0","version":"9.0.0","prerelease":false,"published_at":"2026-11-24T09:00:00Z"},
                {"tag":"v8.8.8","version":"8.8.8","prerelease":false,"published_at":"2026-11-01T09:00:00Z"},
            ],
        })
        .to_string()
    }

    async fn request_install(cfg: &WebConfig, body: &[u8]) -> (StatusCode, String) {
        queue_install(cfg, &Cooldown::new(std::time::Duration::ZERO), body).await
    }

    async fn setup(tag: &str, status: Option<String>) -> (WebConfig, TestDir) {
        let dir = test_dir("upd", tag);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let cfg = cfg_in(&dir);
        if let Some(s) = status {
            tokio::fs::write(&cfg.update.status_file, s).await.unwrap();
        }
        (cfg, dir)
    }

    #[tokio::test]
    async fn every_updater_exit_code_has_its_outcome() {
        let dir = test_dir("upd", "codes");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let p = dir.join("r");
        for (code, outcome) in [
            (0, "ok"),
            (1, "failed"),
            (2, "failed"),
            (3, "failed"),
            (4, "busy"),
            (5, "rolled_back"),
            (6, "rollback_failed"),
            (7, "failed"),
            (10, "failed"),
        ] {
            tokio::fs::write(&p, format!("{code} 2026-12-23T10:00:00Z v1.0.1\n"))
                .await
                .unwrap();
            let v = read_result(&p).await.unwrap();
            assert_eq!(v["code"], code);
            assert_eq!(v["outcome"], outcome, "{code}");
        }
    }

    #[tokio::test]
    async fn result_codes_map_to_outcomes() {
        let dir = test_dir("upd", "result");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let p = dir.join("r");
        tokio::fs::write(&p, "5 2026-11-15T20:00:00Z\n")
            .await
            .unwrap();
        let v = read_result(&p).await.unwrap();
        assert_eq!(v["outcome"], "rolled_back");
        assert_eq!(v["at"], "2026-11-15T20:00:00Z");
        assert_eq!(v["version"], Value::Null);
        tokio::fs::write(&p, "0 2026-11-15T20:00:00Z v0.5.2\n")
            .await
            .unwrap();
        let v = read_result(&p).await.unwrap();
        assert_eq!(v["outcome"], "ok");
        assert_eq!(v["version"], "v0.5.2");
        tokio::fs::write(&p, "0 2026-11-15T20:00:00Z $(reboot)\n")
            .await
            .unwrap();
        assert_eq!(read_result(&p).await.unwrap()["version"], Value::Null);
        tokio::fs::write(&p, "garbage").await.unwrap();
        assert!(read_result(&p).await.is_none());
    }

    #[test]
    fn tag_syntax() {
        for ok in [
            "v0.5.2",
            "v10.20.30",
            "v0.7.0-alpha.1",
            "v1.0.0-rc1",
            "v1.2.3-A.b.9",
        ] {
            assert!(valid_tag(ok), "{ok}");
        }
        for bad in [
            "",
            "v",
            "0.5.2",
            "v0.5",
            "v0.5.2.1",
            "v0.5.x",
            "v0.5.2-",
            "v0.5.2-a-b",
            "v0.5.2 ",
            "v0.5.2\n",
            "v0.5.2;reboot",
            "v0.5.2-$(id)",
            "../v0.5.2",
            "v0.5.2-\u{e9}",
            &format!("v1.0.0-{}", "a".repeat(60)),
        ] {
            assert!(!valid_tag(bad), "{bad:?}");
        }
    }

    #[test]
    fn version_precedence() {
        use Ordering::*;
        for (a, b, want) in [
            ("0.7.0", "0.6.0", Greater),
            ("v0.10.0", "0.9.0", Greater),
            ("0.7.0", "0.7.0", Equal),
            ("0.7.0", "0.7.0-alpha.1", Greater),
            ("0.7.0-alpha.2", "0.7.0-alpha.10", Less),
            ("0.7.0-alpha.1", "0.7.0-beta.1", Less),
            ("0.7.0-alpha", "0.7.0-alpha.1", Less),
            ("0.7.0-1", "0.7.0-alpha", Less),
            ("0.6.9", "0.7.0-alpha.1", Less),
        ] {
            assert_eq!(cmp_versions(a, b), want, "{a} vs {b}");
            assert_eq!(cmp_versions(b, a), want.reverse(), "{b} vs {a}");
        }
        assert_eq!(cmp_versions("junk", "0.1.0"), Less);
    }

    #[test]
    fn status_view_validates_every_field() {
        let v = view(&serde_json::from_str(&status_text("0.6.0", true)).unwrap());
        assert!(v.pinning && v.lists_releases);
        assert_eq!(v.releases.len(), 3);
        assert_eq!(v.releases[0].tag, "v9.1.0-alpha.2");
        assert!(v.releases[0].prerelease);
        assert_eq!(v.releases[1].version, "9.0.0");
        assert_eq!(v.latest_stable.as_deref(), Some("v9.0.0"));
        assert_eq!(v.latest_pre.as_deref(), Some("v9.1.0-alpha.2"));

        let hostile = json!({
            "features": ["pin"],
            "latest_stable": "v1.0.1; reboot",
            "latest_pre": 5,
            "releases": [
                {"tag": "v1.0.1", "published_at": "<script>"},
                {"tag": "latest"},
                {"tag": "v2.0.0-x", "prerelease": false},
                "junk",
            ]
        });
        let v = view(&hostile);
        assert_eq!(v.latest_stable, None);
        assert_eq!(v.latest_pre, None);
        assert_eq!(v.releases.len(), 2);
        assert_eq!(v.releases[0].published_at, None);
        assert!(
            v.releases[1].prerelease,
            "a hyphenated tag is a pre-release"
        );

        let many: Vec<Value> = (1..41)
            .map(|i| json!({"tag": format!("v1.0.{i}"), "prerelease": false}))
            .collect();
        assert_eq!(
            view(&json!({"releases": many})).releases.len(),
            MAX_RELEASES
        );

        let old = view(
            &json!({"installed":"0.6.0","latest":"0.7.0","tag":"v0.7.0","update_available":true}),
        );
        assert!(!old.pinning && !old.lists_releases && old.releases.is_empty());
    }

    #[tokio::test]
    async fn get_reports_releases_candidate_and_pinning() {
        let installed = env!("CARGO_PKG_VERSION");
        let (cfg, _dir) = setup("get", Some(status_text(installed, true))).await;
        let v = status_json(&cfg).await;
        assert_eq!(v["installed"], installed);
        assert_eq!(v["enabled"], true);
        assert_eq!(v["version_pinning"], true);
        assert_eq!(v["show_prerelease"], false);
        assert_eq!(v["channel"], "stable");
        assert_eq!(v["update_available"], true);
        assert_eq!(v["latest"]["tag"], "v9.0.0");
        assert_eq!(v["releases"].as_array().unwrap().len(), 3);
        assert_eq!(v["latest_stable"], "v9.0.0");
        assert_eq!(v["pending"], false);
        assert_eq!(v["pending_version"], Value::Null);

        let (code, _) = save_prefs(&cfg, br#"{"show_prerelease":true}"#).await;
        assert_eq!(code, StatusCode::OK);
        let v = status_json(&cfg).await;
        assert_eq!(v["show_prerelease"], true);
        assert_eq!(v["channel"], "prerelease");
        assert_eq!(v["latest"]["tag"], "v9.1.0-alpha.2");
        assert_eq!(v["latest"]["prerelease"], true);

        let running = format!("v{}", env!("CARGO_PKG_VERSION"));
        let older = json!({
            "features": ["pin"], "latest_stable": running, "latest_pre": format!("{running}-alpha.1"),
            "releases": [{"tag": running, "prerelease": false}],
        });
        tokio::fs::write(&cfg.update.status_file, older.to_string())
            .await
            .unwrap();
        let v = status_json(&cfg).await;
        assert_eq!(v["update_available"], false);
    }

    #[tokio::test]
    async fn old_root_side_reports_no_pinning_and_keeps_its_own_verdict() {
        let old = json!({
            "installed": "0.6.0", "latest": "9.0.0", "tag": "v9.0.0",
            "channel": "stable", "update_available": true,
            "checked_at": "2026-11-25T10:00:00Z"
        })
        .to_string();
        let (cfg, _dir) = setup("old", Some(old)).await;
        let v = status_json(&cfg).await;
        assert_eq!(v["version_pinning"], false);
        assert_eq!(v["enabled"], true);
        assert_eq!(v["update_available"], true);
        assert_eq!(v["latest"]["tag"], "v9.0.0");
        let older = json!({"tag": "v0.7.0", "update_available": true}).to_string();
        tokio::fs::write(&cfg.update.status_file, older)
            .await
            .unwrap();
        assert_eq!(status_json(&cfg).await["update_available"], false);
        let old = json!({
            "installed": "0.6.0", "latest": "9.0.0", "tag": "v9.0.0",
            "channel": "stable", "update_available": true,
        });
        tokio::fs::write(&cfg.update.status_file, old.to_string())
            .await
            .unwrap();
        assert_eq!(v["releases"], json!([]));
        let (code, msg) = request_install(&cfg, br#"{"version":"v0.5.2"}"#).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{msg}");
        let _ = tokio::fs::remove_file(&cfg.update.status_file).await;
        let v = status_json(&cfg).await;
        assert_eq!(v["enabled"], false);
        assert_eq!(v["version_pinning"], false);
        let (code, _) = request_install(&cfg, b"").await;
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn a_new_status_without_the_pin_marker_refuses_a_version() {
        let (cfg, _dir) = setup("nopin", Some(status_text("0.6.0", false))).await;
        let (code, msg) = request_install(&cfg, br#"{"version":"v8.8.8"}"#).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{msg}");
        assert!(!cfg.update.request_file.exists());
        let (code, _) = request_install(&cfg, b"").await;
        assert_eq!(code, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn install_body_is_validated_against_the_list() {
        let (cfg, dir) = setup("body", Some(status_text("0.6.0", true))).await;
        for (body, want) in [
            (&br#"{"version":"v7.7.7"}"#[..], StatusCode::BAD_REQUEST),
            (br#"{"version":"v8.8.8; reboot"}"#, StatusCode::BAD_REQUEST),
            (br#"{"version":"8.8.8"}"#, StatusCode::BAD_REQUEST),
            (br#"{"version":5}"#, StatusCode::BAD_REQUEST),
            (b"not json", StatusCode::BAD_REQUEST),
            (b"[]", StatusCode::BAD_REQUEST),
            (b"\"v8.8.8\"", StatusCode::BAD_REQUEST),
        ] {
            let (code, msg) = request_install(&cfg, body).await;
            assert_eq!(code, want, "{} -> {msg}", String::from_utf8_lossy(body));
            assert!(!cfg.update.request_file.exists());
        }
        let (code, _) = request_install(&cfg, br#"{"version":"v8.8.8"}"#).await;
        assert_eq!(code, StatusCode::ACCEPTED);
        assert_eq!(
            tokio::fs::read_to_string(&cfg.update.request_file)
                .await
                .unwrap(),
            "v8.8.8"
        );
        let v = status_json(&cfg).await;
        assert_eq!(v["pending"], true);
        assert_eq!(v["pending_version"], "v8.8.8");
        let (code, _) = request_install(&cfg, br#"{"version":"v9.0.0"}"#).await;
        assert_eq!(code, StatusCode::CONFLICT);
        assert_eq!(
            tokio::fs::read_to_string(&cfg.update.request_file)
                .await
                .unwrap(),
            "v8.8.8",
            "the queued request is untouched"
        );
        let mut left = Vec::new();
        let mut rd = tokio::fs::read_dir(&dir).await.unwrap();
        while let Some(e) = rd.next_entry().await.unwrap() {
            left.push(e.file_name().to_string_lossy().into_owned());
        }
        assert!(left.iter().all(|n| !n.ends_with(".tmp")), "{left:?}");
    }

    #[tokio::test]
    async fn no_body_means_the_newest_of_the_channel_and_an_empty_file() {
        let (cfg, _dir) = setup("empty", Some(status_text("0.6.0", true))).await;
        for body in [&b""[..], b"  \n", b"{}", br#"{"version":null}"#] {
            let (code, _) = request_install(&cfg, body).await;
            assert_eq!(code, StatusCode::ACCEPTED);
            assert_eq!(
                tokio::fs::metadata(&cfg.update.request_file)
                    .await
                    .unwrap()
                    .len(),
                0
            );
            tokio::fs::remove_file(&cfg.update.request_file)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn versions_below_the_floor_are_hidden_and_refused() {
        let status = json!({
            "features": ["pin"], "latest_stable": "v9.0.0",
            "releases": [
                {"tag": "v9.0.0", "prerelease": false},
                {"tag": "v1.0.2", "prerelease": false},
                {"tag": "v1.0.1", "prerelease": false},
                {"tag": "v1.0.0", "prerelease": false},
                {"tag": "v0.99.0", "prerelease": false},
                {"tag": "v0.7.2", "prerelease": false},
                {"tag": "v1.0.1-rc.1", "prerelease": true},
                {"tag": "v1.0.0-rc.1", "prerelease": true},
            ],
        });
        let tags: Vec<String> = view(&status).releases.into_iter().map(|r| r.tag).collect();
        assert_eq!(tags, vec!["v9.0.0", "v1.0.2", "v1.0.1"]);
        let (cfg, _dir) = setup("floor", Some(status.to_string())).await;
        assert_eq!(status_json(&cfg).await["min_version"], "v1.0.1");
        for old in ["v1.0.0", "v0.99.0", "v0.7.2", "v1.0.0-rc.1", "v1.0.1-rc.1"] {
            let body = format!(r#"{{"version":"{old}"}}"#);
            let (code, msg) = request_install(&cfg, body.as_bytes()).await;
            assert_eq!(code, StatusCode::BAD_REQUEST, "{old}");
            assert!(msg.contains("older than v1.0.1"), "{msg}");
            assert!(!cfg.update.request_file.exists());
        }
        let (code, msg) = request_install(&cfg, br#"{"version":"v1.0.1"}"#).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert!(msg.contains("already installed"), "{msg}");
        let (code, _) = request_install(&cfg, br#"{"version":"v1.0.2"}"#).await;
        assert_eq!(code, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn the_newest_release_can_raise_the_floor_but_never_lower_it() {
        let mut status = json!({
            "features": ["pin"], "latest_stable": "v9.0.0", "min_version": "v1.2.0",
            "releases": [
                {"tag": "v9.0.0", "prerelease": false},
                {"tag": "v1.2.0", "prerelease": false},
                {"tag": "v1.1.1", "prerelease": false},
            ],
        });
        let tags: Vec<String> = view(&status).releases.into_iter().map(|r| r.tag).collect();
        assert_eq!(tags, vec!["v9.0.0", "v1.2.0"]);
        let (cfg, _dir) = setup("floor-up", Some(status.to_string())).await;
        assert_eq!(status_json(&cfg).await["min_version"], "v1.2.0");
        let (code, msg) = request_install(&cfg, br#"{"version":"v1.1.1"}"#).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{msg}");
        assert!(msg.contains("older than v1.2.0"), "{msg}");
        for bad in [
            json!("v0.5.0"),
            json!("v1.0.0"),
            json!("1.2.0; x"),
            json!(1),
        ] {
            status["min_version"] = bad;
            assert_eq!(floor(&status), "1.0.1");
        }
    }

    #[tokio::test]
    async fn pinning_is_checked_before_the_list() {
        let (cfg, _dir) = setup("n4", Some(status_text("0.6.0", false))).await;
        let (code, _) = request_install(&cfg, br#"{"version":"v7.7.7"}"#).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn a_second_install_within_the_cooldown_is_refused() {
        let (cfg, _dir) = setup("cool", Some(status_text("0.6.0", true))).await;
        let gate = Cooldown::new(std::time::Duration::from_secs(30));
        let (code, _) = queue_install(&cfg, &gate, b"").await;
        assert_eq!(code, StatusCode::ACCEPTED);
        tokio::fs::remove_file(&cfg.update.request_file)
            .await
            .unwrap();
        let (code, msg) = queue_install(&cfg, &gate, b"").await;
        assert_eq!(code, StatusCode::TOO_MANY_REQUESTS, "{msg}");
        assert!(!cfg.update.request_file.exists());
        let fresh = Cooldown::new(std::time::Duration::from_secs(30));
        let (code, _) = queue_install(&cfg, &fresh, br#"{"version":"v7.7.7"}"#).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        let (code, _) = queue_install(&cfg, &fresh, b"").await;
        assert_eq!(code, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn channel_words_match_the_root_side() {
        let (mut cfg, _dir) = setup("words", None).await;
        for (word, want) in [
            ("prerelease", true),
            ("pre", true),
            ("alpha", true),
            ("beta", true),
            ("stable", false),
            ("", false),
        ] {
            cfg.update.channel = word.into();
            assert_eq!(show_prerelease(&cfg).await, want, "{word}");
        }
    }

    #[tokio::test]
    async fn concurrent_prefs_writes_do_not_collide() {
        let (cfg, dir) = setup("n5", None).await;
        let mut tasks = Vec::new();
        for i in 0..16 {
            let cfg = cfg.clone();
            tasks.push(tokio::spawn(async move {
                let body = if i % 2 == 0 {
                    &br#"{"show_prerelease":true}"#[..]
                } else {
                    &br#"{"show_prerelease":false}"#[..]
                };
                save_prefs(&cfg, body).await.0
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), StatusCode::OK);
        }
        let mut left = Vec::new();
        let mut rd = tokio::fs::read_dir(&dir).await.unwrap();
        while let Some(e) = rd.next_entry().await.unwrap() {
            left.push(e.file_name().to_string_lossy().into_owned());
        }
        assert!(left.iter().all(|n| !n.ends_with(".tmp")), "{left:?}");
    }

    #[tokio::test]
    async fn installing_the_running_version_is_refused() {
        let installed = env!("CARGO_PKG_VERSION");
        let status = json!({
            "features": ["pin"], "latest_stable": format!("v{installed}"),
            "releases": [{"tag": format!("v{installed}"), "prerelease": false}],
        })
        .to_string();
        let (cfg, _dir) = setup("same", Some(status)).await;
        let body = json!({"version": format!("v{installed}")}).to_string();
        let (code, msg) = request_install(&cfg, body.as_bytes()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{msg}");
    }

    #[tokio::test]
    async fn prefs_persist_and_seed_from_the_config_channel() {
        let (mut cfg, dir) = setup("prefs", None).await;
        assert!(!show_prerelease(&cfg).await);
        cfg.update.channel = "prerelease".into();
        assert!(
            show_prerelease(&cfg).await,
            "config channel seeds the default"
        );
        let (code, body) = save_prefs(&cfg, br#"{"show_prerelease":false}"#).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body, r#"{"show_prerelease":false}"#);
        assert!(!show_prerelease(&cfg).await);
        let (code, _) = save_prefs(&cfg, br#"{"show_prerelease":true}"#).await;
        assert_eq!(code, StatusCode::OK);
        cfg.update.channel = "stable".into();
        assert!(show_prerelease(&cfg).await);
        assert!(!dir.join("update-prefs.json.tmp").exists());
        for bad in [&b"{}"[..], br#"{"show_prerelease":"yes"}"#, b"true", b""] {
            let (code, _) = save_prefs(&cfg, bad).await;
            assert_eq!(code, StatusCode::BAD_REQUEST);
        }
        assert!(
            show_prerelease(&cfg).await,
            "a refused body changes nothing"
        );
        tokio::fs::write(&cfg.update_prefs_file, "{").await.unwrap();
        assert!(!show_prerelease(&cfg).await);
    }

    async fn raw(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        headers: &str,
        body: &str,
    ) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nhost: {addr}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let code = out
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let body = out.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned();
        (code, body)
    }

    async fn http(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        header: bool,
        body: &str,
    ) -> (u16, String) {
        let hdr = if header { "x-cuemix-update: 1\r\n" } else { "" };
        let headers = format!("{hdr}content-type: application/json\r\n");
        raw(addr, method, path, &headers, body).await
    }

    async fn start(
        cfg: &WebConfig,
        dir: &Path,
    ) -> (std::net::SocketAddr, crate::engine::ShutdownTrigger) {
        let (engine, _link, _task) = crate::engine::start(crate::engine::EngineConfig::for_dir(
            crate::state::Topology::default(),
            dir,
        ))
        .await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (trigger, shutdown) = crate::engine::shutdown_channel();
        tokio::spawn(super::super::server::serve(
            listener,
            engine,
            cfg.clone(),
            shutdown,
        ));
        (addr, trigger)
    }

    #[tokio::test]
    async fn routes_enforce_the_header_and_the_body_limit() {
        let (cfg, dir) = setup("http", Some(status_text("0.6.0", true))).await;
        let (addr, _trigger) = start(&cfg, &dir).await;

        let (code, body) = http(addr, "GET", "/api/update", false, "").await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["version_pinning"], true);
        assert_eq!(v["releases"].as_array().unwrap().len(), 3);

        assert_eq!(http(addr, "POST", "/api/update", false, "").await.0, 403);
        assert_eq!(
            http(
                addr,
                "PUT",
                "/api/update/prefs",
                false,
                r#"{"show_prerelease":true}"#
            )
            .await
            .0,
            403
        );
        assert!(!cfg.update.request_file.exists() && !cfg.update_prefs_file.exists());

        let big = format!(r#"{{"version":"v8.8.8","pad":"{}"}}"#, "x".repeat(2000));
        assert_eq!(http(addr, "POST", "/api/update", true, &big).await.0, 413);
        assert!(!cfg.update.request_file.exists());

        let (code, _) = http(
            addr,
            "PUT",
            "/api/update/prefs",
            true,
            r#"{"show_prerelease":true}"#,
        )
        .await;
        assert_eq!(code, 200);
        let (_, body) = http(addr, "GET", "/api/update", false, "").await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["show_prerelease"], true);

        assert_eq!(
            http(addr, "POST", "/api/update", true, r#"{"version":"v7.7.7"}"#)
                .await
                .0,
            400
        );
        assert_eq!(
            http(addr, "POST", "/api/update", true, r#"{"version":"v8.8.8"}"#)
                .await
                .0,
            202
        );
        assert_eq!(http(addr, "POST", "/api/update", true, "").await.0, 429);
    }

    #[tokio::test]
    async fn hostile_bodies_are_refused_before_anything_is_written() {
        let (cfg, _dir) = setup("hostile", Some(status_text("0.6.0", true))).await;
        for bad in [
            &b"{\"show_prerelease\":true,\"x\":1}"[..],
            br#"{"show_prerelease":"true"}"#,
            br#"{"show_prerelease":1}"#,
            br#"{"show_prerelease":null}"#,
            b"{}",
            b"[]",
            b"null",
            b"",
            b"{\"show_prerelease\":true}\0",
            b"\xff\xfe",
            b"{\"show_prerelease\":\ttrue}\x1b",
        ] {
            let (code, _) = save_prefs(&cfg, bad).await;
            assert_eq!(code.as_u16() / 100, 4, "{}", String::from_utf8_lossy(bad));
        }
        assert!(!cfg.update_prefs_file.exists());
        let big = vec![b' '; MAX_BODY_BYTES + 1];
        assert_eq!(
            save_prefs(&cfg, &big).await.0,
            StatusCode::PAYLOAD_TOO_LARGE
        );

        let gate = Cooldown::new(std::time::Duration::ZERO);
        for bad in [
            &br#"{"version":"v8.8.8","extra":true}"#[..],
            br#"{"version":5}"#,
            br#"{"version":["v8.8.8"]}"#,
            br#"{"version":"v8.8.8\n"}"#,
            br#"{"version":"v8.8.8\u0000"}"#,
            br#"{"version":"v8.8.8\r\nX: 1"}"#,
            br#"{"version":"v8.8.8/../../x"}"#,
            br#"{"version":"v8.8.8 "}"#,
            br#"{"version":"V0.8.1"}"#,
            br#"{"version":"v0.5"}"#,
            br#"{"version":"v8.8.8-"}"#,
            br#"{"version":"v8.8.8;rm -rf /"}"#,
            br#"{"version":"v8.8.8$(id)"}"#,
            "{\"version\":\"v0.5.\u{ff11}\"}".as_bytes(),
            "{\"version\":\"v8.8.8\u{202e}\"}".as_bytes(),
            b"{\"version\":\"v8.8.8\"}\0",
            br#"[]"#,
            br#""v8.8.8""#,
            b"v8.8.8",
            b"\xff",
        ] {
            let (code, _) = queue_install(&cfg, &gate, bad).await;
            assert_eq!(code.as_u16() / 100, 4, "{}", String::from_utf8_lossy(bad));
        }
        let long = format!(r#"{{"version":"v{}.0.0"}}"#, "9".repeat(80));
        assert_eq!(
            queue_install(&cfg, &gate, long.as_bytes()).await.0,
            StatusCode::BAD_REQUEST
        );
        assert!(!cfg.update.request_file.exists());
    }

    #[test]
    fn tags_are_ascii_anchored_and_bounded() {
        for bad in [
            "v1.2.3\n",
            "v1.2.3 ",
            " v1.2.3",
            "v1.2.3\0",
            "v1.2.3-\n",
            "v1.2.3-a_b",
            "v1.2.3-a/b",
            "v1.2.3+build",
            "v1.2",
            "v1.2.3.4",
            "v1..3",
            "v+1.2.3",
            "v1.2.\u{ff13}",
            "v1.2.3-\u{202e}",
            "V1.2.3",
            "1.2.3",
        ] {
            assert!(!valid_tag(bad), "{bad:?}");
        }
        assert!(valid_tag("v1.2.3") && valid_tag("v0.7.1-alpha.2"));
        let at_limit = format!("v1.2.3-{}", "a".repeat(MAX_TAG_BYTES - 7));
        assert_eq!(at_limit.len(), MAX_TAG_BYTES);
        assert!(valid_tag(&at_limit));
        assert!(!valid_tag(&format!("{at_limit}a")));
    }

    async fn http_ct(
        addr: std::net::SocketAddr,
        method: &str,
        path: &str,
        ct: Option<&str>,
        body: &str,
    ) -> u16 {
        let ct = ct
            .map(|c| format!("content-type: {c}\r\n"))
            .unwrap_or_default();
        raw(
            addr,
            method,
            path,
            &format!("x-cuemix-update: 1\r\n{ct}"),
            body,
        )
        .await
        .0
    }

    #[tokio::test]
    async fn bodies_need_a_json_content_type() {
        let (cfg, dir) = setup("ctype", Some(status_text("0.6.0", true))).await;
        let (addr, _trigger) = start(&cfg, &dir).await;

        let prefs = r#"{"show_prerelease":true}"#;
        for ct in [
            None,
            Some("text/plain"),
            Some("application/x-www-form-urlencoded"),
            Some("multipart/form-data; boundary=x"),
        ] {
            assert_eq!(
                http_ct(addr, "PUT", "/api/update/prefs", ct, prefs).await,
                415,
                "{ct:?}"
            );
            assert_eq!(
                http_ct(addr, "POST", "/api/update", ct, r#"{"version":"v8.8.8"}"#).await,
                415,
                "{ct:?}"
            );
        }
        assert!(!cfg.update_prefs_file.exists() && !cfg.update.request_file.exists());
        assert_eq!(
            http_ct(
                addr,
                "PUT",
                "/api/update/prefs",
                Some("application/json; charset=utf-8"),
                prefs
            )
            .await,
            200
        );
        assert_eq!(http_ct(addr, "POST", "/api/update", None, "").await, 202);
    }

    fn status_with_check() -> String {
        let mut v: Value = serde_json::from_str(&status_text("0.6.0", true)).unwrap();
        v["features"] = json!(["pin", "check"]);
        v.to_string()
    }

    fn check_file(cfg: &WebConfig) -> PathBuf {
        check_request_file(&cfg.update)
    }

    #[tokio::test]
    async fn check_needs_the_status_file_and_the_check_feature() {
        let gate = || Cooldown::new(std::time::Duration::ZERO);
        let (cfg, _dir) = setup("chk-none", None).await;
        let (code, _) = queue_check(&cfg, &gate(), b"").await;
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!check_file(&cfg).exists());

        let (cfg, _dir) = setup("chk-old", Some(status_text("0.6.0", true))).await;
        let (code, msg) = queue_check(&cfg, &gate(), b"").await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{msg}");
        assert!(!check_file(&cfg).exists());
        assert_eq!(status_json(&cfg).await["check_now"], false);

        let (cfg, _dir) = setup("chk-ok", Some(status_with_check())).await;
        assert_eq!(status_json(&cfg).await["check_now"], true);
        assert_eq!(status_json(&cfg).await["check_pending"], false);
        let (code, text) = queue_check(&cfg, &gate(), b" \n").await;
        assert_eq!(code, StatusCode::ACCEPTED);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["requested"], true);
        assert_eq!(v["checked_at"], "2026-11-25T10:00:00Z");
        assert_eq!(
            check_file(&cfg),
            cfg.update
                .request_file
                .with_file_name("update-check-request")
        );
        assert_eq!(tokio::fs::read(check_file(&cfg)).await.unwrap(), b"");
        assert!(!cfg.update.request_file.exists());
        assert_eq!(status_json(&cfg).await["check_pending"], true);
        let (code, _) = queue_check(&cfg, &gate(), b"").await;
        assert_eq!(code, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn check_refuses_a_body() {
        let (cfg, _dir) = setup("chk-body", Some(status_with_check())).await;
        let gate = Cooldown::new(std::time::Duration::from_secs(30));
        for bad in [&b"{}"[..], br#"{"version":"v9.0.0"}"#, b"x", b"\0"] {
            let (code, _) = queue_check(&cfg, &gate, bad).await;
            assert_eq!(code, StatusCode::BAD_REQUEST);
        }
        assert!(!check_file(&cfg).exists());
        assert_eq!(queue_check(&cfg, &gate, b"").await.0, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn a_check_inside_the_cooldown_reuses_the_last_answer() {
        let (cfg, _dir) = setup("chk-cool", Some(status_with_check())).await;
        let gate = Cooldown::new(CHECK_COOLDOWN);
        assert_eq!(queue_check(&cfg, &gate, b"").await.0, StatusCode::ACCEPTED);
        tokio::fs::remove_file(check_file(&cfg)).await.unwrap();
        let (code, text) = queue_check(&cfg, &gate, b"").await;
        assert_eq!(code, StatusCode::OK);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["requested"], false);
        assert_eq!(v["pending"], false);
        assert_eq!(v["checked_at"], "2026-11-25T10:00:00Z");
        let wait = v["retry_after"].as_u64().unwrap();
        assert!((1..=CHECK_COOLDOWN.as_secs()).contains(&wait), "{wait}");
        assert!(!check_file(&cfg).exists());
        let install_gate = Cooldown::new(INSTALL_COOLDOWN);
        assert_eq!(
            queue_install(&cfg, &install_gate, b"").await.0,
            StatusCode::ACCEPTED
        );
    }

    #[tokio::test]
    async fn a_hostile_checked_at_is_not_echoed() {
        let (cfg, _dir) = setup("chk-ts", None).await;
        let mut v: Value = serde_json::from_str(&status_with_check()).unwrap();
        v["checked_at"] = json!("<img src=x onerror=alert(1)>");
        tokio::fs::write(&cfg.update.status_file, v.to_string())
            .await
            .unwrap();
        let (code, text) = queue_check(&cfg, &Cooldown::new(std::time::Duration::ZERO), b"").await;
        assert_eq!(code, StatusCode::ACCEPTED);
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap()["checked_at"],
            Value::Null
        );
    }

    #[tokio::test]
    async fn the_check_route_needs_the_header_the_admin_token_and_a_small_body() {
        let (mut cfg, dir) = setup("chk-http", Some(status_with_check())).await;
        let secret = "5a".repeat(32);
        cfg.admin_token = crate::web::admin::AdminToken::parse(&secret);
        let (engine, _link, _task) = crate::engine::start(crate::engine::EngineConfig::for_dir(
            crate::state::Topology::default(),
            &dir,
        ))
        .await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (_trigger, shutdown) = crate::engine::shutdown_channel();
        tokio::spawn(super::super::server::serve(
            listener,
            engine,
            cfg.clone(),
            shutdown,
        ));
        let send = |headers: String, body: String| async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
            let req = format!(
                "POST /api/update/check HTTP/1.1\r\nhost: {addr}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            let code: u16 = out
                .split_whitespace()
                .nth(1)
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            (
                code,
                out.split("\r\n\r\n").nth(1).unwrap_or_default().to_owned(),
            )
        };
        let hdr = "x-cuemix-update: 1\r\n".to_owned();
        let auth = format!("{hdr}authorization: Bearer {secret}\r\n");

        assert_eq!(send(String::new(), String::new()).await.0, 403);
        assert_eq!(send(hdr.clone(), String::new()).await.0, 401);
        let wrong = format!("{hdr}authorization: Bearer {}\r\n", "00".repeat(32));
        assert_eq!(send(wrong, String::new()).await.0, 401);
        let cross = format!("{auth}origin: http://evil.example\r\n");
        assert_eq!(send(cross, String::new()).await.0, 403);
        assert_eq!(
            send(auth.clone(), "x".repeat(MAX_BODY_BYTES + 1)).await.0,
            413
        );
        assert_eq!(send(auth.clone(), "{}".to_owned()).await.0, 400);
        assert!(!check_file(&cfg).exists());

        let (code, body) = send(auth.clone(), String::new()).await;
        assert_eq!(code, 202);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["requested"],
            true
        );
        assert!(check_file(&cfg).exists());
        let (code, body) = send(auth, String::new()).await;
        assert_eq!(code, 200, "inside the cooldown");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["requested"],
            false
        );
    }

    #[test]
    fn a_cooldown_counts_whole_seconds_up() {
        let gate = Cooldown::new(std::time::Duration::from_secs(30));
        assert_eq!(gate.remaining(), None);
        gate.mark();
        assert_eq!(gate.remaining(), Some(30));
    }

    #[test]
    fn either_release_field_means_the_status_lists_releases() {
        assert!(view(&json!({"releases": []})).lists_releases);
        assert!(view(&json!({"latest_stable": "v9.0.0"})).lists_releases);
        assert!(!view(&json!({})).lists_releases);
    }

    #[tokio::test]
    async fn the_pending_version_is_never_a_truncated_tag() {
        let (cfg, _dir) = setup("pending", None).await;
        let path = &cfg.update.request_file;
        let longest = format!("v1.0.0-{}", "a".repeat(MAX_TAG_BYTES - 7));
        tokio::fs::write(path, &longest).await.unwrap();
        assert_eq!(pending_version(path).await, Some(longest.clone()));
        tokio::fs::write(path, format!("{longest}b")).await.unwrap();
        assert_eq!(pending_version(path).await, None);
    }

    #[tokio::test]
    async fn a_request_that_cannot_be_written_is_a_server_error() {
        let (mut cfg, dir) = setup("unwritable", Some(status_with_check())).await;
        cfg.update.request_file = dir.join("missing").join("update-request");
        assert_eq!(
            request_install(&cfg, b"").await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let gate = Cooldown::new(std::time::Duration::ZERO);
        assert_eq!(
            queue_check(&cfg, &gate, b"").await.0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[tokio::test]
    async fn the_body_limit_is_inclusive_on_both_write_routes() {
        let (cfg, dir) = setup("limit", Some(status_with_check())).await;
        let (addr, _trigger) = start(&cfg, &dir).await;
        for path in ["/api/update", "/api/update/check"] {
            let over = " ".repeat(MAX_BODY_BYTES + 1);
            assert_eq!(http(addr, "POST", path, true, &over).await.0, 413, "{path}");
            let full = " ".repeat(MAX_BODY_BYTES);
            assert_eq!(http(addr, "POST", path, true, &full).await.0, 202, "{path}");
        }
    }

    #[tokio::test]
    async fn saved_preferences_are_answered_as_json() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (cfg, dir) = setup("prefs-type", None).await;
        let (addr, _trigger) = start(&cfg, &dir).await;
        let body = r#"{"show_prerelease":true}"#;
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "PUT /api/update/prefs HTTP/1.1\r\nhost: {addr}\r\nx-cuemix-update: 1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let out = out.to_ascii_lowercase();
        assert!(out.starts_with("http/1.1 200"), "{out}");
        assert!(out.contains("content-type: application/json"), "{out}");
    }
}
