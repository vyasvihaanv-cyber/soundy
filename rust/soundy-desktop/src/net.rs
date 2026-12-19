//! Networking and background work for the native desktop app.
//!
//! The desktop embeds `soundyd` by default (or talks to `--server <url>`),
//! connects to `/ws?role=desktop`, publishes state snapshots and handles the
//! REST operations (imports, scene saves, pairing, reveal). All audio files
//! are downloaded and decoded in background tasks with bounded concurrency.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use soundy_core::{
    parse_command, parse_github_release, AddressInfo, DesktopState, ImportResponse, InfoResponse,
    LibraryResponse, MixerCommand, MixerPermission, PairingResponse, Scene, ScriptCue, Track,
    TrackConfig, TrackEditRequest, TrackEditResponse, UpdateCheck, GITHUB_LATEST_API,
};
use soundyd::{start_server, ServerConfig, ServerHandle};
use tokio::sync::{mpsc, Semaphore};
use std::thread::JoinHandle;
use tokio::task::JoinSet;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::audio::{decode_audio, Decoded};
use crate::usb::{self, UsbSnapshot};

#[derive(Clone, Debug)]
pub struct NetConfig {
    pub external: Option<String>,
    pub library_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub discovery: bool,
    pub pairing_pin: Option<String>,
    pub permission: MixerPermission,
}

pub enum ImportSource {
    Path(PathBuf),
}

pub enum NetCommand {
    State(DesktopState),
    Import { name: String, source: ImportSource },
    PutScenes(Vec<Scene>),
    PutCues(Vec<ScriptCue>),
    FetchTrackConfig,
    PutTrackOrder(Vec<String>),
    EditTrack { id: String, req: TrackEditRequest },
    DeleteTrack(String),
    FetchPairing,
    SetAccess { pin: Option<String>, permission: MixerPermission },
    ExportShow(PathBuf),
    SwitchLibrary(PathBuf),
    FetchAddresses,
    Reveal,
    RefreshLibrary,
    UsbScan(u16),
    UsbConnect { serial: String, port: u16 },
    UsbDisconnect { serial: String, port: u16 },
    UsbInstallApk { serial: String, port: u16 },
    CheckUpdate,
    InstallUpdate { desktop_url: String, android_url: Option<String> },
    Shutdown,
}

pub enum NetEvent {
    Info(InfoResponse),
    Connected,
    Disconnected,
    Tracks(Vec<Track>),
    Scenes(Vec<Scene>),
    Cues(Vec<ScriptCue>),
    TrackConfig(TrackConfig),
    TrackEdited(Result<TrackEditResponse, String>),
    TrackDeleted(Result<String, String>),
    ExportDone(Result<PathBuf, String>),
    AccessUpdated(Result<(), String>),
    ShowSwitched(PathBuf),
    Clients { mixers: usize, desktops: usize },
    Command(MixerCommand),
    Pairing(Result<PairingResponse, String>),
    Addresses(Vec<AddressInfo>),
    UsbStatus(UsbSnapshot),
    UsbActionDone(Result<String, String>),
    ImportDone {
        name: String,
        result: Result<ImportResponse, String>,
    },
    UpdateChecked(Result<UpdateCheck, String>),
    UpdateProgress {
        stage: String,
        downloaded: u64,
        total: u64,
    },
    UpdateReady(Result<PathBuf, String>),
    Decoded {
        track_id: String,
        modified: u64,
        result: Result<Arc<Decoded>, String>,
    },
    Toast(String),
    RevealDone(Result<(), String>),
}

/// Cheap cloneable sender used by the UI to talk to the network thread.
#[derive(Clone)]
pub struct NetHandle {
    tx: mpsc::UnboundedSender<NetCommand>,
}

