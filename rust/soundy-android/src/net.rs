use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

pub const USB_TUNNEL_URL: &str = "http://127.0.0.1:4400";

use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use soundy_core::bt_proto::BtDeviceInfo;
use soundy_core::midi_proto::MidiStatusSummary;
use soundy_core::{
    DesktopState, DiscoveryReply, InfoResponse, LibraryResponse, MixerCommand, TrackConfig,
    UpdateCheck, DISCOVERY_APP, DISCOVERY_BASE_PORT, DISCOVERY_SPAN,
};

use crate::bt::BtSessionHandle;
use crate::updater::InstallOutcome;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnStatus {
    Disconnected,
    Looking,
    Connecting(String),
    Connected(String),
    PinRequired,
    Error(String),
}

pub enum NetCommand {
    Connect(String),
    SetPin(String),
    Discover,
    Disconnect,
    RefreshLibrary,
    Send(MixerCommand),
    ScanBluetooth,
    ConnectBluetooth { address: String, name: String },
    OpenBluetoothSettings,
    CheckUpdate,
    InstallUpdate { url: String },
}

pub enum NetEvent {
    Status(ConnStatus),
    Info(InfoResponse),
    Library(LibraryResponse),
    TrackConfig(TrackConfig),
    State(Option<DesktopState>),
    Clients { mixers: usize, desktops: usize },
    Discovered(String),
    MidiStatus(MidiStatusSummary),
    PinRequired(bool),
    Toast(String),
    BluetoothDevices(Result<Vec<BtDeviceInfo>, String>),
    UpdateChecked(Result<UpdateCheck, String>),
    UpdateProgress { done: u64, total: u64 },
    UpdateFinished(Result<InstallOutcome, String>),
}

#[derive(Clone)]
pub struct NetHandle {
    tx: UnboundedSender<NetCommand>,
}

