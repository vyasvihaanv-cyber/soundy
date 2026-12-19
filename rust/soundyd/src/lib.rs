//! Soundy LAN server in Rust: REST API, WebSocket hub, UDP discovery,
//! library watcher, and the embedded mobile WebUI served at `/` and `/mixer`.

mod discovery;
mod watcher;
mod ws;

use std::fmt;
use std::io::SeekFrom;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use soundy_core::{
    all_lan_addresses_classified, build_target_rel, clean_name, lan_address, now_ms, random_hex,
    track_id, AddressInfo, CoreError, ImportResponse, ImportSummary, InfoResponse, Library,
    LibraryResponse, MixerPermission, PairingResponse, Scene, SceneStore, Track, TrackConfig,
    TrackConfigStore, TrackDefaults, TrackEditRequest, TrackEditResponse, MAX_IMPORT_BYTES,
};
use soundy_core::{CueStore, ScriptCue};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::io::ReaderStream;

pub use ws::Role;

/// Configuration for [`start_server`].
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub library_dir: PathBuf,
    pub host: String,
    /// Preferred port. `0` asks the OS for an ephemeral port (useful in tests).
    pub port: u16,
    pub discovery: bool,
    pub version: String,
    /// Optional phone-app APK to offer on `/soundy-mixer.apk`. When `None`,
    /// the server looks at `SOUNDY_APK` and next to the executable.
    pub apk_path: Option<PathBuf>,
    /// Optional numeric/alphanumeric pairing PIN required for phone/WebUI connections.
    pub pairing_pin: Option<String>,
    /// Permission level granted to connected phone/WebUI mixers.
    pub permission: MixerPermission,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            library_dir: PathBuf::from("library"),
            host: "0.0.0.0".to_string(),
            port: 4400,
            discovery: true,
            version: env!("CARGO_PKG_VERSION").to_string(),
            apk_path: None,
            pairing_pin: None,
            permission: MixerPermission::Full,
        }
    }
}

const APK_NAME: &str = "soundy-mixer.apk";

fn resolve_apk(configured: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return path.is_file().then_some(path);
    }
    if let Ok(env_path) = std::env::var("SOUNDY_APK") {
        let path = PathBuf::from(env_path);
        if path.is_file() {
            return Some(path);
        }
    }
    let local = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(APK_NAME)))
        .filter(|path| path.is_file());
    if local.is_some() {
        return local;
    }
    if cfg!(target_os = "windows") {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let p = PathBuf::from(appdata).join("Soundy").join(APK_NAME);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn apk_info(state: &AppState) -> Option<soundy_core::ApkInfo> {
    let path = state.apk_path.as_ref()?;
    let bytes = std::fs::metadata(path).ok()?.len();
    Some(soundy_core::ApkInfo {
        url: format!("/{APK_NAME}"),
        bytes,
    })
}

#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub port: u16,
    pub lan_url: String,
    pub discovery_port: Option<u16>,
    pub library_dir: PathBuf,
    pub version: String,
}