impl NetHandle {
    fn send(&self, cmd: NetCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn send_state(&self, state: DesktopState) {
        self.send(NetCommand::State(state));
    }

    pub fn import_zip(&self, name: String, source: ImportSource) {
        self.send(NetCommand::Import { name, source });
    }

    pub fn put_scenes(&self, scenes: Vec<Scene>) {
        self.send(NetCommand::PutScenes(scenes));
    }

    pub fn put_cues(&self, cues: Vec<ScriptCue>) {
        self.send(NetCommand::PutCues(cues));
    }

    pub fn fetch_track_config(&self) {
        self.send(NetCommand::FetchTrackConfig);
    }

    pub fn put_track_order(&self, order: Vec<String>) {
        self.send(NetCommand::PutTrackOrder(order));
    }

    pub fn edit_track(&self, id: String, req: TrackEditRequest) {
        self.send(NetCommand::EditTrack { id, req });
    }

    pub fn delete_track(&self, id: String) {
        self.send(NetCommand::DeleteTrack(id));
    }

    pub fn fetch_pairing(&self) {
        self.send(NetCommand::FetchPairing);
    }

    pub fn set_access(&self, pin: Option<String>, permission: MixerPermission) {
        self.send(NetCommand::SetAccess { pin, permission });
    }

    pub fn export_show(&self, path: PathBuf) {
        self.send(NetCommand::ExportShow(path));
    }

    pub fn switch_library(&self, dir: PathBuf) {
        self.send(NetCommand::SwitchLibrary(dir));
    }

    pub fn fetch_addresses(&self) {
        self.send(NetCommand::FetchAddresses);
    }

    pub fn reveal(&self) {
        self.send(NetCommand::Reveal);
    }

    pub fn refresh_library(&self) {
        self.send(NetCommand::RefreshLibrary);
    }

    pub fn usb_scan(&self, port: u16) {
        self.send(NetCommand::UsbScan(port));
    }

    pub fn usb_connect(&self, serial: String, port: u16) {
        self.send(NetCommand::UsbConnect { serial, port });
    }

    pub fn usb_disconnect(&self, serial: String, port: u16) {
        self.send(NetCommand::UsbDisconnect { serial, port });
    }

    pub fn usb_install_apk(&self, serial: String, port: u16) {
        self.send(NetCommand::UsbInstallApk { serial, port });
    }

    pub fn check_update(&self) {
        self.send(NetCommand::CheckUpdate);
    }

    pub fn install_update(&self, desktop_url: String, android_url: Option<String>) {
        self.send(NetCommand::InstallUpdate {
            desktop_url,
            android_url,
        });
    }

    pub fn shutdown(&self) {
        self.send(NetCommand::Shutdown);
    }
}

/// Starts the network thread. The returned receiver yields events for the UI
/// (or the headless smoke loop). Keep the `JoinHandle` and call `shutdown()`
/// on the handle before joining.
pub fn spawn_net(
    cfg: NetConfig,
) -> (
    NetHandle,
    Receiver<NetEvent>,
    JoinHandle<()>,
) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let handle = NetHandle { tx: cmd_tx };
    let thread = std::thread::Builder::new()
        .name("soundy-net".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ev_tx.send(NetEvent::Toast(format!(
                        "Could not start network runtime: {err}"
                    )));
                    return;
                }
            };
            runtime.block_on(run_net(cfg, cmd_rx, ev_tx));
            // Do not block window/headless exit indefinitely if a large file is still decoding.
            runtime.shutdown_timeout(Duration::from_millis(400));
        })
        .expect("spawn soundy network thread");
    (handle, ev_rx, thread)
}

enum WsMsg {
    Connected,
    Disconnected,
    Frame(String),
    RefreshedTracks(Vec<Track>),
}

