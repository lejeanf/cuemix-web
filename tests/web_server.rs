//! Integration tests for the Axum server (`/ws`, `/api/health`, embedded UI).

mod support;

use std::net::SocketAddr;
use std::time::Duration;
use support::tmp::{test_dir, TestDir};

use cuemix_web::engine::{self, shutdown_channel, DeviceLink, EngineConfig, ShutdownTrigger};
use cuemix_web::state::Topology;
use cuemix_web::web::server::{serve, WebConfig};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

const T: Duration = Duration::from_secs(3);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Harness {
    addr: SocketAddr,
    _dir: TestDir,
    _link: DeviceLink,
    _trigger: ShutdownTrigger,
}

async fn harness(tag: &str) -> Result<Harness, Box<dyn std::error::Error>> {
    harness_with(tag, None).await
}

/// The test server, optionally with an admin token.
async fn harness_with(
    tag: &str,
    admin_token: Option<cuemix_web::web::admin::AdminToken>,
) -> Result<Harness, Box<dyn std::error::Error>> {
    let dir = test_dir("web", tag);
    let (handle, link, _task) =
        engine::start(EngineConfig::for_dir(Topology::default(), &dir)).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (trigger, shutdown) = shutdown_channel();
    tokio::spawn(serve(
        listener,
        handle,
        WebConfig {
            trust_forwarded_headers: true,
            allowed_origins: vec!["http://mixer.example.com:8443".to_owned()],
            allowed_hosts: vec!["mixer.example.net".to_owned()],
            mdns_hostname: "cuemix-web".to_owned(),
            admin_token,
            // Writes stay in this test's directory.
            update_prefs_file: dir.join("update-prefs.json"),
            ..WebConfig::default()
        },
        shutdown,
    ));
    Ok(Harness {
        addr,
        _dir: dir,
        _link: link,
        _trigger: trigger,
    })
}

async fn connect(h: &Harness) -> Result<Ws, Box<dyn std::error::Error>> {
    let (ws, _) = tokio::time::timeout(T, connect_async(format!("ws://{}/ws", h.addr))).await??;
    Ok(ws)
}

/// Connect with an optional `Origin` header; returns the handshake status.
async fn connect_with_origin(
    h: &Harness,
    origin: Option<&str>,
) -> Result<u16, Box<dyn std::error::Error>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Error as WsErr;
    let mut req = format!("ws://{}/ws", h.addr).into_client_request()?;
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse()?);
    }
    match tokio::time::timeout(T, connect_async(req)).await? {
        Ok((_, resp)) => Ok(resp.status().as_u16()),
        Err(WsErr::Http(resp)) => Ok(resp.status().as_u16()),
        Err(e) => Err(e.into()),
    }
}

/// Next JSON text frame (pings etc. skipped).
async fn next_json(ws: &mut Ws) -> Result<Value, Box<dyn std::error::Error>> {
    loop {
        let msg = tokio::time::timeout(T, ws.next())
            .await?
            .ok_or("socket closed")??;
        if let Message::Text(t) = msg {
            return Ok(serde_json::from_str(t.as_ref())?);
        }
    }
}

async fn expect_silence(ws: &mut Ws) -> Result<(), Box<dyn std::error::Error>> {
    match tokio::time::timeout(Duration::from_millis(300), next_json(ws)).await {
        Err(_) => Ok(()),
        Ok(Ok(v)) => Err(format!("unexpected frame: {v}").into()),
        Ok(Err(e)) => Err(e),
    }
}

async fn drain_initial(ws: &mut Ws) -> Result<(), Box<dyn std::error::Error>> {
    // Snapshot, labels, presets, power, speaker plug, OSC settings.
    for _ in 0..6 {
        next_json(ws).await?;
    }
    Ok(())
}

struct HttpResp {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl HttpResp {
    fn header(&self, name: &str) -> Option<String> {
        self.headers.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_string())
        })
    }
}

async fn http_get(addr: SocketAddr, path: &str) -> Result<HttpResp, Box<dyn std::error::Error>> {
    http_request(addr, "GET", path, &[], None).await
}

async fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<HttpResp, Box<dyn std::error::Error>> {
    let mut s = TcpStream::connect(addr).await?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    // `Host: localhost` unless the test names its own.
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        req.push_str("Host: localhost\r\n");
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    req.push_str(body.unwrap_or_default());
    s.write_all(req.as_bytes()).await?;
    let mut raw = Vec::new();
    tokio::time::timeout(T, s.read_to_end(&mut raw)).await??;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("no header end")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .ok_or("no status")?
        .parse()?;
    let headers = head.lines().skip(1).collect::<Vec<_>>().join("\n");
    let mut body = raw[split + 4..].to_vec();
    // Connection: close with a chunked body would need decoding; axum sends
    // content-length for these in-memory bodies, so the raw tail is the body.
    if headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        body = Vec::new();
    }
    Ok(HttpResp {
        status,
        headers,
        body,
    })
}