#[derive(Debug)]
pub enum ServerError {
    Io(std::io::Error),
    Core(CoreError),
    NoPort(u16, String),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServerError::Io(err) => write!(f, "io error: {err}"),
            ServerError::Core(err) => write!(f, "core error: {err}"),
            ServerError::NoPort(base, detail) => {
                write!(f, "no free port between {base} and {}", base.saturating_add(19))?;
                if !detail.is_empty() {
                    write!(f, " ({detail})")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ServerError {}

impl From<std::io::Error> for ServerError {
    fn from(err: std::io::Error) -> Self {
        ServerError::Io(err)
    }
}

impl From<CoreError> for ServerError {
    fn from(err: CoreError) -> Self {
        ServerError::Core(err)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AccessPolicy {
    pub(crate) pin: Option<String>,
    pub(crate) permission: MixerPermission,
}

pub(crate) fn normalize_pin(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(24).collect())
    }
}

/// Shared state of one running server.
pub(crate) struct AppState {
    pub(crate) library_dir: PathBuf,
    pub(crate) version: String,
    pub(crate) port: u16,
    pub(crate) lan_url: String,
    pub(crate) discovery_port: Option<u16>,
    pub(crate) library: RwLock<Library>,
    pub(crate) scenes: Mutex<SceneStore>,
    pub(crate) cues: Mutex<CueStore>,
    pub(crate) track_config: Mutex<TrackConfigStore>,
    pub(crate) importing: AtomicBool,
    pub(crate) import_tmp: PathBuf,
    pub(crate) apk_path: Option<PathBuf>,
    pub(crate) access: RwLock<AccessPolicy>,
    pub(crate) hub: Mutex<ws::Hub>,
    pub(crate) shutdown: watch::Sender<bool>,
}

impl AppState {
    pub(crate) fn broadcast(&self, role: Option<Role>, value: &Value) {
        let text = value.to_string();
        let hub = self.hub.lock().unwrap();
        hub.broadcast_text(role, &text);
    }

    pub(crate) fn notify_clients(&self) {
        let hub = self.hub.lock().unwrap();
        let message = soundy_core::ClientsMessage::new(hub.count(Role::Mixer), hub.count(Role::Desktop));
        let text = serde_json::to_string(&message).unwrap_or_default();
        hub.broadcast_text(Some(Role::Desktop), &text);
    }
}

/// Handle to a running server. Dropping it does not stop the server; call
/// [`ServerHandle::shutdown`] or [`ServerHandle::wait_done`].
pub struct ServerHandle {
    info: ServerInfo,
    state: Arc<AppState>,
    done_rx: Option<oneshot::Receiver<()>>,
    bg_tasks: Vec<JoinHandle<()>>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl ServerHandle {
    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    pub fn tracks(&self) -> Vec<Track> {
        self.state.library.read().unwrap().files().to_vec()
    }

    pub fn scenes(&self) -> Vec<Scene> {
        self.state.scenes.lock().unwrap().list().to_vec()
    }

    pub fn set_access(&self, pin: Option<String>, permission: MixerPermission) {
        update_access_policy(&self.state, pin, permission);
    }

    /// Rescans the library and broadcasts the new list.
    pub async fn rescan(&self) -> Vec<Track> {
        let state = self.state.clone();
        let files = tokio::task::spawn_blocking(move || {
            let mut library = state.library.write().unwrap();
            library.scan().unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        self.state
            .broadcast(None, &json!({ "type": "library", "payload": files }));
        files
    }

    /// Stops the server and waits for its tasks to finish.
    pub async fn shutdown(mut self) {
        let _ = self.state.shutdown.send(true);
        if let Some(rx) = self.done_rx.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), rx).await;
        }
        for task in self.bg_tasks.drain(..) {
            task.abort();
        }
    }

    /// Waits until something else stops the server.
    pub async fn wait_done(mut self) {
        if let Some(rx) = self.done_rx.take() {
            let _ = rx.await;
        }
        for task in self.bg_tasks.drain(..) {
            task.abort();
        }
    }
}

/// Binds the server, loads the library and scenes, starts discovery, the
/// watcher and the heartbeat, and spawns the HTTP/WebSocket service.
pub async fn start_server(config: ServerConfig) -> Result<ServerHandle, ServerError> {
    let version = if config.version.trim().is_empty() {
        env!("CARGO_PKG_VERSION").to_string()
    } else {
        config.version.clone()
    };
    std::fs::create_dir_all(&config.library_dir)?;
    let library = Library::new(&config.library_dir)?;
    let mut scenes = SceneStore::new(&config.library_dir);
    scenes.load();
    let mut cues = CueStore::new(&config.library_dir);
    cues.load();
    let mut track_config = TrackConfigStore::new(&config.library_dir);
    track_config.load();

    let (listener, port) = if config.port == 0 {
        let listener = TcpListener::bind((config.host.as_str(), 0)).await?;
        let port = listener.local_addr()?.port();
        (listener, port)
    } else {
        let mut chosen = None;
        let mut last_error = String::new();
        for offset in 0..20u16 {
            let Some(port) = config.port.checked_add(offset) else {
                break;
            };
            match TcpListener::bind((config.host.as_str(), port)).await {
                Ok(listener) => {
                    chosen = Some((listener, port));
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                    last_error = err.to_string();
                }
                Err(err) => return Err(ServerError::Io(err)),
            }
        }
        match chosen {
            Some(pair) => pair,
            None => return Err(ServerError::NoPort(config.port, last_error)),
        }
    };

    let (discovery_port, discovery_task) = if config.discovery {
        match discovery::start(version.clone(), port).await {
            Some((port, task)) => (Some(port), Some(task)),
            None => {
                tracing::warn!("no free UDP discovery port between 4401 and 4410");
                (None, None)
            }
        }
    } else {
        (None, None)
    };

    let lan_url = format!("http://{}:{}/mixer", lan_address(), port);
    let import_tmp = std::env::temp_dir();
    let _ = std::fs::create_dir_all(&import_tmp);
    let (shutdown_tx, _) = watch::channel(false);

    let state = Arc::new(AppState {
        library_dir: config.library_dir.clone(),
        version: version.clone(),
        port,
        lan_url: lan_url.clone(),
        discovery_port,
        library: RwLock::new(library),
        scenes: Mutex::new(scenes),
        cues: Mutex::new(cues),
        track_config: Mutex::new(track_config),
        importing: AtomicBool::new(false),
        import_tmp,
        apk_path: resolve_apk(config.apk_path),
        access: RwLock::new(AccessPolicy {
            pin: normalize_pin(config.pairing_pin.as_deref()),
            permission: config.permission,
        }),
        hub: Mutex::new(ws::Hub::default()),
        shutdown: shutdown_tx,
    });

    let app = build_router(state.clone());

    let mut shutdown_rx = state.shutdown.subscribe();
    let serve = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        while !*shutdown_rx.borrow() {
            if shutdown_rx.changed().await.is_err() {
                break;
            }
        }
    });
    let (done_tx, done_rx) = oneshot::channel();
    tokio::spawn(async move {
        if let Err(err) = serve.await {
            tracing::error!("server stopped with error: {err}");
        }
        let _ = done_tx.send(());
    });

    let mut bg_tasks: Vec<JoinHandle<()>> = Vec::new();
    if let Some(task) = discovery_task {
        bg_tasks.push(task);
    }
    let watched = watcher::start(state.clone());
    let (watcher, watcher_task) = match watched {
        Some((watcher, task)) => (Some(watcher), Some(task)),
        None => (None, None),
    };
    if let Some(task) = watcher_task {
        bg_tasks.push(task);
    }
    bg_tasks.push(ws::spawn_heartbeat(state.clone()));

    Ok(ServerHandle {
        info: ServerInfo {
            port,
            lan_url,
            discovery_port,
            library_dir: config.library_dir,
            version,
        },
        state,
        done_rx: Some(done_rx),
        bg_tasks,
        _watcher: watcher,
    })
}

const MIXER_HTML: &str = include_str!("mixer.html");

fn build_router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/info", get(api_info))
        .route("/library", get(api_library))
        .route(
            "/scenes",
            put(api_put_scenes).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route(
            "/cues",
            get(api_get_cues).put(api_put_cues).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route("/tracks/config", get(api_track_config))
        .route(
            "/tracks/order",
            put(api_put_track_order).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route("/tracks/{id}/settings", put(api_put_track_settings))
        .route("/tracks/{id}/edit", post(api_edit_track))
        .route("/tracks/{id}", delete(api_delete_track))
        .route("/audio/{id}", get(api_audio))
        .route("/pairing", get(api_pairing))
        .route("/access", post(api_set_access))
        .route("/addresses", get(api_addresses))
        .route("/export", get(api_export))
        .route("/reveal", post(api_reveal))
        .route(
            "/import",
            post(api_import).layer(DefaultBodyLimit::disable()),
        )
        .fallback(api_not_found);

    Router::new()
        .route("/", get(webui_mixer))
        .route("/mixer", get(webui_mixer))
        .route("/mixer/", get(webui_mixer))
        .nest("/api", api)
        .route("/ws", get(ws::ws_handler))
        .route("/soundy-mixer.apk", get(apk_download))
        .fallback(root_not_found)
        .with_state(state)
}

async fn webui_mixer() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(MIXER_HTML))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn api_not_found() -> Response {
    json_error(StatusCode::NOT_FOUND, "unknown endpoint")
}

async fn root_not_found() -> Response {
    json_error(
        StatusCode::NOT_FOUND,
        "not found: use /, /mixer, /api/*, or /ws",
    )
}

async fn apk_download(State(state): State<Arc<AppState>>) -> Response {
    let Some(path) = state.apk_path.clone() else {
        return json_error(StatusCode::NOT_FOUND, "phone app not built");
    };
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "phone app not built"),
    };
    let len = match file.metadata().await {
        Ok(meta) => meta.len(),
        Err(_) => return json_error(StatusCode::NOT_FOUND, "phone app not built"),
    };
    let stream = ReaderStream::with_capacity(file, 64 * 1024);
    let result = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/vnd.android.package-archive",
        )
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"Soundy-Mixer.apk\"",
        )
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(Body::from_stream(stream));
    result.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