async fn run_net(
    mut cfg: NetConfig,
    mut cmd_rx: mpsc::UnboundedReceiver<NetCommand>,
    ev_tx: Sender<NetEvent>,
) {
    let client = match Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            let _ = ev_tx.send(NetEvent::Toast(format!("Could not create HTTP client: {err}")));
            return;
        }
    };

    let mut server: Option<ServerHandle> = None;
    let base = if let Some(external) = &cfg.external {
        normalize_base(external)
    } else {
        let mut last_error = String::new();
        loop {
            let config = ServerConfig {
                library_dir: cfg.library_dir.clone(),
                host: cfg.host.clone(),
                port: cfg.port,
                discovery: cfg.discovery,
                version: env!("CARGO_PKG_VERSION").to_string(),
                apk_path: None,
                pairing_pin: cfg.pairing_pin.clone(),
                permission: cfg.permission,
            };
            match start_server(config).await {
                Ok(handle) => {
                    let base = format!("http://127.0.0.1:{}", handle.info().port);
                    server = Some(handle);
                    break base;
                }
                Err(err) => {
                    let message = err.to_string();
                    if message != last_error {
                        let _ = ev_tx.send(NetEvent::Toast(format!(
                            "Soundy server failed to start: {message} (retrying)"
                        )));
                        last_error = message;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                        cmd = cmd_rx.recv() => {
                            if matches!(cmd, Some(NetCommand::Shutdown) | None) {
                                return;
                            }
                        }
                    }
                }
            }
        }
    };

    let ws_url = ws_url_for(&base);
    let (ws_msg_tx, mut ws_msg_rx) = mpsc::unbounded_channel::<WsMsg>();
    let (state_tx, mut state_rx_holder) = {
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        (tx, Some(rx))
    };
    let mut ws_task = Some(tokio::spawn(ws_loop(ws_url, state_rx_holder.take().unwrap(), ws_msg_tx.clone())));
    let mut state_tx = state_tx;

    let mut session = Session {
        client: client.clone(),
        base,
        ev: ev_tx,
        ws_msg_tx: ws_msg_tx.clone(),
        tasks: JoinSet::new(),
        sem: Arc::new(Semaphore::new(3)),
        requested: HashMap::new(),
    };

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(NetCommand::Shutdown) | None => break,
                    Some(NetCommand::SwitchLibrary(new_dir)) => {
                        if cfg.external.is_some() {
                            let _ = session.ev.send(NetEvent::Toast(
                                "Cannot switch library folder when attached to --server".to_string(),
                            ));
                            continue;
                        }
                        if let Some(task) = ws_task.take() {
                            task.abort();
                            let _ = task.await;
                        }
                        if let Some(handle) = server.take() {
                            handle.shutdown().await;
                        }
                        cfg.library_dir = new_dir.clone();
                        let config = ServerConfig {
                            library_dir: cfg.library_dir.clone(),
                            host: cfg.host.clone(),
                            port: cfg.port,
                            discovery: cfg.discovery,
                            version: env!("CARGO_PKG_VERSION").to_string(),
                            apk_path: None,
                            pairing_pin: cfg.pairing_pin.clone(),
                            permission: cfg.permission,
                        };
                        match start_server(config).await {
                            Ok(handle) => {
                                session.base = format!("http://127.0.0.1:{}", handle.info().port);
                                server = Some(handle);
                                session.requested.clear();
                                let (next_tx, next_rx) = mpsc::unbounded_channel::<String>();
                                state_tx = next_tx;
                                ws_task = Some(tokio::spawn(ws_loop(
                                    ws_url_for(&session.base),
                                    next_rx,
                                    ws_msg_tx.clone(),
                                )));
                                let _ = session.ev.send(NetEvent::ShowSwitched(new_dir));
                            }
                            Err(err) => {
                                let _ = session.ev.send(NetEvent::Toast(format!(
                                    "Could not open show folder: {err}"
                                )));
                            }
                        }
                    }
                    Some(NetCommand::SetAccess { pin, permission }) => {
                        cfg.pairing_pin = pin.clone();
                        cfg.permission = permission;
                        if let Some(handle) = &server {
                            handle.set_access(pin.clone(), permission);
                            let _ = session.ev.send(NetEvent::AccessUpdated(Ok(())));
                            session.spawn_info();
                        } else {
                            session.spawn_set_access(pin, permission);
                        }
                    }
                    Some(cmd) => {
                        if session.handle_command(cmd, &state_tx) {
                            break;
                        }
                    }
                }
            }
            msg = ws_msg_rx.recv() => {
                match msg {
                    Some(WsMsg::Connected) => {
                        let _ = session.ev.send(NetEvent::Connected);
                        session.spawn_info();
                        session.spawn_track_config();
                        session.spawn_cues();
                        session.spawn_addresses();
                    }
                    Some(WsMsg::Disconnected) => {
                        let _ = session.ev.send(NetEvent::Disconnected);
                    }
                    Some(WsMsg::Frame(text)) => session.handle_frame(&text),
                    Some(WsMsg::RefreshedTracks(tracks)) => {
                        session.requested.clear();
                        session.schedule_loads(&tracks);
                        let _ = session.ev.send(NetEvent::Tracks(tracks));
                    }
                    None => break,
                }
            }
            _ = session.tasks.join_next(), if !session.tasks.is_empty() => {}
        }
    }

    drop(state_tx);
    drop(session);
    if let Some(task) = ws_task.take() {
        task.abort();
        let _ = task.await;
    }
    if let Some(handle) = server {
        handle.shutdown().await;
    }
}

struct Session {
    client: Client,
    base: String,
    ev: Sender<NetEvent>,
    ws_msg_tx: mpsc::UnboundedSender<WsMsg>,
    tasks: JoinSet<()>,
    sem: Arc<Semaphore>,
    requested: HashMap<String, u64>,
}

