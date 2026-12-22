use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cuemix_web::engine::{
    self, shutdown_channel, DeviceEvent, DeviceLink, EngineConfig, EngineHandle, Envelope, Origin,
};
use cuemix_web::motu::client::ConnectionStatus;
use cuemix_web::plug::{PlugKind, PlugState, SpeakerPlugSettings};
use cuemix_web::power::{ChannelPower, PowerChannel};
use cuemix_web::state::{Command, Param, ServerEvent, Topology};
use cuemix_web::web::server::{serve, WebConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

const ME: Origin = Origin::Web(1);

#[derive(Default)]
struct Shelly {
    relay: AtomicBool,
    silent: AtomicBool,
    hung: AtomicBool,
    status_delay_ms: AtomicU64,
    reads: AtomicU64,
    switches: Mutex<Vec<(String, Instant)>>,
}

impl Shelly {
    fn switches(&self) -> Vec<String> {
        self.switches
            .lock()
            .unwrap()
            .iter()
            .map(|(line, _)| line.clone())
            .collect()
    }

    fn wall(&self, on: bool) {
        self.relay.store(on, Ordering::SeqCst);
    }
}

async fn answer(shelly: Arc<Shelly>, mut s: TcpStream) {
    let mut buf = vec![0u8; 4096];
    let mut got = 0;
    while !buf[..got].windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut buf[got..]).await {
            Ok(0) | Err(_) => return,
            Ok(n) => got += n,
        }
    }
    if shelly.silent.load(Ordering::SeqCst) {
        return;
    }
    if shelly.hung.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
    let text = String::from_utf8_lossy(&buf[..got]).into_owned();
    let line = text.lines().next().unwrap_or_default().to_owned();
    let path = line.split_whitespace().nth(1).unwrap_or_default();
    let body = if path.contains("on=true") || path.contains("turn=on") {
        shelly.wall(true);
        shelly.switches.lock().unwrap().push((line, Instant::now()));
        "{}".to_owned()
    } else if path.contains("on=false") || path.contains("turn=off") {
        shelly.wall(false);
        shelly.switches.lock().unwrap().push((line, Instant::now()));
        "{}".to_owned()
    } else {
        let relay = shelly.relay.load(Ordering::SeqCst);
        shelly.reads.fetch_add(1, Ordering::SeqCst);
        let delay = shelly.status_delay_ms.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(delay)).await;
        format!(r#"{{"id":0,"output":{relay},"ison":{relay}}}"#)
    };
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = s.write_all(reply.as_bytes()).await;
}

async fn fake_shelly() -> (SocketAddr, Arc<Shelly>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shelly = Arc::new(Shelly::default());
    let shared = shelly.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(answer(shared.clone(), s));
        }
    });
    (addr, shelly)
}

struct Rig {
    h: EngineHandle,
    link: DeviceLink,
    rx: broadcast::Receiver<Envelope>,
    dir: std::path::PathBuf,
    shelly: Arc<Shelly>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    async fn start(tag: &str, kind: PlugKind, warmup_ms: u32) -> Self {
        Self::start_with_timeout(tag, kind, warmup_ms, 2000).await
    }

    async fn start_with_timeout(
        tag: &str,
        kind: PlugKind,
        warmup_ms: u32,
        timeout_ms: u32,
    ) -> Self {
        let (addr, shelly) = fake_shelly().await;
        shelly.wall(true);
        let dir = std::env::temp_dir().join(format!("cuemix-plug-{tag}-{}", std::process::id()));
        let mut cfg = EngineConfig::for_dir(Topology::default(), &dir);
        cfg.speaker_plug = SpeakerPlugSettings {
            enabled: true,
            kind,
            host: addr.to_string(),
            warmup_ms,
            off_delay_ms: 100,
            timeout_ms,
            ..SpeakerPlugSettings::default()
        };
        let (h, link, _task) = engine::start(cfg).await;
        let rx = h.subscribe();
        let mut rig = Self {
            h,
            link,
            rx,
            dir,
            shelly,
        };
        rig.link
            .events
            .send(DeviceEvent::Status(ConnectionStatus::Online))
            .await
            .unwrap();
        rig.link
            .events
            .send(DeviceEvent::Synced(vec![]))
            .await
            .unwrap();
        rig.until(|e| matches!(e, ServerEvent::Snapshot { .. }))
            .await;
        rig.command(Command::Set(Param::MainVol { db: -20.0 }))
            .await;
        rig
    }

    async fn command(&self, command: Command) {
        self.h.command(ME, command).await.unwrap();
    }

    async fn power(&self, on: bool) {
        self.command(Command::Power {
            channel: PowerChannel::Main,
            on,
        })
        .await;
    }