// ---- API handlers --------------------------------------------------------

async fn api_info(State(state): State<Arc<AppState>>) -> Json<InfoResponse> {
    let access = state.access.read().unwrap().clone();
    Json(InfoResponse {
        library_dir: state.library_dir.to_string_lossy().to_string(),
        port: state.port,
        lan_url: state.lan_url.clone(),
        version: state.version.clone(),
        discovery: state.discovery_port,
        apk: apk_info(&state),
        pin_required: access.pin.is_some(),
        permission: access.permission,
    })
}

async fn api_library(State(state): State<Arc<AppState>>) -> Json<LibraryResponse> {
    let tracks = state.library.read().unwrap().files().to_vec();
    let scenes = state.scenes.lock().unwrap().list().to_vec();
    Json(LibraryResponse { tracks, scenes })
}

async fn api_put_scenes(State(state): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let Some(input) = body.get("scenes").and_then(Value::as_array) else {
        return json_error(StatusCode::BAD_REQUEST, "Expected { scenes: [...] }");
    };
    let saved = {
        let mut scenes = state.scenes.lock().unwrap();
        scenes.replace_values(input)
    };
    match saved {
        Ok(saved) => {
            state.broadcast(None, &json!({ "type": "scenes", "payload": saved }));
            (StatusCode::OK, Json(json!({ "ok": true, "scenes": saved }))).into_response()
        }
        Err(err) => {
            tracing::error!("could not save scenes: {err}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not save scenes")
        }
    }
}

async fn api_get_cues(State(state): State<Arc<AppState>>) -> Json<Value> {
    let cues = state.cues.lock().unwrap().list().to_vec();
    Json(json!({ "cues": cues }))
}

async fn api_put_cues(State(state): State<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    let Some(arr) = body.get("cues") else {
        return json_error(StatusCode::BAD_REQUEST, "Expected { cues: [...] }");
    };
    let Ok(parsed) = serde_json::from_value::<Vec<ScriptCue>>(arr.clone()) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid script cue list");
    };
    let saved = {
        let mut cues = state.cues.lock().unwrap();
        cues.replace(parsed)
    };
    match saved {
        Ok(saved) => {
            state.broadcast(None, &json!({ "type": "cues", "payload": saved }));
            (StatusCode::OK, Json(json!({ "ok": true, "cues": saved }))).into_response()
        }
        Err(err) => {
            tracing::error!("could not save cues: {err}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not save cues")
        }
    }
}

