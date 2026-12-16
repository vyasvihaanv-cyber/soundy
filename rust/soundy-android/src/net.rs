use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

pub const USB_TUNNEL_URL: &str = "http://127.0.0.1:4400";

use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use soundy_core::{
    DesktopState, DiscoveryReply, MixerCommand, DISCOVERY_APP, DISCOVERY_BASE_PORT, DISCOVERY_SPAN,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnStatus {
    Disconnected,
    Looking,
    Connecting(String),
    Connected(String),
    Error(String),
}

pub enum NetCommand {
    Connect(String),
    Discover,
    Disconnect,
    Send(MixerCommand),
}

pub enum NetEvent {
    Status(ConnStatus),
    State(Option<DesktopState>),
    Clients { mixers: usize, desktops: usize },
    Discovered(String),
    Toast(String),
}

#[derive(Clone)]
pub struct NetHandle {
    tx: UnboundedSender<NetCommand>,
}

impl NetHandle {
    pub fn connect(&self, url: String) {
        let _ = self.tx.send(NetCommand::Connect(url));
    }
    pub fn connect_usb(&self) {
        let _ = self.tx.send(NetCommand::Connect(USB_TUNNEL_URL.to_string()));
    }
    pub fn discover(&self) {
        let _ = self.tx.send(NetCommand::Discover);
    }
    pub fn disconnect(&self) {
        let _ = self.tx.send(NetCommand::Disconnect);
    }
    pub fn send(&self, cmd: MixerCommand) {
        let _ = self.tx.send(NetCommand::Send(cmd));
    }
}

pub fn spawn_net(ctx: egui::Context) -> (NetHandle, Receiver<NetEvent>) {
    let (tx, rx) = unbounded_channel::<NetCommand>();
    let (ev_tx, ev_rx) = mpsc::channel::<NetEvent>();
    std::thread::Builder::new()
        .name("soundy-android-net".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build();
            let Ok(rt) = rt else {
                log::error!("Could not start network runtime");
                let _ = ev_tx.send(NetEvent::Toast("Could not start network runtime".into()));
                ctx.request_repaint();
                return;
            };
            rt.block_on(run(rx, ev_tx, ctx));
        })
        .expect("spawn net thread");
    (NetHandle { tx }, ev_rx)
}

fn emit(ev: &Sender<NetEvent>, ctx: &egui::Context, event: NetEvent) {
    let _ = ev.send(event);
    ctx.request_repaint();
}

async fn run(
    mut rx: UnboundedReceiver<NetCommand>,
    ev: Sender<NetEvent>,
    ctx: egui::Context,
) {
    let mut cmd_tx: Option<UnboundedSender<MixerCommand>> = None;
    let mut ws_task: Option<tokio::task::JoinHandle<()>> = None;
    let (inner_tx, mut inner_rx) = unbounded_channel::<NetEvent>();

    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break; };
                match cmd {
                    NetCommand::Connect(url) => {
                        let base = normalize_base(&url);
                        if base.is_empty() {
                            emit(&ev, &ctx, NetEvent::Status(ConnStatus::Error(
                                "Enter a server address like 192.168.1.10:4400".into(),
                            )));
                            continue;
                        }
                        restart_ws(&mut ws_task, &mut cmd_tx, base.clone(), inner_tx.clone());
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Connecting(base)));
                    }
                    NetCommand::Discover => {
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Looking));
                        let inner = inner_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            match discover_once(Duration::from_millis(1800)) {
                                Some(url) => {
                                    let _ = inner.send(NetEvent::Discovered(url));
                                }
                                None => {
                                    let _ = inner.send(NetEvent::Status(ConnStatus::Error(
                                        "No Soundy server found on Wi-Fi or USB. Tap USB if connected by cable, or enter the laptop address.".into(),
                                    )));
                                }
                            }
                        });
                    }
                    NetCommand::Disconnect => {
                        cmd_tx = None;
                        if let Some(task) = ws_task.take() {
                            task.abort();
                        }
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Disconnected));
                        emit(&ev, &ctx, NetEvent::State(None));
                    }
                    NetCommand::Send(command) => {
                        if let Some(tx) = &cmd_tx {
                            let _ = tx.send(command);
                        }
                    }
                }
            }
            event = inner_rx.recv() => {
                let Some(event) = event else { break; };
                match event {
                    NetEvent::Discovered(url) => {
                        restart_ws(&mut ws_task, &mut cmd_tx, url.clone(), inner_tx.clone());
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Connecting(url)));
                    }
                    other => emit(&ev, &ctx, other),
                }
            }
        }
    }

    if let Some(task) = ws_task.take() {
        task.abort();
    }
}