impl Session {
    fn handle_command(
        &mut self,
        cmd: NetCommand,
        state_tx: &mpsc::UnboundedSender<String>,
    ) -> bool {
        match cmd {
            NetCommand::State(state) => {
                let text = json!({ "type": "state", "payload": state }).to_string();
                let _ = state_tx.send(text);
            }
            NetCommand::Import { name, source } => self.spawn_import(name, source),
            NetCommand::PutScenes(scenes) => self.spawn_put_scenes(scenes),
            NetCommand::PutCues(cues) => self.spawn_put_cues(cues),
            NetCommand::FetchTrackConfig => self.spawn_track_config(),
            NetCommand::PutTrackOrder(order) => self.spawn_put_track_order(order),
            NetCommand::EditTrack { id, req } => self.spawn_edit_track(id, req),
            NetCommand::DeleteTrack(id) => self.spawn_delete_track(id),
            NetCommand::FetchPairing => self.spawn_pairing(),
            NetCommand::SetAccess { .. } | NetCommand::SwitchLibrary(_) => {}
            NetCommand::ExportShow(path) => self.spawn_export_show(path),
            NetCommand::FetchAddresses => self.spawn_addresses(),
            NetCommand::Reveal => self.spawn_reveal(),
            NetCommand::RefreshLibrary => self.spawn_refresh_library(),
            NetCommand::UsbScan(port) => self.spawn_usb_scan(port),
            NetCommand::UsbConnect { serial, port } => self.spawn_usb_connect(serial, port),
            NetCommand::UsbDisconnect { serial, port } => self.spawn_usb_disconnect(serial, port),
            NetCommand::UsbInstallApk { serial, port } => self.spawn_usb_install(serial, port),
            NetCommand::CheckUpdate => self.spawn_check_update(),
            NetCommand::InstallUpdate {
                desktop_url,
                android_url,
            } => self.spawn_install_update(desktop_url, android_url),
            NetCommand::Shutdown => return true,
        }
        false
    }