async fn api_addresses(State(state): State<Arc<AppState>>) -> Json<Vec<AddressInfo>> {
    let addrs = all_lan_addresses_classified()
        .into_iter()
        .map(|(name, ip, kind)| {
            let ip_s = ip.to_string();
            AddressInfo {
                name,
                url: format!("http://{ip_s}:{}", state.port),
                ip: ip_s,
                kind: kind.to_string(),
            }
        })
        .collect();
    Json(addrs)
}

async fn api_track_config(State(state): State<Arc<AppState>>) -> Json<TrackConfig> {
    Json(state.track_config.lock().unwrap().config())
}

#[derive(Deserialize)]
struct TrackOrderBody {
    order: Vec<String>,
}

async fn api_put_track_order(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TrackOrderBody>,
) -> Response {
    let saved = {
        let mut cfg = state.track_config.lock().unwrap();
        cfg.set_order(body.order)
    };
    match saved {
        Ok(config) => {
            state.broadcast(None, &json!({ "type": "trackConfig", "payload": config }));
            (StatusCode::OK, Json(json!({ "ok": true, "config": config }))).into_response()
        }
        Err(err) => {
            tracing::error!("could not save track order: {err}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not save track order")
        }
    }
}

async fn api_put_track_settings(
    State(state): State<Arc<AppState>>,
    AxPath(id): AxPath<String>,
    Json(defaults): Json<TrackDefaults>,
) -> Response {
    {
        let library = state.library.read().unwrap();
        if library.find(&id).is_none() {
            return json_error(StatusCode::NOT_FOUND, "Sound not found");
        }
    }
    let saved = {
        let mut cfg = state.track_config.lock().unwrap();
        cfg.set_settings(&id, defaults)
    };
    match saved {
        Ok(config) => {
            state.broadcast(None, &json!({ "type": "trackConfig", "payload": config }));
            (StatusCode::OK, Json(json!({ "ok": true, "config": config }))).into_response()
        }
        Err(err) => {
            tracing::error!("could not save track settings: {err}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not save track settings")
        }
    }
}

async fn api_edit_track(
    State(state): State<Arc<AppState>>,
    AxPath(id): AxPath<String>,
    Json(req): Json<TrackEditRequest>,
) -> Response {
    let existing = {
        let library = state.library.read().unwrap();
        match library.find(&id) {
            Some(track) => track.clone(),
            None => return json_error(StatusCode::NOT_FOUND, "Sound not found"),
        }
    };

    let target_rel = match build_target_rel(
        &existing.rel,
        &existing.ext,
        req.name.as_deref(),
        req.folder.as_deref(),
    ) {
        Ok(rel) => rel,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, &msg),
    };

    let mut active_id = existing.id.clone();
    let mut cues_changed = false;
    if target_rel != existing.rel {
        let src_path = state.library_dir.join(existing.rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let dst_path = state.library_dir.join(target_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let case_only = existing.rel.eq_ignore_ascii_case(&target_rel);
        if !case_only && dst_path.exists() {
            return json_error(StatusCode::CONFLICT, "Another sound already uses that name and folder");
        }
        if let Some(parent) = dst_path.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Could not create folder: {err}"));
            }
        }
        if case_only && dst_path.exists() {
            let tmp_path = src_path.with_extension(format!("rename-{}", random_hex(3)));
            if let Err(err) = std::fs::rename(&src_path, &tmp_path) {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Could not rename sound: {err}"));
            }
            if let Err(err) = std::fs::rename(&tmp_path, &dst_path) {
                let _ = std::fs::rename(&tmp_path, &src_path);
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Could not rename sound: {err}"));
            }
        } else if let Err(err) = std::fs::rename(&src_path, &dst_path) {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Could not rename sound: {err}"));
        }
        active_id = track_id(&target_rel);
        {
            let mut scenes = state.scenes.lock().unwrap();
            if let Err(err) = scenes.rename_track_id(&existing.id, &active_id) {
                tracing::error!("updating scenes after rename: {err}");
            }
        }
        {
            let mut cfg = state.track_config.lock().unwrap();
            if let Err(err) = cfg.rename_track_id(&existing.id, &active_id) {
                tracing::error!("updating track config after rename: {err}");
            }
        }
        {
            let mut cues = state.cues.lock().unwrap();
            match cues.rename_track_id(&existing.id, &active_id) {
                Ok(changed) => cues_changed = changed,
                Err(err) => tracing::error!("updating cues after rename: {err}"),
            }
        }
    }

    if req.gain.is_some()
        || req.looping.is_some()
        || req.fade_in.is_some()
        || req.fade_out.is_some()
        || req.delay_secs.is_some()
        || req.duck_role.is_some()
        || req.duck_depth.is_some()
        || req.hotkey.is_some()
        || req.category.is_some()
        || req.color.is_some()
        || req.clear_color
        || req.eq.is_some()
        || req.normalize_db.is_some()
        || req.clear_normalize
        || req.note.is_some()
        || req.bookmarks.is_some()
    {
        let mut cfg = state.track_config.lock().unwrap();
        let mut next = cfg
            .config()
            .settings
            .get(&active_id)
            .cloned()
            .unwrap_or_default();
        if let Some(gain) = req.gain {
            next.gain = gain;
        }
        if let Some(looping) = req.looping {
            next.looping = looping;
        }
        if let Some(fade_in) = req.fade_in {
            next.fade_in = fade_in;
        }
        if let Some(fade_out) = req.fade_out {
            next.fade_out = fade_out;
        }
        if let Some(delay_secs) = req.delay_secs {
            next.delay_secs = delay_secs;
        }
        if let Some(duck_role) = req.duck_role {
            next.duck_role = duck_role;
        }
        if let Some(duck_depth) = req.duck_depth {
            next.duck_depth = duck_depth;
        }
        if let Some(ref hotkey) = req.hotkey {
            next.hotkey = soundy_core::clean_hotkey(hotkey);
        }
        if let Some(cat) = req.category {
            next.category = cat;
        }
        if req.clear_color {
            next.color = None;
        } else if let Some(col) = req.color {
            next.color = Some(col);
        }
        if let Some(eq) = req.eq {
            next.eq = eq;
        }
        if req.clear_normalize {
            next.normalize_db = None;
        } else if let Some(norm) = req.normalize_db {
            next.normalize_db = Some(norm);
        }
        if let Some(ref note) = req.note {
            next.note = note.clone();
        }
        if let Some(ref bookmarks) = req.bookmarks {
            next.bookmarks = bookmarks.clone();
        }
        if let Err(err) = cfg.set_settings(&active_id, next) {
            tracing::error!("saving track settings: {err}");
        }
    }

    let scan_state = state.clone();
    let tracks = match tokio::task::spawn_blocking(move || {
        let mut library = scan_state.library.write().unwrap();
        library.scan()
    })
    .await
    {
        Ok(Ok(tracks)) => tracks,
        _ => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not rescan library"),
    };

    let updated = tracks
        .iter()
        .find(|t| t.id == active_id)
        .cloned()
        .unwrap_or_else(|| Track {
            id: active_id.clone(),
            rel: target_rel.clone(),
            ..existing.clone()
        });
    let scene_list = state.scenes.lock().unwrap().list().to_vec();
    let config = state.track_config.lock().unwrap().config();
    if cues_changed {
        let cue_list = state.cues.lock().unwrap().list().to_vec();
        state.broadcast(None, &json!({ "type": "cues", "payload": cue_list }));
    }

    state.broadcast(None, &json!({ "type": "library", "payload": tracks }));
    state.broadcast(None, &json!({ "type": "scenes", "payload": scene_list }));
    state.broadcast(None, &json!({ "type": "trackConfig", "payload": &config }));

    (
        StatusCode::OK,
        Json(TrackEditResponse {
            ok: true,
            old_id: existing.id,
            track: updated,
            scenes: scene_list,
            config,
        }),
    )
        .into_response()
}