#[tokio::test]
async fn ws_connect_receives_snapshot_labels_presets_in_order(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("order").await?;
    let mut ws = connect(&h).await?;
    assert_eq!(next_json(&mut ws).await?["event"], "snapshot");
    assert_eq!(next_json(&mut ws).await?["event"], "labels");
    assert_eq!(next_json(&mut ws).await?["event"], "presets");
    let p = next_json(&mut ws).await?;
    assert_eq!(p["event"], "power");
    assert_eq!(p["main"]["fading"], Value::Null);
    assert_eq!(p["main"]["plug"], Value::Null, "no plug set up");
    assert_eq!(p["phones"]["plug"], Value::Null);
    let sp = next_json(&mut ws).await?;
    assert_eq!(sp["event"], "speaker_plug");
    assert_eq!(sp["settings"]["enabled"], false);
    assert_eq!(sp["settings"]["kind"], "shelly_rpc");
    assert_eq!(sp["settings"]["warmup_ms"], 2000);
    assert_eq!(sp["urls"]["on"], "");
    assert_eq!(sp["state"], "unknown");
    let osc = next_json(&mut ws).await?;
    assert_eq!(osc["event"], "osc_settings");
    assert_eq!(osc["settings"]["listen"], "0.0.0.0:8000");
    assert_eq!(osc["settings"]["targets"], serde_json::json!([]));
    assert_eq!(osc["listening"], false, "no OSC bridge in this harness");
    assert_eq!(osc["error"], Value::Null);
    Ok(())
}

#[tokio::test]
async fn set_is_broadcast_to_others_but_not_echoed() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("set").await?;
    let mut a = connect(&h).await?;
    let mut b = connect(&h).await?;
    drain_initial(&mut a).await?;
    drain_initial(&mut b).await?;

    a.send(Message::text(
        r#"{"cmd":"set","param":"mix_vol","bus":0,"ch":3,"gain":0.5}"#,
    ))
    .await?;
    let ev = next_json(&mut b).await?;
    assert_eq!(ev["event"], "changed");
    assert_eq!(ev["params"][0]["param"], "mix_vol");
    assert_eq!(ev["params"][0]["ch"], 3);
    expect_silence(&mut a).await?;
    Ok(())
}

#[tokio::test]
async fn invalid_json_errors_only_to_sender() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("bad").await?;
    let mut a = connect(&h).await?;
    let mut b = connect(&h).await?;
    drain_initial(&mut a).await?;
    drain_initial(&mut b).await?;

    a.send(Message::text("{not json")).await?;
    let ev = next_json(&mut a).await?;
    assert_eq!(ev["event"], "error");
    assert!(ev["message"].is_string());
    expect_silence(&mut b).await?;
    // Binary frames are ignored.
    a.send(Message::binary(vec![1u8, 2, 3])).await?;
    expect_silence(&mut a).await?;
    // The removed room-test commands are unknown now.
    for cmd in [r#"{"cmd":"measure_start"}"#, r#"{"cmd":"measure_stop"}"#] {
        a.send(Message::text(cmd)).await?;
        let ev = next_json(&mut a).await?;
        assert_eq!(ev["event"], "error", "{cmd}");
        assert!(
            ev["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("invalid command")),
            "{ev}"
        );
    }
    expect_silence(&mut b).await?;
    Ok(())
}

#[tokio::test]
async fn save_preset_notifies_other_clients() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("preset").await?;
    let mut a = connect(&h).await?;
    let mut b = connect(&h).await?;
    drain_initial(&mut a).await?;
    drain_initial(&mut b).await?;

    a.send(Message::text(r#"{"cmd":"save_preset","name":"base"}"#))
        .await?;
    let s = next_json(&mut b).await?;
    assert_eq!(s["event"], "session");
    assert_eq!(s["active_preset"], "base");
    let p = next_json(&mut b).await?;
    assert_eq!(p["event"], "presets");
    assert_eq!(p["names"][0], "base");
    Ok(())
}

#[tokio::test]
async fn http_static_and_health() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("http").await?;

    let root = http_get(h.addr, "/").await?;
    assert_eq!(root.status, 200);
    assert!(root
        .header("content-type")
        .is_some_and(|c| c.starts_with("text/html")));
    assert_eq!(root.header("cache-control").as_deref(), Some("no-cache"));
    assert!(!root.body.is_empty());

    let spa = http_get(h.addr, "/some/spa/route").await?;
    assert_eq!(spa.status, 200);
    assert_eq!(spa.body, root.body);

    let health = http_get(h.addr, "/api/health").await?;
    assert_eq!(health.status, 200);
    let v: Value = serde_json::from_slice(&health.body)?;
    assert_eq!(v["status"], "ok");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["api"], 1, "the short HTTP API version");

    // Find a real asset referenced by index.html.
    let html = String::from_utf8_lossy(&root.body).to_string();
    let start = html
        .find("/assets/")
        .ok_or("no asset reference in index.html")?;
    let rest = &html[start..];
    let end = rest.find('"').ok_or("unterminated asset url")?;
    let asset = http_get(h.addr, &rest[..end]).await?;
    assert_eq!(asset.status, 200);
    let ct = asset.header("content-type").unwrap_or_default();
    assert!(
        ct.contains("javascript") || ct.contains("css"),
        "content-type {ct}"
    );
    assert_eq!(
        asset.header("cache-control").as_deref(),
        Some("public, max-age=31536000, immutable")
    );

    let missing = http_get(h.addr, "/assets/nope.js").await?;
    assert_eq!(missing.status, 404);
    Ok(())
}

#[tokio::test]
async fn path_traversal_never_serves_files() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("trav").await?;
    let index = http_get(h.addr, "/").await?;
    for p in [
        "/../Cargo.toml",
        "/..%2fCargo.toml",
        "/assets/../../Cargo.toml",
        "/%2e%2e/Cargo.toml",
        "/..\\Cargo.toml",
    ] {
        let r = http_get(h.addr, p).await?;
        let body = String::from_utf8_lossy(&r.body);
        assert!(!body.contains("[package]"), "{p} leaked a file");
        assert!(
            r.status == 404 || (r.status == 200 && r.body == index.body),
            "{p}: {}",
            r.status
        );
    }
    Ok(())
}