fn restart_ws(
    ws_task: &mut Option<tokio::task::JoinHandle<()>>,
    cmd_tx: &mut Option<UnboundedSender<MixerCommand>>,
    base: String,
    ev: UnboundedSender<NetEvent>,
) {
    if let Some(task) = ws_task.take() {
        task.abort();
    }
    let (tx, rx) = unbounded_channel();
    *cmd_tx = Some(tx);
    *ws_task = Some(tokio::spawn(ws_loop(base, rx, ev)));
}

async fn ws_loop(
    base: String,
    mut cmd_rx: UnboundedReceiver<MixerCommand>,
    ev: UnboundedSender<NetEvent>,
) {
    let ws_url = ws_url_for(&base);
    let mut backoff = 800u64;
    loop {
        let _ = ev.send(NetEvent::Status(ConnStatus::Connecting(base.clone())));
        match connect_async(&ws_url).await {
            Ok((ws, _)) => {
                backoff = 800;
                let _ = ev.send(NetEvent::Status(ConnStatus::Connected(base.clone())));
                let (mut sink, mut stream) = ws.split();
                loop {
                    tokio::select! {
                        msg = cmd_rx.recv() => {
                            let Some(cmd) = msg else { return; };
                            let payload = serde_json::to_value(&cmd).unwrap_or_else(|_| json!({"action":"master","value":1.0}));
                            let text = json!({"type":"command","payload":payload}).to_string();
                            if sink.send(Message::Text(text.into())).await.is_err() { break; }
                        }
                        incoming = stream.next() => {
                            match incoming {
                                Some(Ok(Message::Text(text))) => {
                                    if let Some(event) = parse_frame(&text) {
                                        let _ = ev.send(event);
                                    }
                                }
                                Some(Ok(Message::Binary(bytes))) => {
                                    if let Ok(text) = std::str::from_utf8(&bytes) {
                                        if let Some(event) = parse_frame(text) {
                                            let _ = ev.send(event);
                                        }
                                    }
                                }
                                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                                Some(Ok(Message::Frame(_))) => {}
                            }
                        }
                    }
                }
                log::warn!("Disconnected from {base}");
                let _ = ev.send(NetEvent::Status(ConnStatus::Error(format!(
                    "Disconnected from {base}. Reconnecting..."
                ))));
                let _ = ev.send(NetEvent::State(None));
            }
            Err(err) => {
                log::warn!("Can't reach {base}: {err}");
                let _ = ev.send(NetEvent::Status(ConnStatus::Error(format!(
                    "Can't reach {base} ({err}). Reconnecting..."
                ))));
            }
        }
        tokio::time::sleep(Duration::from_millis(backoff)).await;
        backoff = (backoff + 500).min(5000);
    }
}

pub fn parse_frame(text: &str) -> Option<NetEvent> {
    let value = serde_json::from_str::<Value>(text).ok()?;
    match value.get("type").and_then(Value::as_str).unwrap_or("") {
        "state" => {
            let payload = value.get("payload").cloned().unwrap_or(Value::Null);
            if payload.is_null() {
                Some(NetEvent::State(None))
            } else {
                serde_json::from_value::<DesktopState>(payload)
                    .ok()
                    .map(|state| NetEvent::State(Some(state)))
            }
        }
        "clients" => {
            let mixers = value.get("mixers").and_then(Value::as_u64).unwrap_or(0) as usize;
            let desktops = value.get("desktops").and_then(Value::as_u64).unwrap_or(0) as usize;
            Some(NetEvent::Clients { mixers, desktops })
        }
        _ => None,
    }
}

fn probe_http_soundy(addr: SocketAddr) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(350)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    if stream
        .write_all(b"GET /api/info HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    while buf.len() < 4096 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    text.contains("200") && text.contains("libraryDir")
}