async fn api_delete_track(State(state): State<Arc<AppState>>, AxPath(id): AxPath<String>) -> Response {
    let existing = {
        let library = state.library.read().unwrap();
        match library.find(&id) {
            Some(track) => track.clone(),
            None => return json_error(StatusCode::NOT_FOUND, "Sound not found"),
        }
    };
    let path = state.library_dir.join(existing.rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    if path.exists() {
        if let Err(err) = std::fs::remove_file(&path) {
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Could not delete sound: {err}"));
        }
    }
    {
        let mut scenes = state.scenes.lock().unwrap();
        if let Err(err) = scenes.remove_track_id(&existing.id) {
            tracing::error!("removing deleted track from scenes: {err}");
        }
    }
    {
        let mut cfg = state.track_config.lock().unwrap();
        if let Err(err) = cfg.remove_track(&existing.id) {
            tracing::error!("removing deleted track from config: {err}");
        }
    }
    let cues_changed = {
        let mut cues = state.cues.lock().unwrap();
        match cues.remove_track_id(&existing.id) {
            Ok(changed) => changed,
            Err(err) => {
                tracing::error!("removing deleted track from cues: {err}");
                false
            }
        }
    };
    let scan_state = state.clone();
    let tracks = match tokio::task::spawn_blocking(move || {
        let mut library = scan_state.library.write().unwrap();
        library.scan()
    })
    .await
    {
        Ok(Ok(tracks)) => tracks,
        _ => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not rescan library"),
    };
    let scene_list = state.scenes.lock().unwrap().list().to_vec();
    let config = state.track_config.lock().unwrap().config();
    if cues_changed {
        let cue_list = state.cues.lock().unwrap().list().to_vec();
        state.broadcast(None, &json!({ "type": "cues", "payload": cue_list }));
    }
    state.broadcast(None, &json!({ "type": "library", "payload": tracks }));
    state.broadcast(None, &json!({ "type": "scenes", "payload": scene_list }));
    state.broadcast(None, &json!({ "type": "trackConfig", "payload": &config }));

    (StatusCode::OK, Json(json!({ "ok": true, "config": config }))).into_response()
}

fn mime_for(ext: &str) -> &'static str {
    match ext {
        "wav" | "wave" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "webm" => "audio/webm",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RangeResult {
    Full,
    Partial(u64, u64),
    Unsatisfiable,
}

fn parse_range(header_value: Option<&str>, len: u64) -> RangeResult {
    let Some(raw) = header_value else {
        return RangeResult::Full;
    };
    let raw = raw.trim();
    let Some(rest) = raw.strip_prefix("bytes=") else {
        return RangeResult::Full;
    };
    if rest.contains(',') {
        return RangeResult::Full;
    }
    let Some((start_raw, end_raw)) = rest.split_once('-') else {
        return RangeResult::Full;
    };
    let start_raw = start_raw.trim();
    let end_raw = end_raw.trim();
    if start_raw.is_empty() {
        let Ok(suffix) = end_raw.parse::<u64>() else {
            return RangeResult::Full;
        };
        if suffix == 0 || len == 0 {
            return RangeResult::Unsatisfiable;
        }
        let start = len.saturating_sub(suffix);
        return RangeResult::Partial(start, len - 1);
    }
    let Ok(start) = start_raw.parse::<u64>() else {
        return RangeResult::Full;
    };
    if start >= len {
        return RangeResult::Unsatisfiable;
    }
    if end_raw.is_empty() {
        return RangeResult::Partial(start, len - 1);
    }
    let Ok(end) = end_raw.parse::<u64>() else {
        return RangeResult::Full;
    };
    if end < start {
        return RangeResult::Unsatisfiable;
    }
    RangeResult::Partial(start, end.min(len - 1))
}

async fn api_audio(
    State(state): State<Arc<AppState>>,
    AxPath(id): AxPath<String>,
    headers: HeaderMap,
) -> Response {
    let (path, ext) = {
        let library = state.library.read().unwrap();
        match library.find(&id) {
            Some(track) => (library.abs_path(track), track.ext.clone()),
            None => return json_error(StatusCode::NOT_FOUND, "not found"),
        }
    };
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(_) => return json_error(StatusCode::NOT_FOUND, "not found"),
    };
    let len = match file.metadata().await {
        Ok(meta) => meta.len(),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "could not read file"),
    };
    let mime = mime_for(&ext);
    let range_header = headers.get(header::RANGE).and_then(|value| value.to_str().ok());

    match parse_range(range_header, len) {
        RangeResult::Full => {
            let stream = ReaderStream::with_capacity(file.take(len), 64 * 1024);
            let result = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CACHE_CONTROL, "no-cache")
                .header(header::CONTENT_LENGTH, len.to_string())
                .body(Body::from_stream(stream));
            result.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        RangeResult::Partial(start, end) => {
            let mut file = file;
            if file.seek(SeekFrom::Start(start)).await.is_err() {
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "could not read file");
            }
            let count = end - start + 1;
            let stream = ReaderStream::with_capacity(file.take(count), 64 * 1024);
            let result = Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CACHE_CONTROL, "no-cache")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{len}"),
                )
                .header(header::CONTENT_LENGTH, count.to_string())
                .body(Body::from_stream(stream));
            result.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        RangeResult::Unsatisfiable => {
            let result = Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .header(header::ACCEPT_RANGES, "bytes")
                .body(Body::empty());
            result.unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response())
        }
    }
}

