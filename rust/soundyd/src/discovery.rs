//! UDP discovery responder: phones broadcast a probe to 4401-4410 and the
//! first free Soundy instance answers with the URL reachable from that phone.

use std::time::Duration;

use soundy_core::discovery::{build_reply, is_probe, DISCOVERY_BASE_PORT, DISCOVERY_SPAN};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// Binds the first free discovery port and starts answering probes.
/// `server_port` is the HTTP/WebSocket port advertised in the reply.
pub async fn start(version: String, server_port: u16) -> Option<(u16, JoinHandle<()>)> {
    for offset in 0..DISCOVERY_SPAN {
        let port = DISCOVERY_BASE_PORT + offset;
        match UdpSocket::bind(("0.0.0.0", port)).await {
            Ok(socket) => {
                let handle = tokio::spawn(async move { run(socket, server_port, version).await });
                return Some((port, handle));
            }
            Err(err) => {
                if err.kind() != std::io::ErrorKind::AddrInUse {
                    tracing::warn!("discovery bind {port}: {err}");
                }
            }
        }
    }
    None
}

async fn run(socket: UdpSocket, server_port: u16, version: String) {
    let mut buf = [0u8; 2048];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((len, remote)) => {
                if let std::net::IpAddr::V4(ip) = remote.ip() {
                    if is_probe(&buf[..len]) {
                        let reply = build_reply(ip, server_port, Some(&version));
                        if let Ok(bytes) = serde_json::to_vec(&reply) {
                            let _ = socket.send_to(&bytes, remote).await;
                        }
                    }
                }
            }
            Err(err) => {
                tracing::debug!("discovery recv error: {err}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}