    fn spawn_info(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/info", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            match get_json::<InfoResponse>(&client, &url).await {
                Ok(info) => {
                    let _ = ev.send(NetEvent::Info(info));
                }
                Err(err) => {
                    let _ = ev.send(NetEvent::Toast(format!("Could not read server info: {err}")));
                }
            }
        });
    }

    fn spawn_track_config(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/tracks/config", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            if let Ok(config) = get_json::<TrackConfig>(&client, &url).await {
                let _ = ev.send(NetEvent::TrackConfig(config));
            }
        });
    }

    fn spawn_cues(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/cues", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            if let Ok(v) = get_json::<Value>(&client, &url).await {
                if let Some(cues) = v
                    .get("cues")
                    .and_then(|c| serde_json::from_value::<Vec<ScriptCue>>(c.clone()).ok())
                {
                    let _ = ev.send(NetEvent::Cues(cues));
                }
            }
        });
    }

    fn spawn_put_cues(&mut self, cues: Vec<ScriptCue>) {
        let client = self.client.clone();
        let base = self.base.clone();
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let url = format!("{base}/api/cues");
            if let Ok(resp) = client.put(&url).json(&json!({ "cues": cues })).send().await {
                if resp.status().is_success() {
                    if let Ok(v) = resp.json::<Value>().await {
                        if let Some(saved) = v
                            .get("cues")
                            .and_then(|c| serde_json::from_value::<Vec<ScriptCue>>(c.clone()).ok())
                        {
                            let _ = ev.send(NetEvent::Cues(saved));
                        }
                    }
                } else {
                    let status = resp.status().as_u16();
                    let text = resp.text().await.unwrap_or_default();
                    let _ = ev.send(NetEvent::Toast(format!(
                        "Could not save script cues: {}",
                        parse_error(&text, status)
                    )));
                }
            }
        });
    }

    fn spawn_addresses(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/addresses", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            if let Ok(addrs) = get_json::<Vec<AddressInfo>>(&client, &url).await {
                let _ = ev.send(NetEvent::Addresses(addrs));
            }
        });
    }

    fn spawn_set_access(&mut self, pin: Option<String>, permission: MixerPermission) {
        let client = self.client.clone();
        let url = format!("{}/api/access", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let resp = client
                    .post(&url)
                    .json(&json!({ "pin": pin, "permission": permission }))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err(parse_error(&text, status.as_u16()));
                }
                Ok(())
            }
            .await;
            let _ = ev.send(NetEvent::AccessUpdated(result));
        });
    }

    fn spawn_export_show(&mut self, dest: PathBuf) {
        let client = self.client.clone();
        let url = format!("{}/api/export", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
                let status = resp.status();
                if !status.is_success() {
                    let text = resp.text().await.unwrap_or_default();
                    return Err(parse_error(&text, status.as_u16()));
                }
                let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
                tokio::fs::write(&dest, &bytes)
                    .await
                    .map_err(|e| format!("Could not write {}: {e}", dest.display()))?;
                Ok(dest)
            }
            .await;
            let _ = ev.send(NetEvent::ExportDone(result));
        });
    }

    fn spawn_check_update(&mut self) {
        let client = self.client.clone();
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let resp = client
                    .get(GITHUB_LATEST_API)
                    .header(
                        reqwest::header::USER_AGENT,
                        format!("Soundy-Desktop/{}", env!("CARGO_PKG_VERSION")),
                    )
                    .header(reqwest::header::ACCEPT, "application/vnd.github+json")
                    .send()
                    .await
                    .map_err(|e| format!("Network check failed: {e}"))?;
                let status = resp.status();
                let text = resp.text().await.map_err(|e| e.to_string())?;
                if !status.is_success() {
                    return Err(format!("GitHub API returned HTTP {status}"));
                }
                parse_github_release(env!("CARGO_PKG_VERSION"), &text)
                    .map_err(|e| e.message())
            }
            .await;
            let _ = ev.send(NetEvent::UpdateChecked(result));
        });
    }

    fn spawn_install_update(&mut self, desktop_url: String, android_url: Option<String>) {
        let client = self.client.clone();
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let exe = std::env::current_exe()
                    .map_err(|e| format!("Could not locate executable: {e}"))?;
                let exe_dir = exe
                    .parent()
                    .ok_or_else(|| "Could not determine application folder".to_string())?;
                let stage_exe = exe_dir.join("soundy-desktop.exe.new");

                download_with_progress(
                    &client,
                    &desktop_url,
                    &stage_exe,
                    "Downloading desktop update...",
                    &ev,
                )
                .await?;

                // Sanity-check PE header before touching the live binary.
                let head = tokio::fs::read(&stage_exe)
                    .await
                    .map_err(|e| format!("Reading staged update: {e}"))?;
                if head.len() < 262_144 || !head.starts_with(b"MZ") {
                    let _ = tokio::fs::remove_file(&stage_exe).await;
                    return Err("Downloaded file is not a valid Windows executable".into());
                }

                // Optionally cache latest phone APK alongside executable or AppData for LAN/USB pairing.
                if let Some(apk_url) = android_url {
                    let apk_dest = exe_dir.join("soundy-mixer.apk");
                    let apk_tmp = exe_dir.join("soundy-mixer.apk.tmp");
                    if download_with_progress(
                        &client,
                        &apk_url,
                        &apk_tmp,
                        "Caching Android APK for LAN/USB...",
                        &ev,
                    )
                    .await
                    .is_ok()
                    {
                        if tokio::fs::rename(&apk_tmp, &apk_dest).await.is_err() {
                            if let Ok(appdata) = std::env::var("APPDATA") {
                                let fallback_dir = PathBuf::from(appdata).join("Soundy");
                                let _ = tokio::fs::create_dir_all(&fallback_dir).await;
                                let _ = tokio::fs::rename(
                                    &apk_tmp,
                                    fallback_dir.join("soundy-mixer.apk"),
                                )
                                .await;
                            }
                        }
                    }
                    let _ = tokio::fs::remove_file(&apk_tmp).await;
                }

                Ok(stage_exe)
            }
            .await;
            let _ = ev.send(NetEvent::UpdateReady(result));
        });
    }

    fn spawn_put_track_order(&mut self, order: Vec<String>) {
        let client = self.client.clone();
        let url = format!("{}/api/tracks/order", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let response = client.put(&url).json(&json!({ "order": order })).send().await;
            match response {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if !status.is_success() {
                        let _ = ev.send(NetEvent::Toast(format!(
                            "Could not save sound order: {}",
                            parse_error(&text, status.as_u16())
                        )));
                    } else if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        if let Some(cfg) = v.get("config").and_then(|c| serde_json::from_value::<TrackConfig>(c.clone()).ok()) {
                            let _ = ev.send(NetEvent::TrackConfig(cfg));
                        }
                    }
                }
                Err(err) => {
                    let _ = ev.send(NetEvent::Toast(format!("Could not save sound order: {err}")));
                }
            }
        });
    }

    fn spawn_edit_track(&mut self, id: String, req: TrackEditRequest) {
        let client = self.client.clone();
        let url = format!("{}/api/tracks/{id}/edit", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let resp = client.post(&url).json(&req).send().await.map_err(|e| e.to_string())?;
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err(parse_error(&text, status.as_u16()));
                }
                serde_json::from_str::<TrackEditResponse>(&text).map_err(|e| e.to_string())
            }
            .await;
            let _ = ev.send(NetEvent::TrackEdited(result));
        });
    }

    fn spawn_delete_track(&mut self, id: String) {
        let client = self.client.clone();
        let url = format!("{}/api/tracks/{id}", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let resp = client.delete(&url).send().await.map_err(|e| e.to_string())?;
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err(parse_error(&text, status.as_u16()));
                }
                Ok(id)
            }
            .await;
            let _ = ev.send(NetEvent::TrackDeleted(result));
        });
    }

    fn spawn_usb_scan(&mut self, port: u16) {
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            if let Ok(snapshot) = tokio::task::spawn_blocking(move || usb::scan_usb(port)).await {
                let _ = ev.send(NetEvent::UsbStatus(snapshot));
            }
        });
    }

    fn spawn_usb_connect(&mut self, serial: String, port: u16) {
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let res = usb::connect_usb_device(&serial, port);
                let snap = usb::scan_usb(port);
                (res, snap)
            })
            .await;
            if let Ok((res, snap)) = outcome {
                let _ = ev.send(NetEvent::UsbStatus(snap));
                let _ = ev.send(NetEvent::UsbActionDone(res));
            }
        });
    }

    fn spawn_usb_disconnect(&mut self, serial: String, port: u16) {
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let res = usb::disconnect_usb_device(&serial, port);
                let snap = usb::scan_usb(port);
                (res, snap)
            })
            .await;
            if let Ok((res, snap)) = outcome {
                let _ = ev.send(NetEvent::UsbStatus(snap));
                let _ = ev.send(NetEvent::UsbActionDone(res));
            }
        });
    }

    fn spawn_usb_install(&mut self, serial: String, port: u16) {
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let res = usb::install_apk_usb(&serial);
                let snap = usb::scan_usb(port);
                (res, snap)
            })
            .await;
            if let Ok((res, snap)) = outcome {
                let _ = ev.send(NetEvent::UsbStatus(snap));
                let _ = ev.send(NetEvent::UsbActionDone(res));
            }
        });
    }

    fn spawn_refresh_library(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/library", self.base);
        let cfg_url = format!("{}/api/tracks/config", self.base);
        let cues_url = format!("{}/api/cues", self.base);
        let ev = self.ev.clone();
        let msg_tx = self.ws_msg_tx.clone();
        self.tasks.spawn(async move {
            if let Ok(library) = get_json::<LibraryResponse>(&client, &url).await {
                let _ = msg_tx.send(WsMsg::RefreshedTracks(library.tracks));
                let _ = ev.send(NetEvent::Scenes(library.scenes));
            }
            if let Ok(cfg) = get_json::<TrackConfig>(&client, &cfg_url).await {
                let _ = ev.send(NetEvent::TrackConfig(cfg));
            }
            if let Ok(v) = get_json::<Value>(&client, &cues_url).await {
                if let Some(cues) = v
                    .get("cues")
                    .and_then(|c| serde_json::from_value::<Vec<ScriptCue>>(c.clone()).ok())
                {
                    let _ = ev.send(NetEvent::Cues(cues));
                }
            }
        });
    }

    fn spawn_import(&mut self, name: String, source: ImportSource) {
        let client = self.client.clone();
        let base = self.base.clone();
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let bytes = match source {
                    ImportSource::Path(path) => tokio::fs::read(&path)
                        .await
                        .map_err(|err| format!("Could not read {}: {err}", path.display()))?,
                };
                let url = format!("{base}/api/import?name={}", percent_encode(&name));
                let response = client
                    .post(&url)
                    .header(reqwest::header::CONTENT_TYPE, "application/zip")
                    .body(bytes)
                    .send()
                    .await
                    .map_err(|err| err.to_string())?;
                let status = response.status();
                let text = response.text().await.map_err(|err| err.to_string())?;
                if !status.is_success() {
                    return Err(parse_error(&text, status.as_u16()));
                }
                serde_json::from_str::<ImportResponse>(&text)
                    .map_err(|err| format!("invalid import response: {err}"))
            }
            .await;
            let _ = ev.send(NetEvent::ImportDone { name, result });
        });
    }

    fn spawn_put_scenes(&mut self, scenes: Vec<Scene>) {
        let client = self.client.clone();
        let base = self.base.clone();
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let url = format!("{base}/api/scenes");
            let response = client
                .put(&url)
                .json(&json!({ "scenes": scenes }))
                .send()
                .await;
            let result = match response {
                Ok(response) => {
                    let status = response.status();
                    let text = response.text().await.unwrap_or_default();
                    if !status.is_success() {
                        Err(parse_error(&text, status.as_u16()))
                    } else {
                        serde_json::from_str::<Value>(&text)
                            .ok()
                            .and_then(|value| value.get("scenes").cloned())
                            .ok_or_else(|| "invalid scenes response".to_string())
                            .and_then(|value| {
                                serde_json::from_value::<Vec<Scene>>(value)
                                    .map_err(|err| err.to_string())
                            })
                    }
                }
                Err(err) => Err(err.to_string()),
            };
            match result {
                Ok(saved) => {
                    let _ = ev.send(NetEvent::Scenes(saved));
                }
                Err(err) => {
                    let _ = ev.send(NetEvent::Toast(format!("Could not save scenes: {err}")));
                    if let Ok(library) =
                        get_json::<LibraryResponse>(&client, &format!("{base}/api/library")).await
                    {
                        let _ = ev.send(NetEvent::Scenes(library.scenes));
                    }
                }
            }
        });
    }

    fn spawn_pairing(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/pairing", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = get_json::<PairingResponse>(&client, &url).await;
            let _ = ev.send(NetEvent::Pairing(result));
        });
    }

    fn spawn_reveal(&mut self) {
        let client = self.client.clone();
        let url = format!("{}/api/reveal", self.base);
        let ev = self.ev.clone();
        self.tasks.spawn(async move {
            let result = async {
                let response = client
                    .post(&url)
                    .send()
                    .await
                    .map_err(|err| err.to_string())?;
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                if status.is_success() {
                    Ok(())
                } else {
                    Err(parse_error(&text, status.as_u16()))
                }
            }
            .await;
            let _ = ev.send(NetEvent::RevealDone(result));
        });
    }

    fn handle_frame(&mut self, text: &str) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "library" => {
                let Some(payload) = message.get("payload") else {
                    return;
                };
                let Ok(tracks) = serde_json::from_value::<Vec<Track>>(payload.clone()) else {
                    return;
                };
                self.schedule_loads(&tracks);
                let _ = self.ev.send(NetEvent::Tracks(tracks));
            }
            "scenes" => {
                let Some(payload) = message.get("payload") else {
                    return;
                };
                if let Ok(scenes) = serde_json::from_value::<Vec<Scene>>(payload.clone()) {
                    let _ = self.ev.send(NetEvent::Scenes(scenes));
                }
            }
            "cues" => {
                let Some(payload) = message.get("payload") else {
                    return;
                };
                if let Ok(cues) = serde_json::from_value::<Vec<ScriptCue>>(payload.clone()) {
                    let _ = self.ev.send(NetEvent::Cues(cues));
                }
            }
            "trackConfig" => {
                let Some(payload) = message.get("payload") else {
                    return;
                };
                if let Ok(cfg) = serde_json::from_value::<TrackConfig>(payload.clone()) {
                    let _ = self.ev.send(NetEvent::TrackConfig(cfg));
                }
            }
            "clients" => {
                let mixers = message.get("mixers").and_then(Value::as_u64).unwrap_or(0) as usize;
                let desktops = message
                    .get("desktops")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                let _ = self.ev.send(NetEvent::Clients { mixers, desktops });
            }
            "command" => {
                if let Some(payload) = message.get("payload") {
                    if let Some(command) = parse_command(payload) {
                        let _ = self.ev.send(NetEvent::Command(command));
                    }
                }
            }
            _ => {}
        }
    }

    fn schedule_loads(&mut self, tracks: &[Track]) {
        for track in tracks {
            if self.requested.get(&track.id) == Some(&track.modified) {
                continue;
            }
            self.requested.insert(track.id.clone(), track.modified);
            let client = self.client.clone();
            let url = format!("{}{}", self.base, track.url);
            let ev = self.ev.clone();
            let sem = self.sem.clone();
            let track_id = track.id.clone();
            let modified = track.modified;
            self.tasks.spawn(async move {
                let result = async {
                    let permit = sem
                        .acquire_owned()
                        .await
                        .map_err(|_| "loader stopped".to_string())?;
                    let response = client
                        .get(&url)
                        .send()
                        .await
                        .map_err(|err| err.to_string())?;
                    let status = response.status();
                    if !status.is_success() {
                        return Err(format!("audio request failed (HTTP {})", status.as_u16()));
                    }
                    let bytes = response.bytes().await.map_err(|err| err.to_string())?;
                    drop(permit);
                    let decoded = tokio::task::spawn_blocking(move || decode_audio(bytes))
                        .await
                        .map_err(|err| err.to_string())?;
                    decoded.map(Arc::new)
                }
                .await;
                let _ = ev.send(NetEvent::Decoded {
                    track_id,
                    modified,
                    result,
                });
            });
        }
    }
}