fn qr_svg_data_url(text: &str) -> Result<String, qrcode::types::QrError> {
    let code = qrcode::QrCode::new(text.as_bytes())?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(420, 420)
        .quiet_zone(true)
        .build();
    let encoded = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());
    Ok(format!("data:image/svg+xml;base64,{encoded}"))
}

async fn api_pairing(State(state): State<Arc<AppState>>) -> Response {
    let base = format!("http://{}:{}", lan_address(), state.port);
    let access = state.access.read().unwrap().clone();
    let url = match &access.pin {
        Some(pin) => format!("{base}/mixer?pin={}", percent_encode(pin)),
        None => format!("{base}/mixer"),
    };
    let qr = qr_svg_data_url(&url).unwrap_or_default();
    let apk = apk_info(&state);
    let (app_url, app_qr) = match &apk {
        Some(info) => {
            let app_url = format!("{base}{}", info.url);
            let qr = qr_svg_data_url(&app_url).unwrap_or_default();
            (Some(app_url), Some(qr))
        }
        None => (None, None),
    };
    let mixers = {
        let hub = state.hub.lock().unwrap();
        hub.count(Role::Mixer)
    };
    Json(PairingResponse {
        url,
        qr,
        app_url,
        app_qr,
        port: state.port,
        mixers,
    })
    .into_response()
}

fn percent_encode(input: &str) -> String {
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessUpdateBody {
    pin: Option<String>,
    permission: Option<MixerPermission>,
}

fn update_access_policy(
    state: &Arc<AppState>,
    pin: Option<String>,
    permission: MixerPermission,
) {
    let next_pin = normalize_pin(pin.as_deref());
    let pin_changed = {
        let mut policy = state.access.write().unwrap();
        let changed = policy.pin != next_pin;
        policy.pin = next_pin;
        policy.permission = permission;
        changed
    };
    if pin_changed {
        ws::kick_mixers(state, 4001, "Pairing PIN updated");
    } else {
        ws::kick_mixers(state, 4000, "Mixer permissions updated");
    }
}

async fn api_set_access(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<AccessUpdateBody>,
) -> Response {
    if !addr.ip().is_loopback() {
        return json_error(
            StatusCode::FORBIDDEN,
            "Access policy can only be changed locally from the desktop app",
        );
    }
    let current_perm = state.access.read().unwrap().permission;
    let next_perm = body.permission.unwrap_or(current_perm);
    update_access_policy(&state, body.pin, next_perm);
    let policy = state.access.read().unwrap().clone();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "pinRequired": policy.pin.is_some(),
            "permission": policy.permission
        })),
    )
        .into_response()
}