    async fn refresh(&self) {
        let command = serde_json::from_str(r#"{"cmd":"refresh_speaker_plug"}"#)
            .expect("the refresh_speaker_plug command");
        self.command(command).await;
    }

    async fn until(&mut self, pred: impl Fn(&ServerEvent) -> bool) -> ServerEvent {
        loop {
            let env = tokio::time::timeout(Duration::from_secs(15), self.rx.recv())
                .await
                .expect("timeout")
                .expect("recv");
            if pred(&env.event) {
                return env.event;
            }
        }
    }

    async fn until_main(&mut self, pred: impl Fn(&ChannelPower) -> bool) -> ChannelPower {
        match self
            .until(|e| matches!(e, ServerEvent::Power { main, .. } if pred(main)))
            .await
        {
            ServerEvent::Power { main, .. } => main,
            _ => unreachable!(),
        }
    }

    async fn mains_for(&mut self, d: Duration) -> Vec<ChannelPower> {
        let end = tokio::time::Instant::now() + d;
        let mut out = Vec::new();
        while let Ok(env) = tokio::time::timeout_at(end, self.rx.recv()).await {
            if let ServerEvent::Power { main, .. } = env.expect("recv").event {
                out.push(main);
            }
        }
        out
    }

    async fn main_db(&self) -> f64 {
        self.h.summary().await.unwrap().main.db
    }

    async fn known_on(&mut self) {
        self.refresh().await;
        for _ in 0..100 {
            if self.h.summary().await.unwrap().main.plug == Some(PlugState::On) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the plug was never read as on");
    }
}

#[tokio::test]
async fn the_engine_switches_a_real_plug_around_the_fade() {
    let mut r = Rig::start("fade", PlugKind::ShellyGen1, 300).await;
    r.power(false).await;
    r.until_main(|m| m.plug == Some(PlugState::Off)).await;
    assert_eq!(r.shelly.switches(), ["GET /relay/0?turn=off HTTP/1.1"]);
    let off_at = r.shelly.switches.lock().unwrap()[0].1;

    r.power(true).await;
    r.until_main(|m| m.on && m.fading.is_none() && m.plug == Some(PlugState::On))
        .await;
    assert_eq!(r.shelly.switches().len(), 2);
    assert_eq!(r.shelly.switches()[1], "GET /relay/0?turn=on HTTP/1.1");
    assert!(r.shelly.switches.lock().unwrap()[1].1 > off_at);
}

#[tokio::test]
async fn the_wall_switch_is_noticed_without_being_asked() {
    let mut r = Rig::start("poll", PlugKind::ShellyRpc, 0).await;
    r.shelly.wall(false);
    let main = r.until_main(|m| !m.on).await;
    assert_eq!(main.plug, Some(PlugState::Off));
    assert_eq!(main.return_db, Some(-20.0));
    assert_eq!(r.main_db().await, -20.0, "reading never moves the volume");
    assert!(r.shelly.switches().is_empty(), "reading never switches");
    r.shelly.wall(true);
    let main = r.until_main(|m| m.on).await;
    assert_eq!(main.plug, Some(PlugState::On));
}

#[tokio::test]
async fn a_client_gets_the_wall_switch_at_once() {
    for kind in [PlugKind::ShellyRpc, PlugKind::ShellyGen1] {
        let mut r = Rig::start("asked", kind, 0).await;
        r.known_on().await;
        r.shelly.wall(false);
        let asked = Instant::now();
        r.refresh().await;
        r.until(
            |e| matches!(e, ServerEvent::SpeakerPlug { state, .. } if *state == PlugState::Off),
        )
        .await;
        assert!(asked.elapsed() < Duration::from_secs(3));
        r.rx = r.h.subscribe();
    }
}

#[tokio::test]
async fn on_after_the_wall_switch_really_switches_the_plug_on() {
    let mut r = Rig::start("again", PlugKind::ShellyRpc, 0).await;
    r.power(false).await;
    r.until_main(|m| m.plug == Some(PlugState::Off)).await;
    r.power(true).await;
    r.until_main(|m| m.on && m.fading.is_none() && m.plug == Some(PlugState::On))
        .await;

    r.shelly.wall(false);
    r.refresh().await;
    r.until_main(|m| !m.on).await;
    r.power(true).await;
    r.until_main(|m| m.on && m.fading.is_none() && m.plug == Some(PlugState::On))
        .await;
    assert_eq!(r.shelly.switches().len(), 3, "{:?}", r.shelly.switches());
    assert!(r.shelly.relay.load(Ordering::SeqCst));
    assert_eq!(r.main_db().await, -20.0);
}

#[tokio::test]
async fn a_return_level_chosen_after_the_wall_switch_is_used() {
    let mut r = Rig::start("return", PlugKind::ShellyRpc, 0).await;
    r.shelly.wall(false);
    r.refresh().await;
    r.until_main(|m| !m.on).await;
    r.command(Command::SetReturnLevel {
        channel: PowerChannel::Main,
        db: -35.0,
    })
    .await;
    r.until_main(|m| m.return_db == Some(-35.0)).await;
    r.power(true).await;
    r.until_main(|m| m.on && m.fading.is_none()).await;
    assert_eq!(r.main_db().await, -35.0);
}

#[tokio::test]
async fn a_silent_plug_is_unknown_not_off() {
    let mut r = Rig::start("silent", PlugKind::ShellyRpc, 0).await;
    r.known_on().await;
    r.shelly.silent.store(true, Ordering::SeqCst);
    r.refresh().await;
    let main = r.until_main(|m| m.plug != Some(PlugState::On)).await;
    assert_eq!(main.plug, Some(PlugState::Unknown));
    assert!(main.on);
}

#[tokio::test]
async fn reads_during_the_warm_up_leave_the_sequence_alone() {
    let mut r = Rig::start("warmup", PlugKind::ShellyRpc, 800).await;
    r.power(false).await;
    r.until_main(|m| m.plug == Some(PlugState::Off)).await;
    r.power(true).await;
    r.until_main(|m| m.plug == Some(PlugState::Warming)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    r.refresh().await;
    r.shelly.wall(false);
    r.refresh().await;
    let mut seen = r.mains_for(Duration::from_millis(1800)).await;
    assert!(!seen.is_empty());
    seen.retain(|m| !(m.intent() && matches!(m.plug, Some(PlugState::Warming | PlugState::On))));
    assert!(seen.is_empty(), "the button flickered: {seen:?}");
}

#[tokio::test]
async fn a_read_overtaken_by_a_power_press_is_dropped() {
    let mut r = Rig::start("stale", PlugKind::ShellyRpc, 0).await;
    r.power(false).await;
    r.until_main(|m| m.plug == Some(PlugState::Off)).await;
    let before = r.shelly.reads.load(Ordering::SeqCst);
    r.shelly.status_delay_ms.store(1600, Ordering::SeqCst);
    r.refresh().await;
    while r.shelly.reads.load(Ordering::SeqCst) == before {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.power(true).await;
    r.until_main(|m| m.on && m.fading.is_none() && m.plug == Some(PlugState::On))
        .await;
    let after = r.mains_for(Duration::from_millis(1200)).await;
    assert!(after.iter().all(|m| m.on), "{after:?}");
    assert_eq!(r.h.summary().await.unwrap().main.plug, Some(PlugState::On));
}

fn serve_web(r: &Rig, listener: TcpListener) -> cuemix_web::engine::ShutdownTrigger {
    let (trigger, shutdown) = shutdown_channel();
    tokio::spawn(serve(
        listener,
        r.h.clone(),
        WebConfig {
            update_prefs_file: r.dir.join("update-prefs.json"),
            ..WebConfig::default()
        },
        shutdown,
    ));
    trigger
}

async fn http_get(addr: SocketAddr, path: &str) -> serde_json::Value {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    s.write_all(request.as_bytes()).await.unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).await.unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or_default();
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {text}"))
}

#[tokio::test]
async fn a_fresh_summary_reads_the_plug_before_answering() {
    let mut r = Rig::start("summary", PlugKind::ShellyRpc, 0).await;
    r.known_on().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _trigger = serve_web(&r, listener);
    r.shelly.wall(false);
    r.shelly.status_delay_ms.store(300, Ordering::SeqCst);
    let plain = http_get(addr, "/api/v1/summary").await;
    assert_eq!(plain["main"]["plug"], "on", "a plain summary stays instant");
    let fresh = http_get(addr, "/api/v1/summary?fresh=true").await;
    assert_eq!(fresh["main"]["plug"], "off");
    assert_eq!(fresh["main"]["on"], false);
}

#[tokio::test]
async fn clients_asking_at_once_share_one_read_and_reads_are_spaced() {
    let mut r = Rig::start("share", PlugKind::ShellyRpc, 0).await;
    r.known_on().await;
    let before = r.shelly.reads.load(Ordering::SeqCst);
    r.shelly.status_delay_ms.store(100, Ordering::SeqCst);
    let asks: Vec<_> = (0..8)
        .map(|_| {
            let h = r.h.clone();
            tokio::spawn(async move { h.refresh_plug().await.unwrap() })
        })
        .collect();
    for ask in asks {
        ask.await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(2300)).await;
    assert_eq!(
        r.shelly.reads.load(Ordering::SeqCst),
        before + 1,
        "extra reads followed the shared one"
    );
    r.h.refresh_plug().await.unwrap();
    let started = Instant::now();
    r.h.refresh_plug().await.unwrap();
    assert_eq!(r.shelly.reads.load(Ordering::SeqCst), before + 3);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_hung_plug_does_not_hold_up_a_fresh_summary() {
    let mut r = Rig::start_with_timeout("hung", PlugKind::ShellyRpc, 0, 10_000).await;
    r.known_on().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _trigger = serve_web(&r, listener);
    r.shelly.hung.store(true, Ordering::SeqCst);
    let asked = Instant::now();
    let fresh = http_get(addr, "/api/v1/summary?fresh=true").await;
    assert!(
        asked.elapsed() < Duration::from_millis(3600),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(fresh["main"]["plug"], "unknown");
    assert_eq!(fresh["main"]["on"], true);
}