impl NetHandle {
    pub fn connect(&self, url: String) {
        let _ = self.tx.send(NetCommand::Connect(url));
    }
    pub fn set_pin(&self, pin: String) {
        let _ = self.tx.send(NetCommand::SetPin(pin));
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
    pub fn refresh_library(&self) {
        let _ = self.tx.send(NetCommand::RefreshLibrary);
    }
    pub fn send(&self, cmd: MixerCommand) {
        let _ = self.tx.send(NetCommand::Send(cmd));
    }
    pub fn scan_bluetooth(&self) {
        let _ = self.tx.send(NetCommand::ScanBluetooth);
    }
    pub fn connect_bluetooth(&self, address: String, name: String) {
        let _ = self
            .tx
            .send(NetCommand::ConnectBluetooth { address, name });
    }
    pub fn open_bluetooth_settings(&self) {
        let _ = self.tx.send(NetCommand::OpenBluetoothSettings);
    }
    pub fn check_update(&self) {
        let _ = self.tx.send(NetCommand::CheckUpdate);
    }
    pub fn install_update(&self, url: String) {
        let _ = self.tx.send(NetCommand::InstallUpdate { url });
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
    let mut current_base: Option<String> = None;
    let mut current_pin: String = String::new();
    let mut cmd_tx: Option<UnboundedSender<MixerCommand>> = None;
    let mut ws_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut bt_session: Option<BtSessionHandle> = None;
    let mut install_in_flight = false;
    let discover_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (inner_tx, mut inner_rx) = unbounded_channel::<NetEvent>();

    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break; };
                match cmd {
                    NetCommand::Connect(url) => {
                        discover_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let (base, extracted_pin) = extract_base_and_pin(&url);
                        if let Some(pin) = extracted_pin {
                            current_pin = pin;
                        }
                        if base.is_empty() {
                            emit(&ev, &ctx, NetEvent::Status(ConnStatus::Error(
                                "Enter a server address like 192.168.1.10:4400".into(),
                            )));
                            continue;
                        }
                        if let Some(bt) = bt_session.take() {
                            bt.close();
                        }
                        current_base = Some(base.clone());
                        restart_ws(&mut ws_task, &mut cmd_tx, base.clone(), current_pin.clone(), inner_tx.clone());
                        spawn_sync_rest(base.clone(), inner_tx.clone());
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Connecting(base)));
                    }
                    NetCommand::SetPin(pin) => {
                        current_pin = pin.trim().to_string();
                        if let Some(bt) = &bt_session {
                            bt.send_hello(Some(current_pin.clone()));
                        } else if let Some(base) = current_base.clone() {
                            restart_ws(&mut ws_task, &mut cmd_tx, base.clone(), current_pin.clone(), inner_tx.clone());
                            spawn_sync_rest(base.clone(), inner_tx.clone());
                            emit(&ev, &ctx, NetEvent::Status(ConnStatus::Connecting(base)));
                        }
                    }
                    NetCommand::Discover => {
                        let gen_snapshot = discover_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        let gen_ref = discover_gen.clone();
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Looking));
                        let inner = inner_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let _ = inner.send(NetEvent::MidiStatus(crate::midi::probe_midi_status()));
                            match discover_once(Duration::from_millis(1800)) {
                                Some(url) => {
                                    if gen_ref.load(std::sync::atomic::Ordering::Relaxed) == gen_snapshot {
                                        let _ = inner.send(NetEvent::Discovered(url));
                                    }
                                }
                                None => {
                                    if gen_ref.load(std::sync::atomic::Ordering::Relaxed) == gen_snapshot {
                                        let _ = inner.send(NetEvent::Status(ConnStatus::Error(
                                            "No Soundy server found on Wi-Fi or USB. Enable USB Tethering or tap USB, or enter the laptop address.".into(),
                                        )));
                                    }
                                }
                            }
                        });
                    }
                    NetCommand::Disconnect => {
                        discover_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        current_base = None;
                        cmd_tx = None;
                        if let Some(task) = ws_task.take() {
                            task.abort();
                        }
                        if let Some(bt) = bt_session.take() {
                            bt.close();
                        }
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Disconnected));
                        emit(&ev, &ctx, NetEvent::State(None));
                    }
                    NetCommand::RefreshLibrary => {
                        if let Some(bt) = &bt_session {
                            bt.request_sync();
                        } else if let Some(base) = current_base.clone() {
                            spawn_sync_rest(base, inner_tx.clone());
                        }
                    }
                    NetCommand::Send(command) => {
                        if let Some(bt) = &bt_session {
                            bt.send_command(command);
                        } else if let Some(tx) = &cmd_tx {
                            let _ = tx.send(command);
                        }
                    }
                    NetCommand::ScanBluetooth => {
                        let ev_c = ev.clone();
                        let ctx_c = ctx.clone();
                        tokio::task::spawn_blocking(move || {
                            let res = crate::bt::list_paired_devices();
                            emit(&ev_c, &ctx_c, NetEvent::BluetoothDevices(res));
                        });
                    }
                    NetCommand::ConnectBluetooth { address, name } => {
                        discover_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        current_base = None;
                        cmd_tx = None;
                        if let Some(task) = ws_task.take() {
                            task.abort();
                        }
                        if let Some(bt) = bt_session.take() {
                            bt.close();
                        }
                        emit(
                            &ev,
                            &ctx,
                            NetEvent::Status(ConnStatus::Connecting(format!("bt://{name}"))),
                        );
                        let handle = crate::bt::spawn_bt_session(
                            address,
                            name,
                            current_pin.clone(),
                            inner_tx.clone(),
                        );
                        bt_session = Some(handle);
                    }
                    NetCommand::OpenBluetoothSettings => {
                        tokio::task::spawn_blocking(|| {
                            let _ = crate::bt::open_bluetooth_settings();
                        });
                    }
                    NetCommand::CheckUpdate => {
                        let ev_c = ev.clone();
                        let ctx_c = ctx.clone();
                        tokio::task::spawn_blocking(move || {
                            let res = crate::updater::check_latest_release();
                            emit(&ev_c, &ctx_c, NetEvent::UpdateChecked(res));
                        });
                    }
                    NetCommand::InstallUpdate { url } => {
                        if install_in_flight {
                            continue;
                        }
                        install_in_flight = true;
                        let ev_c = ev.clone();
                        let ctx_c = ctx.clone();
                        let inner = inner_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let mut last_done = 0u64;
                            let res = crate::updater::download_and_install_apk(
                                &url,
                                |done, total| {
                                    if done != last_done || total == 0 {
                                        last_done = done;
                                        emit(
                                            &ev_c,
                                            &ctx_c,
                                            NetEvent::UpdateProgress { done, total },
                                        );
                                    }
                                },
                            );
                            let _ = inner.send(NetEvent::UpdateFinished(res));
                        });
                    }
                }
            }
            event = inner_rx.recv() => {
                let Some(event) = event else { break; };
                match event {
                    NetEvent::Discovered(url) => {
                        if let Some(bt) = bt_session.take() {
                            bt.close();
                        }
                        current_base = Some(url.clone());
                        restart_ws(&mut ws_task, &mut cmd_tx, url.clone(), current_pin.clone(), inner_tx.clone());
                        spawn_sync_rest(url.clone(), inner_tx.clone());
                        emit(&ev, &ctx, NetEvent::Status(ConnStatus::Connecting(url)));
                    }
                    NetEvent::UpdateFinished(res) => {
                        install_in_flight = false;
                        emit(&ev, &ctx, NetEvent::UpdateFinished(res));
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

fn spawn_sync_rest(base: String, ev: UnboundedSender<NetEvent>) {
    tokio::spawn(async move {
        if let Ok(info) = http_get_json::<InfoResponse>(&base, "/api/info").await {
            let _ = ev.send(NetEvent::Info(info));
        }
        if let Ok(lib) = http_get_json::<LibraryResponse>(&base, "/api/library").await {
            let _ = ev.send(NetEvent::Library(lib));
        }
        if let Ok(cfg) = http_get_json::<TrackConfig>(&base, "/api/tracks/config").await {
            let _ = ev.send(NetEvent::TrackConfig(cfg));
        }
    });
}

async fn http_get_json<T: DeserializeOwned>(base: &str, path: &str) -> Result<T, String> {
    let host_port = base
        .strip_prefix("http://")
        .or_else(|| base.strip_prefix("https://"))
        .unwrap_or(base)
        .split('/')
        .next()
        .unwrap_or("");
    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        let port = p.parse::<u16>().unwrap_or(4400);
        (h.to_string(), port)
    } else {
        (host_port.to_string(), 4400)
    };
    if host.is_empty() {
        return Err("empty host".into());
    }
    let addr = format!("{host}:{port}");
    let mut stream = tokio::time::timeout(
        Duration::from_millis(2000),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| "connect timeout".to_string())?
    .map_err(|e| e.to_string())?;

    let req = format!(
        "GET {path} HTTP/1.0\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let limit = 8 * 1024 * 1024usize;
    loop {
        let n = tokio::time::timeout(Duration::from_millis(2500), stream.read(&mut buf))
            .await
            .map_err(|_| "read timeout".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if raw.len() + n > limit {
            return Err("response too large".into());
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("bad HTTP response".into());
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    serde_json::from_slice::<T>(&raw[split + 4..]).map_err(|e| e.to_string())
}

fn restart_ws(
    ws_task: &mut Option<tokio::task::JoinHandle<()>>,
    cmd_tx: &mut Option<UnboundedSender<MixerCommand>>,
    base: String,
    pin: String,
    ev: UnboundedSender<NetEvent>,
) {
    if let Some(task) = ws_task.take() {
        task.abort();
    }
    let (tx, rx) = unbounded_channel();
    *cmd_tx = Some(tx);
    *ws_task = Some(tokio::spawn(ws_loop(base, pin, rx, ev)));
}

async fn ws_loop(
    base: String,
    pin: String,
    mut cmd_rx: UnboundedReceiver<MixerCommand>,
    ev: UnboundedSender<NetEvent>,
) {
    let ws_url = ws_url_for_pin(&base, &pin);
    let mut backoff = 800u64;
    loop {
        let _ = ev.send(NetEvent::Status(ConnStatus::Connecting(base.clone())));
        match connect_async(&ws_url).await {
            Ok((ws, _)) => {
                backoff = 800;
                let _ = ev.send(NetEvent::Status(ConnStatus::Connected(base.clone())));
                spawn_sync_rest(base.clone(), ev.clone());
                let (mut sink, mut stream) = ws.split();
                let mut pin_rejected = false;
                loop {
                    tokio::select! {
                        msg = cmd_rx.recv() => {
                            let Some(cmd) = msg else { return; };
                            let Ok(payload) = serde_json::to_value(&cmd) else { continue; };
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
                                Some(Ok(Message::Close(frame))) => {
                                    if let Some(cf) = frame {
                                        let code: u16 = cf.code.into();
                                        if code == 4001 || code == 4003 {
                                            pin_rejected = true;
                                        }
                                    }
                                    break;
                                }
                                None | Some(Err(_)) => break,
                                Some(Ok(Message::Frame(_))) => {}
                            }
                        }
                    }
                }
                let _ = ev.send(NetEvent::State(None));
                if pin_rejected {
                    let _ = ev.send(NetEvent::PinRequired(true));
                    let _ = ev.send(NetEvent::Status(ConnStatus::PinRequired));
                    return;
                }
                log::warn!("Disconnected from {base}");
                let _ = ev.send(NetEvent::Status(ConnStatus::Error(format!(
                    "Disconnected from {base}. Reconnecting..."
                ))));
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
        "trackConfig" => {
            let payload = value.get("payload").cloned().unwrap_or(Value::Null);
            serde_json::from_value::<TrackConfig>(payload)
                .ok()
                .map(NetEvent::TrackConfig)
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

fn parse_proc_net_arp(contents: &str) -> Vec<Ipv4Addr> {
    let mut tether_ips = Vec::new();
    let mut other_ips = Vec::new();
    for line in contents.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let Ok(ip) = cols[0].parse::<Ipv4Addr>() else {
            continue;
        };
        if ip.is_loopback() || ip.is_unspecified() {
            continue;
        }
        if cols[3] == "00:00:00:00:00:00" {
            continue;
        }
        let iface = cols[5].to_ascii_lowercase();
        if iface.starts_with("rndis")
            || iface.starts_with("usb")
            || iface.starts_with("ncm")
            || iface.starts_with("eth")
        {
            tether_ips.push(ip);
        } else {
            other_ips.push(ip);
        }
    }
    tether_ips.extend(other_ips);
    tether_ips
}

fn parse_proc_net_route_gateways(contents: &str) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    for line in contents.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let Ok(raw) = u32::from_str_radix(cols[2], 16) else {
            continue;
        };
        if raw == 0 {
            continue;
        }
        // /proc/net/route stores gateway in host byte order (little-endian on ARM/x86).
        let bytes = raw.to_le_bytes();
        let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
        if !ip.is_loopback() && !ip.is_unspecified() && !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

fn discover_once(timeout: Duration) -> Option<String> {
    // 1. Check ADB reverse USB tunnel first (127.0.0.1:4400 refuses immediately if absent).
    if probe_http_soundy(SocketAddr::from(([127, 0, 0, 1], 4400))) {
        return Some(USB_TUNNEL_URL.to_string());
    }

    // 2. Check USB Tethering peers directly via /proc/net/arp and /proc/net/route.
    let mut peer_candidates = Vec::new();
    if let Ok(arp) = std::fs::read_to_string("/proc/net/arp") {
        peer_candidates.extend(parse_proc_net_arp(&arp));
    }
    if let Ok(route) = std::fs::read_to_string("/proc/net/route") {
        for gw in parse_proc_net_route_gateways(&route) {
            if !peer_candidates.contains(&gw) {
                peer_candidates.push(gw);
            }
        }
    }
    let mut broadcasts = vec![Ipv4Addr::BROADCAST];
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip.is_loopback() {
                    continue;
                }
                if let Some(bcast) = v4.broadcast {
                    if !broadcasts.contains(&bcast) {
                        broadcasts.push(bcast);
                    }
                }
                let oct = v4.ip.octets();
                if matches!(
                    soundy_core::classify_interface_kind(&iface.name),
                    "usb_tether" | "bt_pan"
                ) {
                    let gw = Ipv4Addr::new(oct[0], oct[1], oct[2], 1);
                    if !peer_candidates.contains(&gw) {
                        peer_candidates.push(gw);
                    }
                }
            }
        }
    }
    for peer in peer_candidates.into_iter().take(6) {
        if probe_http_soundy(SocketAddr::new(peer.into(), 4400)) {
            return Some(format!("http://{peer}:4400"));
        }
    }

    // 3. Broadcast UDP discovery across global & subnet broadcasts (Wi-Fi + USB Tether).
    let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.set_broadcast(true).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
    let probe = br#"{"app":"soundy","type":"probe"}"#;
    for bcast in broadcasts {
        for port in DISCOVERY_BASE_PORT..(DISCOVERY_BASE_PORT + DISCOVERY_SPAN) {
            let _ = socket.send_to(probe, SocketAddrV4::new(bcast, port));
        }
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

fn percent_encode_param(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode_param(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn extract_base_and_pin(input: &str) -> (String, Option<String>) {
    let raw = input.trim();
    if let Some((before_q, query)) = raw.split_once('?') {
        let mut pin = None;
        for part in query.split('&') {
            if let Some(val) = part.strip_prefix("pin=") {
                let decoded = percent_decode_param(val.trim());
                if !decoded.trim().is_empty() {
                    pin = Some(decoded.trim().to_string());
                }
            }
        }
        return (normalize_base(before_q), pin);
    }
    (normalize_base(raw), None)
}

pub fn normalize_base(input: &str) -> String {
    let mut s = input.split('?').next().unwrap_or("").trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    let had_scheme = s.contains("://");
    if !had_scheme {
        let authority = s.split('/').next().unwrap_or("");
        let rest = &s[authority.len()..];
        if !authority.contains(':') && !authority.is_empty() {
            s = format!("http://{authority}:4400{rest}");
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

#[cfg(test)]
pub fn ws_url_for(base: &str) -> String {
    ws_url_for_pin(base, "")
}

pub fn ws_url_for_pin(base: &str, pin: &str) -> String {
    let base = normalize_base(base);
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("ws://{base}")
    };
    let clean = pin.trim();
    if clean.is_empty() {
        format!("{ws}/ws?role=mixer")
    } else {
        format!("{ws}/ws?role=mixer&pin={}", percent_encode_param(clean))
    }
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
        assert_eq!(fmt_time(75.9), "1:15");
    }

    #[test]
    fn probes_soundy_over_tcp_tunnel() {
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut conn, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = conn.read(&mut req);
                let body = r#"{"libraryDir":"C:/lib","port":4400,"lanUrl":"http://127.0.0.1:4400/mixer","version":"0.3.0","discovery":null,"apk":null}"#;
                let resp = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = conn.write_all(resp.as_bytes());
            }
        });
        assert!(probe_http_soundy(addr));
        let _ = handle.join();
    }

    #[test]
    fn parses_proc_net_arp_and_route_for_tether_peers() {
        let arp = "IP address       HW type     Flags       HW address            Mask     Device\n\
                   192.168.42.129   0x1         0x2         aa:bb:cc:dd:ee:ff     *        rndis0\n\
                   192.168.1.1      0x1         0x0         00:00:00:00:00:00     *        wlan0\n";
        assert_eq!(parse_proc_net_arp(arp), vec![Ipv4Addr::new(192, 168, 42, 129)]);

        let route = "Iface\tDestination\tGateway\tFlags\n\
                     rndis0\t00000000\t812AA8C0\t0003\n";
        assert_eq!(
            parse_proc_net_route_gateways(route),
            vec![Ipv4Addr::new(192, 168, 42, 129)]
        );
    }
}