async fn ws_loop(
    ws_url: String,
    mut state_rx: mpsc::UnboundedReceiver<String>,
    msg_tx: mpsc::UnboundedSender<WsMsg>,
) {
    let mut latest_state: Option<String> = None;
    let mut backoff_ms: u64 = 800;
    loop {
        let connect = connect_async(&ws_url).await;
        let ws = match connect {
            Ok((ws, _response)) => ws,
            Err(_) => {
                let _ = msg_tx.send(WsMsg::Disconnected);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                    state = state_rx.recv() => {
                        match state {
                            Some(text) => latest_state = Some(text),
                            None => return,
                        }
                    }
                }
                backoff_ms = (backoff_ms + 400).min(5000);
                continue;
            }
        };
        backoff_ms = 800;
        let (mut sink, mut stream) = ws.split();
        let _ = msg_tx.send(WsMsg::Connected);
        if let Some(text) = &latest_state {
            if sink.send(Message::Text(text.clone().into())).await.is_err() {
                let _ = msg_tx.send(WsMsg::Disconnected);
                continue;
            }
        }
        loop {
            tokio::select! {
                incoming = stream.next() => {
                    match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let _ = msg_tx.send(WsMsg::Frame(text.to_string()));
                        }
                        Some(Ok(Message::Binary(bytes))) => {
                            if let Ok(text) = std::str::from_utf8(&bytes) {
                                let _ = msg_tx.send(WsMsg::Frame(text.to_string()));
                            }
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Ok(Message::Frame(_))) => {}
                        Some(Err(_)) => break,
                    }
                }
                state = state_rx.recv() => {
                    match state {
                        Some(text) => {
                            latest_state = Some(text.clone());
                            if sink.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                        None => return,
                    }
                }
            }
        }
        let _ = msg_tx.send(WsMsg::Disconnected);
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
            state = state_rx.recv() => {
                match state {
                    Some(text) => latest_state = Some(text),
                    None => return,
                }
            }
        }
    }
}