#[tokio::test]
async fn ws_origin_policy() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("origin").await?;
    let same = format!("http://{}", h.addr);
    assert_eq!(connect_with_origin(&h, None).await?, 101);
    assert_eq!(connect_with_origin(&h, Some(&same)).await?, 101);
    assert_eq!(
        connect_with_origin(&h, Some("http://mixer.example.com:8443")).await?,
        101
    );
    assert_eq!(
        connect_with_origin(&h, Some("http://evil.example")).await?,
        403
    );
    assert_eq!(
        connect_with_origin(&h, Some("http://mixer.example.com")).await?,
        403
    );
    assert_eq!(connect_with_origin(&h, Some("null")).await?, 403);
    assert_eq!(
        connect_with_origin(&h, Some("http://127.0.0.1/evil")).await?,
        403
    );
    Ok(())
}

#[tokio::test]
async fn api_summary_reports_levels_presets_and_motu_status(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("summary").await?;
    let r = http_get(h.addr, "/api/v1/summary").await?;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("cache-control").as_deref(), Some("no-store"));
    let v: Value = serde_json::from_slice(&r.body)?;
    assert_eq!(v["api"], 1);
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    for ch in ["main", "phones"] {
        assert!(v[ch]["db"].is_number(), "{v}");
        assert_eq!(v[ch]["on"], true);
        assert_eq!(v[ch]["fading"], Value::Null);
        assert_eq!(v[ch]["plug"], Value::Null);
    }
    assert_eq!(v["preset"]["active"], Value::Null);
    assert_eq!(v["preset"]["modified"], false);
    assert_eq!(v["presets"], serde_json::json!([]));
    assert_eq!(v["motu"]["status"], "demo");
    assert_eq!(v["motu"]["model"], Value::Null);
    Ok(())
}

async fn post(
    h: &Harness,
    body: &str,
    headers: &[(&str, &str)],
) -> Result<(u16, Value), Box<dyn std::error::Error>> {
    let mut all: Vec<(&str, &str)> = headers.to_vec();
    if !all
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        all.push(("Content-Type", "application/json"));
    }
    let r = http_request(h.addr, "POST", "/api/v1/command", &all, Some(body)).await?;
    let v = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
    Ok((r.status, v))
}