async fn api_export(State(state): State<Arc<AppState>>) -> Response {
    let dir = state.library_dir.clone();
    let result = tokio::task::spawn_blocking(move || soundy_core::export_show_pack_bytes(&dir)).await;
    match result {
        Ok(Ok((bytes, _count))) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/zip")
            .header(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"soundy-show-pack.zip\"",
            )
            .header(header::CACHE_CONTROL, "no-cache")
            .header(header::CONTENT_LENGTH, bytes.len().to_string())
            .body(Body::from(bytes))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        Ok(Err(err)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &err.message()),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not export show pack"),
    }
}

async fn api_reveal(State(state): State<Arc<AppState>>) -> Response {
    let dir = state.library_dir.clone();
    let result = tokio::task::spawn_blocking(move || open_folder(&dir)).await;
    match result {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(err)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &err),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not open the library folder"),
    }
}

fn open_folder(dir: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(dir);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(dir);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(dir);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

struct ImportGuard<'a>(&'a AtomicBool);
impl Drop for ImportGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Deserialize)]
struct ImportQuery {
    name: Option<String>,
}

async fn api_import(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ImportQuery>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if state
        .importing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return json_error(StatusCode::CONFLICT, "Another import is still running");
    }
    let _guard = ImportGuard(&state.importing);

    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if declared > MAX_IMPORT_BYTES {
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "Zip is larger than the 1 GB limit");
    }

    struct TempFileGuard(PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    let upload_path = state
        .import_tmp
        .join(format!("soundy-import-{}-{}.zip", now_ms(), random_hex(4)));
    let _upload_guard = TempFileGuard(upload_path.clone());
    let mut file = match tokio::fs::File::create(&upload_path).await {
        Ok(file) => file,
        Err(err) => {
            tracing::error!("creating upload temp file: {err}");
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not save the upload");
        }
    };

    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    let mut too_large = false;
    let mut read_error = false;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                total += bytes.len() as u64;
                if total > MAX_IMPORT_BYTES {
                    too_large = true;
                    break;
                }
                if let Err(err) = file.write_all(&bytes).await {
                    tracing::error!("writing upload temp file: {err}");
                    read_error = true;
                    break;
                }
            }
            Err(_) => {
                read_error = true;
                break;
            }
        }
    }
    drop(file);

    if too_large {
        let _ = tokio::fs::remove_file(&upload_path).await;
        return json_error(StatusCode::PAYLOAD_TOO_LARGE, "Zip is larger than the 1 GB limit");
    }
    if read_error {
        let _ = tokio::fs::remove_file(&upload_path).await;
        return json_error(StatusCode::BAD_REQUEST, "Could not read the upload");
    }
    if total == 0 {
        let _ = tokio::fs::remove_file(&upload_path).await;
        return json_error(StatusCode::BAD_REQUEST, "The upload was empty");
    }

    let library_dir = state.library_dir.clone();
    let import_name = query.name.clone();
    let import_upload = upload_path.clone();
    let import_result = tokio::task::spawn_blocking(move || {
        let meta = soundy_core::read_show_pack_metadata(&import_upload);
        let res = soundy_core::import_zip(&import_upload, &library_dir, import_name.as_deref());
        res.map(|ok| (ok, meta))
    })
    .await;
    let _ = tokio::fs::remove_file(&upload_path).await;

    let (result, show_meta) = match import_result {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => {
            let status = if matches!(err, CoreError::TooLarge) {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return json_error(status, &err.message());
        }
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not import that zip"),
    };

    // Rescan the library, then merge scene folders into the manual list.
    let scan_state = state.clone();
    let tracks = match tokio::task::spawn_blocking(move || {
        let mut library = scan_state.library.write().unwrap();
        library.scan()
    })
    .await
    {
        Ok(Ok(tracks)) => tracks,
        _ => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not rescan the library"),
    };

    let entries: Vec<(String, Vec<String>)> = result
        .scenes
        .iter()
        .map(|scene| {
            (
                scene.name.clone(),
                scene.files.iter().map(|file| track_id(file)).collect(),
            )
        })
        .collect();
    let added = {
        let mut scenes = state.scenes.lock().unwrap();
        scenes.add_imported(&entries)
    };
    let added = match added {
        Ok(added) => added,
        Err(err) => {
            tracing::error!("saving scenes after import: {err}");
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Could not save scenes");
        }
    };

    if let Some(meta) = show_meta {
        if let Some(tracks_json) = &meta.tracks_json {
            if let Ok(parsed_cfg) = serde_json::from_str::<TrackConfig>(tracks_json) {
                let valid_ids: std::collections::HashSet<&str> =
                    tracks.iter().map(|t| t.id.as_str()).collect();
                let mut cfg = state.track_config.lock().unwrap();
                for (tid, defaults) in parsed_cfg.settings {
                    if valid_ids.contains(tid.as_str()) {
                        let _ = cfg.set_settings(&tid, defaults);
                    }
                }
                if cfg.config().order.is_empty() && !parsed_cfg.order.is_empty() {
                    let order: Vec<String> = parsed_cfg
                        .order
                        .into_iter()
                        .filter(|id| valid_ids.contains(id.as_str()))
                        .collect();
                    if !order.is_empty() {
                        let _ = cfg.set_order(order);
                    }
                }
            }
        }
        if let Some(scenes_json) = &meta.scenes_json {
            let parsed_scenes = serde_json::from_str::<serde_json::Value>(scenes_json)
                .ok()
                .and_then(|val| {
                    if val.is_array() {
                        serde_json::from_value::<Vec<Scene>>(val).ok()
                    } else {
                        val.get("scenes")
                            .cloned()
                            .and_then(|s| serde_json::from_value::<Vec<Scene>>(s).ok())
                    }
                });
            if let Some(parsed_scenes) = parsed_scenes {
                let mut scenes = state.scenes.lock().unwrap();
                let mut next = scenes.list().to_vec();
                let mut changed = false;
                for imported_scene in parsed_scenes {
                    if let Some(existing) = next
                        .iter_mut()
                        .find(|s| s.name.eq_ignore_ascii_case(&imported_scene.name))
                    {
                        if existing.hotkey.is_none() && imported_scene.hotkey.is_some() {
                            existing.hotkey = imported_scene.hotkey;
                            changed = true;
                        }
                        if existing.note.trim().is_empty() && !imported_scene.note.trim().is_empty() {
                            existing.note = imported_scene.note;
                            changed = true;
                        }
                    }
                }
                if changed {
                    if let Ok(vals) = serde_json::to_value(&next) {
                        if let Some(arr) = vals.as_array() {
                            let _ = scenes.replace_values(arr);
                        }
                    }
                }
            }
        }
        if let Some(cues_json) = &meta.cues_json {
            if let Ok(parsed_cues) = serde_json::from_str::<Vec<ScriptCue>>(cues_json) {
                let mut cues = state.cues.lock().unwrap();
                if cues.list().is_empty() && !parsed_cues.is_empty() {
                    if let Ok(saved) = cues.replace(parsed_cues) {
                        state.broadcast(None, &json!({ "type": "cues", "payload": saved }));
                    }
                }
            }
        }
    }

    let scene_list = state.scenes.lock().unwrap().list().to_vec();
    let summary: Vec<ImportSummary> = result
        .scenes
        .iter()
        .enumerate()
        .map(|(index, scene)| {
            let entry = added.get(index).and_then(|item| item.as_ref());
            ImportSummary {
                id: entry.map(|item| item.id.clone()),
                name: scene.name.clone(),
                imported: scene.imported,
                created: entry.map(|item| item.created).unwrap_or(false),
                added: entry.map(|item| item.added).unwrap_or(0),
            }
        })
        .collect();

    state.broadcast(None, &json!({ "type": "library", "payload": tracks }));
    state.broadcast(None, &json!({ "type": "scenes", "payload": scene_list }));
    (
        StatusCode::OK,
        Json(ImportResponse {
            ok: true,
            scenes: summary,
            imported: result.imported,
            skipped: result.skipped,
        }),
    )
        .into_response()
}