async fn download_with_progress(
    client: &Client,
    url: &str,
    dest: &PathBuf,
    stage: &str,
    ev: &Sender<NetEvent>,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;

    let mut resp = client
        .get(url)
        .header(
            reqwest::header::USER_AGENT,
            format!("Soundy-Desktop/{}", env!("CARGO_PKG_VERSION")),
        )
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Download returned HTTP {status}"));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Could not write {}: {e}", dest.display()))?;
    let mut downloaded: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("Stream error: {e}"))? {
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Write error: {e}"))?;
        downloaded += chunk.len() as u64;
        let _ = ev.send(NetEvent::UpdateProgress {
            stage: stage.to_string(),
            downloaded,
            total,
        });
    }
    file.flush()
        .await
        .map_err(|e| format!("Flush error: {e}"))?;
    Ok(())
}

async fn get_json<T: DeserializeOwned>(client: &Client, url: &str) -> Result<T, String> {
    let response = client.get(url).send().await.map_err(|err| err.to_string())?;
    let status = response.status();
    let text = response.text().await.map_err(|err| err.to_string())?;
    if !status.is_success() {
        return Err(parse_error(&text, status.as_u16()));
    }
    serde_json::from_str::<T>(&text).map_err(|err| format!("invalid JSON response: {err}"))
}