#[tokio::test]
async fn api_command_runs_the_allowed_commands_and_broadcasts(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("api-ok").await?;
    let mut ws = connect(&h).await?;
    drain_initial(&mut ws).await?;

    let (status, v) = post(&h, r#"{"cmd":"set","param":"main_vol","db":-12}"#, &[]).await?;
    assert_eq!((status, &v["ok"]), (200, &Value::Bool(true)), "{v}");
    let ev = next_json(&mut ws).await?;
    assert_eq!(ev["event"], "changed");
    assert_eq!(ev["params"][0]["param"], "main_vol");
    assert_eq!(ev["params"][0]["db"], -12.0);
    let s: Value = serde_json::from_slice(&http_get(h.addr, "/api/v1/summary").await?.body)?;
    assert_eq!(s["main"]["db"], -12.0);

    let (status, _) = post(&h, r#"{"cmd":"set","param":"phones_vol","db":-30}"#, &[]).await?;
    assert_eq!(status, 200);
    assert_eq!(next_json(&mut ws).await?["event"], "changed");

    // Power: the fade is visible to every client, step by step, and ends with the power event.
    let (status, v) = post(&h, r#"{"cmd":"power","channel":"main","on":false}"#, &[]).await?;
    assert_eq!((status, &v["ok"]), (200, &Value::Bool(true)));
    let mut saw_fading = false;
    let mut last_db = None;
    loop {
        let ev = next_json(&mut ws).await?;
        match ev["event"].as_str() {
            Some("changed") if ev["params"][0]["param"] == "main_vol" => {
                last_db = ev["params"][0]["db"].as_f64();
            }
            Some("power") if ev["main"]["fading"] == "out" => saw_fading = true,
            Some("power") if ev["main"]["on"] == false && ev["main"]["fading"].is_null() => break,
            _ => {}
        }
    }
    assert!(saw_fading);
    assert_eq!(last_db, Some(-100.0));
    Ok(())
}

#[tokio::test]
async fn api_command_refuses_everything_else_and_reports_failures(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("api-refuse").await?;
    for body in [
        r#"{"cmd":"set","param":"dim","on":true}"#,
        r#"{"cmd":"set","param":"phantom","ch":0,"on":true}"#,
        r#"{"cmd":"save_preset","name":"x"}"#,
        r#"{"cmd":"list_presets"}"#,
        r#"{"cmd":"test_speaker_plug","on":true}"#,
        r#"{"cmd":"set_speaker_plug","settings":{}}"#,
        r#"{"cmd":"set_osc_settings","settings":{"listen":"0.0.0.0:8000","targets":[]}}"#,
        r#"{"cmd":"set_label","ch":0,"label":null}"#,
    ] {
        let (status, v) = post(&h, body, &[]).await?;
        assert_eq!(status, 400, "{body}");
        assert_eq!(v["ok"], false, "{body}");
        assert!(
            v["error"]
                .as_str()
                .is_some_and(|e| e.contains("not available")),
            "{v}"
        );
    }
    // Not even JSON, or not a command.
    for body in [
        "",
        "{nope",
        r#"{"cmd":"nope"}"#,
        // The room test was removed: its commands are unknown now.
        r#"{"cmd":"measure_start"}"#,
        r#"{"cmd":"measure_stop"}"#,
        r#"{"cmd":"power","channel":"x","on":true}"#,
    ] {
        let (status, v) = post(&h, body, &[]).await?;
        assert_eq!(status, 400, "{body:?}");
        assert!(
            v["error"]
                .as_str()
                .is_some_and(|e| e.contains("invalid command")),
            "{v}"
        );
    }
    // The real outcome: an unknown preset is a 404 with the reason.
    let (status, v) = post(&h, r#"{"cmd":"load_preset","name":"missing"}"#, &[]).await?;
    assert_eq!(status, 404);
    assert_eq!(v["ok"], false);
    assert!(v["error"].is_string());
    // An invalid name is the caller's mistake too.
    let (status, _) = post(&h, r#"{"cmd":"load_preset","name":"../x"}"#, &[]).await?;
    assert_eq!(status, 400);
    // Too large.
    let big = format!(
        r#"{{"cmd":"load_preset","name":"{}"}}"#,
        "a".repeat(32 * 1024)
    );
    let (status, _) = post(&h, &big, &[]).await?;
    assert_eq!(status, 413);
    Ok(())
}

#[tokio::test]
async fn api_loads_an_existing_preset() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("api-preset").await?;
    let mut ws = connect(&h).await?;
    drain_initial(&mut ws).await?;
    ws.send(Message::text(r#"{"cmd":"save_preset","name":"base"}"#))
        .await?;
    next_json(&mut ws).await?; // session
    next_json(&mut ws).await?; // presets
    let (status, v) = post(&h, r#"{"cmd":"load_preset","name":"base"}"#, &[]).await?;
    assert_eq!((status, &v["ok"]), (200, &Value::Bool(true)), "{v}");
    assert_eq!(next_json(&mut ws).await?["event"], "snapshot");
    let s: Value = serde_json::from_slice(&http_get(h.addr, "/api/v1/summary").await?.body)?;
    assert_eq!(s["preset"]["active"], "base");
    assert_eq!(s["presets"], serde_json::json!(["base"]));
    Ok(())
}

#[tokio::test]
async fn api_applies_the_same_origin_rule_as_ws() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("api-origin").await?;
    let cmd = r#"{"cmd":"set","param":"main_vol","db":-3}"#;
    // No Origin (an app), the same origin, and a configured one: accepted.
    for origin in [
        None,
        Some("http://localhost"),
        Some("http://mixer.example.com:8443"),
    ] {
        let headers: Vec<(&str, &str)> = origin.map(|o| ("Origin", o)).into_iter().collect();
        assert_eq!(post(&h, cmd, &headers).await?.0, 200, "{origin:?}");
        let r = http_request(h.addr, "GET", "/api/v1/summary", &headers, None).await?;
        assert_eq!(r.status, 200, "{origin:?}");
    }
    // A page from another site: refused, and nothing happens.
    for origin in ["http://evil.example", "null", "https://localhost:9999"] {
        let (status, v) = post(
            &h,
            r#"{"cmd":"power","channel":"main","on":false}"#,
            &[("Origin", origin)],
        )
        .await?;
        assert_eq!(status, 403, "{origin}");
        assert_eq!(v["ok"], false);
        let r = http_request(
            h.addr,
            "GET",
            "/api/v1/summary",
            &[("Origin", origin)],
            None,
        )
        .await?;
        assert_eq!(r.status, 403, "{origin}");
    }
    let s: Value = serde_json::from_slice(&http_get(h.addr, "/api/v1/summary").await?.body)?;
    assert_eq!(
        s["main"]["on"], true,
        "the refused power command did nothing"
    );
    assert_eq!(s["main"]["db"], -3.0);
    Ok(())
}

#[tokio::test]
async fn ws_power_and_speaker_plug_commands() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("ws-power").await?;
    let mut a = connect(&h).await?;
    let mut b = connect(&h).await?;
    drain_initial(&mut a).await?;
    drain_initial(&mut b).await?;
    // The sender sees the knob move too (fade steps are server changes).
    a.send(Message::text(
        r#"{"cmd":"power","channel":"phones","on":false}"#,
    ))
    .await?;
    let mut steps_a = 0;
    loop {
        let ev = next_json(&mut a).await?;
        if ev["event"] == "changed" {
            steps_a += 1;
        }
        if ev["event"] == "power" && ev["phones"]["on"] == false && ev["phones"]["fading"].is_null()
        {
            break;
        }
    }
    assert!(steps_a > 3);
    // Settings the fence refuses come back as an error to the sender only.
    a.send(Message::text(
        r#"{"cmd":"set_speaker_plug","settings":{"enabled":true,"kind":"shelly_rpc","host":"8.8.8.8"}}"#,
    ))
    .await?;
    loop {
        let ev = next_json(&mut a).await?;
        if ev["event"] == "error" {
            assert!(
                ev["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("not on the local network")),
                "{ev}"
            );
            break;
        }
    }
    // A local one is saved and everybody gets the event with its URLs.
    a.send(Message::text(
        r#"{"cmd":"set_speaker_plug","settings":{"enabled":true,"kind":"tasmota","host":"127.0.0.1:9","switch_id":1}}"#,
    ))
    .await?;
    loop {
        let ev = next_json(&mut b).await?;
        if ev["event"] == "speaker_plug" && ev["settings"]["enabled"] == true {
            assert_eq!(ev["urls"]["on"], "http://127.0.0.1:9/cm?cmnd=Power2%20On");
            assert_eq!(ev["state"], "unknown");
            break;
        }
    }
    // Test: nothing listens on port 9, so the answer is a clean failure, to the requester only.
    a.send(Message::text(r#"{"cmd":"test_speaker_plug","on":true}"#))
        .await?;
    loop {
        let ev = next_json(&mut a).await?;
        if ev["event"] == "speaker_plug_result" {
            assert_eq!(
                (&ev["on"], &ev["ok"]),
                (&Value::Bool(true), &Value::Bool(false))
            );
            assert!(ev["message"].is_string());
            break;
        }
    }
    Ok(())
}

/// The plug password is write-only: no client ever reads it back, only `has_password`.
#[tokio::test]
async fn ws_speaker_plug_password_is_never_echoed() -> Result<(), Box<dyn std::error::Error>> {
    const PW: &str = "hunter2-Sup3rSecret";
    let h = harness("ws-plug-pw").await?;
    let mut a = connect(&h).await?;
    let mut b = connect(&h).await?;
    drain_initial(&mut a).await?;
    drain_initial(&mut b).await?;
    a.send(Message::text(format!(
        r#"{{"cmd":"set_speaker_plug","settings":{{"enabled":true,"kind":"shelly_rpc","host":"127.0.0.1:9","username":"admin","password":"{PW}"}}}}"#
    )))
    .await?;
    for ws in [&mut a, &mut b] {
        loop {
            let ev = next_json(ws).await?;
            assert!(!ev.to_string().contains(PW), "password echoed: {ev}");
            if ev["event"] == "speaker_plug" && ev["settings"]["has_password"] == true {
                assert!(ev["settings"].get("password").is_none(), "{ev}");
                assert_eq!(ev["settings"]["username"], "admin");
                break;
            }
        }
    }
    // Saving again without it keeps it; a new client's first messages do not carry it either.
    a.send(Message::text(
        r#"{"cmd":"set_speaker_plug","settings":{"enabled":true,"kind":"shelly_rpc","host":"127.0.0.1:9","username":"admin","warmup_ms":1000}}"#,
    ))
    .await?;
    loop {
        let ev = next_json(&mut a).await?;
        assert!(!ev.to_string().contains(PW), "password echoed: {ev}");
        if ev["event"] == "speaker_plug" && ev["settings"]["warmup_ms"] == 1000 {
            assert_eq!(ev["settings"]["has_password"], true, "kept");
            break;
        }
    }
    let mut c = connect(&h).await?;
    for _ in 0..6 {
        let ev = next_json(&mut c).await?;
        assert!(!ev.to_string().contains(PW), "password echoed: {ev}");
        if ev["event"] == "speaker_plug" {
            assert_eq!(ev["settings"]["has_password"], true);
        }
    }
    // A line break in it is refused, to the sender.
    a.send(Message::text(
        r#"{"cmd":"set_speaker_plug","settings":{"enabled":true,"kind":"shelly_rpc","host":"127.0.0.1:9","password":"x\r\nX-Evil: 1"}}"#,
    ))
    .await?;
    loop {
        let ev = next_json(&mut a).await?;
        if ev["event"] == "error" {
            assert!(
                ev["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("password")),
                "{ev}"
            );
            break;
        }
    }
    Ok(())
}

#[tokio::test]
async fn api_command_refuses_hostile_bodies() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("api-hostile").await?;
    let ok = r#"{"cmd":"set","param":"main_vol","db":-3}"#;
    // Wrong or missing content type.
    for ct in [
        "text/plain",
        "application/x-www-form-urlencoded",
        "multipart/form-data",
    ] {
        assert_eq!(post(&h, ok, &[("Content-Type", ct)]).await?.0, 415, "{ct}");
    }
    let r = http_request(h.addr, "POST", "/api/v1/command", &[], Some(ok)).await?;
    assert_eq!(r.status, 415);
    // Empty body, oversized body, non-JSON, wrong types, hostile preset names.
    assert_eq!(post(&h, "", &[]).await?.0, 400);
    let big = format!(r#"{{"cmd":"list_presets","pad":"{}"}}"#, "x".repeat(20_000));
    assert_eq!(post(&h, &big, &[]).await?.0, 413);
    for body in [
        "not json",
        "[]",
        r#"{"cmd":"set","param":"main_vol","db":"-3"}"#,
        r#"{"cmd":"load_preset","name":"../../etc/passwd"}"#,
        r#"{"cmd":"load_preset","name":"a\u0000b"}"#,
        r#"{"cmd":"load_preset","name":"\u202egnp"}"#,
        r#"{"cmd":"load_preset","name":""}"#,
    ] {
        let (status, v) = post(&h, body, &[]).await?;
        assert_eq!(status, 400, "{body}");
        assert_eq!(v["ok"], false, "{body}");
    }
    // The state did not move.
    let s: Value = serde_json::from_slice(&http_get(h.addr, "/api/v1/summary").await?.body)?;
    assert_ne!(s["main"]["db"], -3.0);
    Ok(())
}

/// DNS rebinding: the attacker's page names its own domain in both `Host` and `Origin`, which
/// match each other. The host guard refuses it on every route before anything runs.
#[tokio::test]
async fn requests_for_an_unknown_host_name_are_refused_everywhere(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("rebind").await?;
    let before: Value = serde_json::from_slice(&http_get(h.addr, "/api/v1/summary").await?.body)?;
    let evil = [
        ("Host", "rebind.attacker.example:8080"),
        ("Origin", "http://rebind.attacker.example:8080"),
    ];
    let set = r#"{"cmd":"set","param":"main_vol","db":-7}"#;
    assert_eq!(post(&h, set, &evil).await?.0, 421);
    for (method, path, body) in [
        ("GET", "/", None),
        ("GET", "/api/health", None),
        ("GET", "/api/v1/summary", None),
        ("GET", "/api/update", None),
        ("POST", "/api/update", Some(r#"{"version":"v9.9.9"}"#)),
        ("POST", "/api/update/check", Some("")),
        ("GET", "/ws", None),
    ] {
        let mut headers = evil.to_vec();
        headers.push(("x-cuemix-update", "1"));
        headers.push(("Content-Type", "application/json"));
        let r = http_request(h.addr, method, path, &headers, body).await?;
        assert_eq!(r.status, 421, "{method} {path}");
        assert_eq!(r.header("x-frame-options").as_deref(), Some("DENY"));
    }
    // The WebSocket upgrade itself.
    let upgrade = [
        ("Host", "rebind.attacker.example"),
        ("Origin", "http://rebind.attacker.example"),
        ("Connection", "Upgrade"),
        ("Upgrade", "websocket"),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    let r = http_request(h.addr, "GET", "/ws", &upgrade, None).await?;
    assert_eq!(r.status, 421);
    // Behind the trusted proxy, the forwarded host is the one that counts.
    let r = http_request(
        h.addr,
        "GET",
        "/api/health",
        &[("X-Forwarded-Host", "rebind.attacker.example")],
        None,
    )
    .await?;
    assert_eq!(r.status, 421);
    // Nothing moved.
    let s: Value = serde_json::from_slice(&http_get(h.addr, "/api/v1/summary").await?.body)?;
    assert_eq!(s["main"]["db"], before["main"]["db"]);
    assert_ne!(s["main"]["db"], -7.0);

    // Names an outside attacker cannot own are served: IP literals, localhost, .local, the
    // mDNS name, allowed_hosts and the hosts of allowed_origins.
    for host in [
        h.addr.to_string(),
        "127.0.0.1".to_owned(),
        "[::1]:8080".to_owned(),
        "LOCALHOST".to_owned(),
        "cuemix-web.local:8080".to_owned(),
        "studio-pi.local.".to_owned(),
        "cuemix-web".to_owned(),
        "Mixer.Example.NET".to_owned(),
        "mixer.example.com:8443".to_owned(),
    ] {
        let r = http_request(h.addr, "GET", "/api/health", &[("Host", &host)], None).await?;
        assert_eq!(r.status, 200, "{host}");
    }
    for host in ["x.example", "127.0.0.1:99999", "user@127.0.0.1"] {
        let r = http_request(h.addr, "GET", "/api/health", &[("Host", host)], None).await?;
        assert_ne!(r.status, 200, "{host:?}");
    }
    Ok(())
}

#[tokio::test]
async fn every_response_carries_the_security_headers() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("headers").await?;
    for path in [
        "/",
        "/index.html",
        "/api/health",
        "/api/v1/summary",
        "/some/spa/route",
    ] {
        let r = http_get(h.addr, path).await?;
        let csp = r.header("content-security-policy").ok_or("no CSP")?;
        for part in [
            "default-src 'self'",
            "script-src 'self';",
            "frame-ancestors 'none'",
            "object-src 'none'",
            "connect-src 'self' ws://localhost wss://localhost;",
        ] {
            assert!(csp.contains(part), "{path}: {csp}");
        }
        assert_eq!(
            r.header("x-frame-options").as_deref(),
            Some("DENY"),
            "{path}"
        );
        assert_eq!(
            r.header("x-content-type-options").as_deref(),
            Some("nosniff")
        );
        assert_eq!(r.header("referrer-policy").as_deref(), Some("no-referrer"));
    }
    Ok(())
}

/// The update endpoints apply the same cross-site Origin rule as `/ws` and `/api/v1`.
#[tokio::test]
async fn update_endpoints_refuse_cross_site_origins() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("update-origin").await?;
    for (method, path, body) in [
        ("GET", "/api/update", None),
        ("POST", "/api/update", Some("")),
        ("POST", "/api/update/check", Some("")),
        (
            "PUT",
            "/api/update/prefs",
            Some(r#"{"show_prerelease":true}"#),
        ),
    ] {
        let headers = [
            ("Origin", "http://evil.example"),
            ("x-cuemix-update", "1"),
            ("Content-Type", "application/json"),
        ];
        let r = http_request(h.addr, method, path, &headers, body).await?;
        assert_eq!(r.status, 403, "{method} {path}");
    }
    Ok(())
}

/// One client address cannot hold more than `MAX_WS_PER_IP` WebSockets; closing one frees a slot.
#[tokio::test]
async fn websockets_are_capped_per_client_address() -> Result<(), Box<dyn std::error::Error>> {
    use cuemix_web::web::server::MAX_WS_PER_IP;
    let h = harness("ws-cap").await?;
    let mut open = Vec::new();
    for _ in 0..MAX_WS_PER_IP {
        open.push(connect(&h).await?);
    }
    assert_eq!(connect_with_origin(&h, None).await?, 503);
    let mut first = open.remove(0);
    first.close(None).await?;
    drop(first);
    // The slot comes back once the server has seen the close.
    let mut status = 0;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        status = connect_with_origin(&h, None).await?;
        if status == 101 {
            break;
        }
    }
    assert_eq!(status, 101);
    Ok(())
}

/// A client that never finishes its request headers is disconnected (slow-header attack).
#[tokio::test]
async fn a_client_that_never_finishes_its_headers_is_dropped(
) -> Result<(), Box<dyn std::error::Error>> {
    use cuemix_web::web::server::HEADER_READ_TIMEOUT;
    let h = harness("slow-header").await?;
    let mut s = TcpStream::connect(h.addr).await?;
    s.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n")
        .await?;
    let started = std::time::Instant::now();
    let mut buf = [0u8; 256];
    // Closed (0 bytes, or an error answer then close) well before twice the timeout.
    let read = tokio::time::timeout(HEADER_READ_TIMEOUT * 2, async {
        loop {
            match s.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    })
    .await;
    assert!(read.is_ok(), "still open after {:?}", started.elapsed());
    assert!(started.elapsed() >= HEADER_READ_TIMEOUT / 2);
    Ok(())
}

/// With the admin token on, installs, the pre-release switch and the plug/OSC settings need a
/// paired device; pairing sets an HttpOnly cookie; faders stay open.
#[tokio::test]
async fn admin_token_pairing_and_enforcement() -> Result<(), Box<dyn std::error::Error>> {
    use cuemix_web::web::admin::AdminToken;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let secret = "5a".repeat(32);
    let h = harness_with("admin", AdminToken::parse(&secret)).await?;
    let json = ("Content-Type", "application/json");

    let r = http_get(h.addr, "/api/admin").await?;
    let v: Value = serde_json::from_slice(&r.body)?;
    assert_eq!(
        (v["required"].clone(), v["paired"].clone()),
        (Value::Bool(true), Value::Bool(false))
    );

    // Not paired: admin-only HTTP routes answer 401.
    for (method, path, body) in [
        ("POST", "/api/update", Some("")),
        ("POST", "/api/update/check", Some("")),
        (
            "PUT",
            "/api/update/prefs",
            Some(r#"{"show_prerelease":true}"#),
        ),
    ] {
        let r = http_request(
            h.addr,
            method,
            path,
            &[("x-cuemix-update", "1"), json],
            body,
        )
        .await?;
        assert_eq!(r.status, 401, "{method} {path}");
    }
    // ... and admin-only WebSocket commands are refused to this client only.
    let mut ws = connect(&h).await?;
    drain_initial(&mut ws).await?;
    ws.send(Message::text(r#"{"cmd":"test_speaker_plug","on":true}"#))
        .await?;
    let e = next_json(&mut ws).await?;
    assert_eq!(e["event"], "error");
    assert!(
        e["message"]
            .as_str()
            .unwrap_or_default()
            .contains("not paired"),
        "{e}"
    );
    // Faders are open to everyone.
    let (status, _) = post(&h, r#"{"cmd":"set","param":"main_vol","db":-9}"#, &[]).await?;
    assert_eq!(status, 200);

    // A wrong token is refused without a cookie.
    let bad = format!(r#"{{"token":"{}"}}"#, "00".repeat(32));
    let r = http_request(h.addr, "POST", "/api/admin/pair", &[json], Some(&bad)).await?;
    assert_eq!(r.status, 403);
    assert!(r.header("set-cookie").is_none());

    // The right one pairs: HttpOnly, SameSite=Strict cookie.
    let good = format!(r#"{{"token":"{secret}"}}"#);
    let r = http_request(h.addr, "POST", "/api/admin/pair", &[json], Some(&good)).await?;
    assert_eq!(r.status, 200);
    let cookie = r.header("set-cookie").ok_or("no cookie")?;
    assert!(
        cookie.starts_with(&format!("cuemix_admin={secret};")),
        "{cookie}"
    );
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    let jar = format!("cuemix_admin={secret}");

    let r = http_request(h.addr, "GET", "/api/admin", &[("Cookie", &jar)], None).await?;
    assert_eq!(serde_json::from_slice::<Value>(&r.body)?["paired"], true);
    let r = http_request(
        h.addr,
        "PUT",
        "/api/update/prefs",
        &[("x-cuemix-update", "1"), json, ("Cookie", &jar)],
        Some(r#"{"show_prerelease":true}"#),
    )
    .await?;
    assert_ne!(r.status, 401, "a paired device passes the admin check");
    // A script with the bearer header passes too.
    let bearer = format!("Bearer {secret}");
    let r = http_request(
        h.addr,
        "PUT",
        "/api/update/prefs",
        &[("x-cuemix-update", "1"), json, ("Authorization", &bearer)],
        Some(r#"{"show_prerelease":false}"#),
    )
    .await?;
    assert_ne!(r.status, 401);

    // A paired WebSocket may send admin-only commands (the plug is off, so the test fails
    // on its own terms, not with "not paired").
    let mut req = format!("ws://{}/ws", h.addr).into_client_request()?;
    req.headers_mut().insert("cookie", jar.parse()?);
    let (mut paired, _) = tokio::time::timeout(T, connect_async(req)).await??;
    drain_initial(&mut paired).await?;
    paired
        .send(Message::text(r#"{"cmd":"test_speaker_plug","on":true}"#))
        .await?;
    loop {
        let ev = next_json(&mut paired).await?;
        if ev["event"] == "error" {
            assert!(
                !ev["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("not paired"),
                "{ev}"
            );
            break;
        }
        if ev["event"] == "speaker_plug_result" {
            break;
        }
    }

    // Unpair clears the cookie.
    let r = http_request(
        h.addr,
        "POST",
        "/api/admin/unpair",
        &[("Cookie", &jar)],
        None,
    )
    .await?;
    let cleared = r.header("set-cookie").ok_or("no cookie")?;
    assert!(
        cleared.starts_with("cuemix_admin=;") && cleared.contains("Max-Age=0"),
        "{cleared}"
    );
    Ok(())
}

/// With the token off (default), nothing changes for anyone.
#[tokio::test]
async fn admin_token_off_changes_nothing() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("admin-off").await?;
    let v: Value = serde_json::from_slice(&http_get(h.addr, "/api/admin").await?.body)?;
    assert_eq!(v["required"], false);
    let r = http_request(
        h.addr,
        "POST",
        "/api/admin/pair",
        &[("Content-Type", "application/json")],
        Some(r#"{"token":"x"}"#),
    )
    .await?;
    assert_eq!(r.status, 404);
    let r = http_request(
        h.addr,
        "PUT",
        "/api/update/prefs",
        &[
            ("x-cuemix-update", "1"),
            ("Content-Type", "application/json"),
        ],
        Some(r#"{"show_prerelease":true}"#),
    )
    .await?;
    assert_ne!(r.status, 401);
    Ok(())
}

async fn closed_within(s: &mut TcpStream, limit: Duration) -> bool {
    let mut buf = [0u8; 4096];
    tokio::time::timeout(limit, async {
        loop {
            match s.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    })
    .await
    .is_ok()
}

#[tokio::test]
async fn stalled_request_bodies_are_dropped_and_monitor_can_still_be_switched_off(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("slow-body").await?;
    let head = "POST /api/v1/command HTTP/1.1\r\nHost: localhost\r\n\
                Content-Type: application/json\r\nContent-Length: 100\r\n\r\n{";
    let mut stalled = Vec::new();
    for _ in 0..256 {
        let mut s = TcpStream::connect(h.addr).await?;
        s.write_all(head.as_bytes()).await?;
        stalled.push(s);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let off = r#"{"cmd":"power","channel":"main","on":false}"#;
    assert!(post(&h, off, &[]).await.is_err(), "every slot is taken");
    for (i, s) in stalled.iter_mut().enumerate() {
        assert!(
            closed_within(s, Duration::from_secs(25)).await,
            "stalled connection {i} is still open"
        );
    }
    let (status, v) = post(&h, off, &[]).await?;
    assert_eq!((status, &v["ok"]), (200, &Value::Bool(true)), "{v}");
    Ok(())
}

#[tokio::test]
async fn a_client_that_never_reads_its_responses_is_dropped(
) -> Result<(), Box<dyn std::error::Error>> {
    const REQUESTS: usize = 40_000;
    let h = harness("slow-read").await?;
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_recv_buffer_size(4096)?;
    let (mut read, mut write) = socket.connect(h.addr).await?.into_split();
    let writer = tokio::spawn(async move {
        let all = "GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n".repeat(REQUESTS);
        let _ = write.write_all(all.as_bytes()).await;
        write
    });
    tokio::time::sleep(Duration::from_secs(25)).await;
    let mut raw = Vec::new();
    let drained = tokio::time::timeout(Duration::from_secs(30), read.read_to_end(&mut raw)).await;
    assert!(drained.is_ok(), "the connection is still open");
    let answered = raw.windows(12).filter(|w| w == b"HTTP/1.1 200").count();
    assert!(
        answered < REQUESTS,
        "all {answered} responses were delivered"
    );
    writer.abort();
    Ok(())
}

#[tokio::test]
async fn a_silent_connection_is_dropped() -> Result<(), Box<dyn std::error::Error>> {
    let h = harness("silent").await?;
    let mut s = TcpStream::connect(h.addr).await?;
    assert!(closed_within(&mut s, Duration::from_secs(20)).await);
    Ok(())
}

async fn admin_harness(tag: &str) -> Result<Harness, Box<dyn std::error::Error>> {
    use cuemix_web::web::admin::AdminToken;
    harness_with(tag, AdminToken::parse(&"5a".repeat(32))).await
}

#[tokio::test]
async fn an_unpaired_device_still_moves_faders_with_the_admin_token_on(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = admin_harness("admin-faders").await?;
    let mut mover = connect(&h).await?;
    drain_initial(&mut mover).await?;
    let mut watcher = connect(&h).await?;
    drain_initial(&mut watcher).await?;
    mover
        .send(Message::text(r#"{"cmd":"set","param":"main_vol","db":-9}"#))
        .await?;
    loop {
        let ev = next_json(&mut watcher).await?;
        if ev["event"] == "changed" {
            assert_eq!(ev["params"][0]["param"], "main_vol", "{ev}");
            assert_eq!(ev["params"][0]["db"].as_f64(), Some(-9.0), "{ev}");
            return Ok(());
        }
    }
}

#[tokio::test]
async fn every_admin_command_is_refused_to_an_unpaired_websocket(
) -> Result<(), Box<dyn std::error::Error>> {
    let h = admin_harness("admin-commands").await?;
    let mut ws = connect(&h).await?;
    drain_initial(&mut ws).await?;
    for command in [
        r#"{"cmd":"set_speaker_plug","settings":{"enabled":false,"kind":"custom","host":"","switch_id":0,"on_url":"","off_url":"","username":"","warmup_ms":0,"off_delay_ms":0,"timeout_ms":1000}}"#,
        r#"{"cmd":"test_speaker_plug","on":true}"#,
        r#"{"cmd":"set_osc_settings","settings":{"listen":"127.0.0.1:19999","targets":[]}}"#,
    ] {
        ws.send(Message::text(command)).await?;
        let ev = next_json(&mut ws).await?;
        assert_eq!(ev["event"], "error", "{command}: {ev}");
        assert!(
            ev["message"]
                .as_str()
                .unwrap_or_default()
                .contains("not paired"),
            "{command}: {ev}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn pairing_routes_refuse_a_foreign_origin() -> Result<(), Box<dyn std::error::Error>> {
    let h = admin_harness("admin-origin").await?;
    let foreign = ("Origin", "http://evil.example");
    let json = ("Content-Type", "application/json");
    let good = format!(r#"{{"token":"{}"}}"#, "5a".repeat(32));
    for (method, path, body) in [
        ("GET", "/api/admin", None),
        ("POST", "/api/admin/pair", Some(good.as_str())),
        ("POST", "/api/admin/unpair", None),
    ] {
        let r = http_request(h.addr, method, path, &[foreign, json], body).await?;
        assert_eq!(r.status, 403, "{method} {path}");
        assert!(r.header("set-cookie").is_none(), "{method} {path}");
        let own = ("Origin", "http://mixer.example.com:8443");
        let r = http_request(h.addr, method, path, &[own, json], body).await?;
        assert_eq!(r.status, 200, "{method} {path} from an allowed origin");
    }
    Ok(())
}