fn discover_once(timeout: Duration) -> Option<String> {
    // Check ADB reverse USB tunnel first (127.0.0.1:4400 refuses immediately if absent).
    if probe_http_soundy(SocketAddr::from(([127, 0, 0, 1], 4400))) {
        return Some(USB_TUNNEL_URL.to_string());
    }
    let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.set_broadcast(true).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
    let probe = br#"{"app":"soundy","type":"probe"}"#;
    for port in DISCOVERY_BASE_PORT..(DISCOVERY_BASE_PORT + DISCOVERY_SPAN) {
        let _ = socket.send_to(probe, SocketAddrV4::new(Ipv4Addr::BROADCAST, port));
    }
    let deadline = std::time::Instant::now() + timeout;
    let mut buf = [0u8; 2048];
    while std::time::Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, _from)) => {
                if let Ok(reply) = serde_json::from_slice::<DiscoveryReply>(&buf[..n]) {
                    if reply.app == DISCOVERY_APP && !reply.url.is_empty() {
                        return Some(server_base_from_mixer_url(&reply.url));
                    }
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }
    None
}

pub fn server_base_from_mixer_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    trimmed.strip_suffix("/mixer").unwrap_or(trimmed).to_string()
}

pub fn normalize_base(input: &str) -> String {
    let mut s = input.trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    let had_scheme = s.contains("://");
    if !had_scheme {
        if !s.contains(':') && !s.contains('/') {
            s = format!("http://{s}:4400");
        } else {
            s = format!("http://{s}");
        }
    }
    while s.ends_with('/') {
        s.pop();
    }
    // If user pasted /mixer URL, normalize to server base.
    if let Some(base) = s.strip_suffix("/mixer") {
        s = base.to_string();
    }
    s
}

pub fn ws_url_for(base: &str) -> String {
    let base = normalize_base(base);
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("ws://{base}")
    };
    format!("{ws}/ws?role=mixer")
}

pub fn fmt_time(seconds: f32) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "0:00".into();
    }
    if seconds > 0.0 && seconds < 10.0 {
        return format!("{seconds:.1}s");
    }
    let whole = seconds.floor() as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_host_and_mixer_urls() {
        assert_eq!(normalize_base(""), "");
        assert_eq!(normalize_base("192.168.1.10"), "http://192.168.1.10:4400");
        assert_eq!(normalize_base("192.168.1.10:4405/"), "http://192.168.1.10:4405");
        assert_eq!(
            normalize_base("http://192.168.1.10:4400/mixer/"),
            "http://192.168.1.10:4400"
        );
        assert_eq!(
            ws_url_for("192.168.1.10:4400/mixer"),
            "ws://192.168.1.10:4400/ws?role=mixer"
        );
        assert_eq!(
            ws_url_for("https://soundy.lan/mixer"),
            "wss://soundy.lan/ws?role=mixer"
        );
    }

    #[test]
    fn parses_server_frames() {
        assert!(matches!(
            parse_frame(r#"{"type":"state","payload":null}"#),
            Some(NetEvent::State(None))
        ));
        assert!(matches!(
            parse_frame(r#"{"type":"clients","mixers":2,"desktops":1}"#),
            Some(NetEvent::Clients { mixers: 2, desktops: 1 })
        ));
        let state_frame = r#"{"type":"state","payload":{"master":0.75,"tracks":[{"iid":3,"trackId":"0123456789ab","name":"Bell","scene":"Intro","gain":1.0,"muted":false,"loop":true,"duration":4.5,"pos":1.2}],"scene":{"key":"abc123","label":"Intro","index":1,"total":2},"nextScene":{"label":"Act 1","index":2},"libraryCount":5,"sentAt":999}}"#;
        match parse_frame(state_frame) {
            Some(NetEvent::State(Some(state))) => {
                assert_eq!(state.tracks.len(), 1);
                assert!(state.tracks[0].looping);
                assert_eq!(state.next_scene.unwrap().label, "Act 1");
            }
            _ => panic!("expected parsed DesktopState"),
        }
        assert!(parse_frame("not json").is_none());
    }

    #[test]
    fn formats_track_time() {
        assert_eq!(fmt_time(-1.0), "0:00");
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(4.25), "4.2s");
        assert_eq!(fmt_time(65.9), "1:05");
    }

    #[test]
    fn probes_soundy_over_tcp_tunnel() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 256];
                let _ = stream.read(&mut req);
                let _ = stream.write_all(
                    b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"libraryDir\":\"/lib\",\"port\":4400}",
                );
            }
        });
        assert!(probe_http_soundy(addr));
        let _ = handle.join();
    }
}