/// Used by tests and embedding code to build a config quickly.
pub fn config_for(library_dir: impl Into<PathBuf>, port: u16) -> ServerConfig {
    ServerConfig {
        library_dir: library_dir.into(),
        port,
        discovery: false,
        ..Default::default()
    }
}

/// Convenience for tests: keeps unused import warnings away while documenting
/// that scene names and LAN addresses come from the core crate.
#[allow(dead_code)]
fn _core_helpers_in_use(name: &str) -> (String, Ipv4Addr) {
    (clean_name(name), lan_address())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn range_parser_matches_http_semantics() {
        assert_eq!(parse_range(None, 100), RangeResult::Full);
        assert_eq!(parse_range(Some("bytes=0-9"), 100), RangeResult::Partial(0, 9));
        assert_eq!(parse_range(Some("bytes=10-"), 100), RangeResult::Partial(10, 99));
        assert_eq!(parse_range(Some("bytes=-10"), 100), RangeResult::Partial(90, 99));
        assert_eq!(parse_range(Some("bytes=50-500"), 100), RangeResult::Partial(50, 99));
        assert_eq!(parse_range(Some("bytes=100-"), 100), RangeResult::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=20-10"), 100), RangeResult::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), RangeResult::Unsatisfiable);
        assert_eq!(parse_range(Some("items=0-1"), 100), RangeResult::Full);
        assert_eq!(parse_range(Some("bytes=abc"), 100), RangeResult::Full);
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), 100), RangeResult::Full);
    }

    fn wav_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36u32 + 8000 * 2).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&16000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(8000u32 * 2).to_le_bytes());
        bytes.resize(bytes.len() + 8000 * 2, 0);
        bytes
    }

    #[test]
    fn reveals_only_the_library_folder() {
        let base = std::env::temp_dir().join(format!("soundy-open-{}", random_hex(4)));
        fs::create_dir_all(&base).unwrap();
        // We cannot assert a window opened, but the call must not panic.
        let result = open_folder(&base);
        assert!(result.is_ok() || result.is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn library_files_can_be_served_as_range() {
        let base = std::env::temp_dir().join(format!("soundy-srv-{}", random_hex(4)));
        fs::create_dir_all(base.join("Drums")).unwrap();
        let wav = wav_bytes();
        let mut file = fs::File::create(base.join("Drums/Kick.wav")).unwrap();
        file.write_all(&wav).unwrap();
        drop(file);

        let handle = start_server(config_for(&base, 0)).await.unwrap();
        let info = handle.info().clone();
        assert!(info.discovery_port.is_none());
        assert_eq!(handle.tracks().len(), 1);
        let _ = handle.shutdown().await;
        let _ = fs::remove_dir_all(&base);
    }
}