fn parse_error(text: &str, status: u16) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("HTTP {status}"))
}

pub fn normalize_base(url: &str) -> String {
    let mut out = url.trim().to_string();
    if out.is_empty() {
        out = "http://127.0.0.1:4400".to_string();
    }
    if !out.contains("://") {
        out = format!("http://{out}");
    }
    while out.ends_with('/') {
        out.pop();
    }
    out
}

pub fn ws_url_for(base: &str) -> String {
    let base = normalize_base(base);
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if base.starts_with("wss://") || base.starts_with("ws://") {
        base.clone()
    } else {
        format!("ws://{base}")
    };
    format!("{ws}/ws?role=desktop")
}

/// RFC 3986 percent-encoding for query values.
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_and_ws_urls() {
        assert_eq!(normalize_base("127.0.0.1:4400/"), "http://127.0.0.1:4400");
        assert_eq!(
            normalize_base(" http://192.168.1.5:4499/ "),
            "http://192.168.1.5:4499"
        );
        assert_eq!(
            ws_url_for("http://127.0.0.1:4400"),
            "ws://127.0.0.1:4400/ws?role=desktop"
        );
        assert_eq!(
            ws_url_for("https://soundy.lan/"),
            "wss://soundy.lan/ws?role=desktop"
        );
    }

    #[test]
    fn percent_encodes_query_names() {
        assert_eq!(percent_encode("Scene Pack.zip"), "Scene%20Pack.zip");
        assert_eq!(percent_encode("a&b=c?d"), "a%26b%3Dc%3Fd");
        assert_eq!(percent_encode("Caf\u{e9}.zip"), "Caf%C3%A9.zip");
    }
}
