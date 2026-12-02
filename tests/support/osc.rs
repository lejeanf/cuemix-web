//! UDP/OSC helpers shared by the OSC integration tests (loopback only).

use std::net::SocketAddr;
use std::time::Duration;

use rosc::{OscMessage, OscPacket, OscType};
use tokio::net::UdpSocket;

/// Unique scratch directory (`cuemix-{prefix}-{tag}-{pid}-{nanos}`).
pub fn tmp(prefix: &str, tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(
        "cuemix-{prefix}-{tag}-{}-{nanos}",
        std::process::id()
    ))
}

pub async fn sock() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").await.unwrap()
}

/// A message with one argument.
pub fn msg(addr: &str, arg: OscType) -> OscMessage {
    OscMessage {
        addr: addr.into(),
        args: vec![arg],
    }
}

/// A message without arguments (e.g. `/sync`).
pub fn bare(addr: &str) -> OscMessage {
    OscMessage {
        addr: addr.into(),
        args: vec![],
    }
}

pub async fn send(s: &UdpSocket, to: SocketAddr, m: OscMessage) {
    let bytes = rosc::encoder::encode(&OscPacket::Message(m)).unwrap();
    s.send_to(&bytes, to).await.unwrap();
}

pub fn flatten(p: OscPacket, out: &mut Vec<OscMessage>) {
    match p {
        OscPacket::Message(m) => out.push(m),
        OscPacket::Bundle(b) => b.content.into_iter().for_each(|p| flatten(p, out)),
    }
}

/// Receive everything until the socket has been quiet for `quiet`.
pub async fn collect(s: &UdpSocket, quiet: Duration) -> Vec<OscMessage> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 65536];
    while let Ok(Ok(n)) = tokio::time::timeout(quiet, s.recv(&mut buf)).await {
        if let Ok((_, p)) = rosc::decoder::decode_udp(&buf[..n]) {
            flatten(p, &mut out);
        }
    }
    out
}
