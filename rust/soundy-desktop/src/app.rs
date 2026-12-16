//! Native egui desktop UI for Soundy: flat dark styling, scene list, pad grid,
//! Now Playing cards, pairing QR dialog, scene editor and zip import.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Grid, Label, Layout, Margin,
    RichText, ScrollArea, Sense, Slider, Stroke, StrokeKind, TextEdit, TextStyle, Ui, UiBuilder,
    Vec2,
};
use qrcode::{Color as QrColor, QrCode};
use soundy_core::{
    clean_name, natural_cmp, now_ms, random_hex, theme, AddressInfo, DesktopState, InfoResponse,
    MixerCommand, NextSceneState, PairingResponse, Scene, SceneState, Track, TrackConfig,
    TrackDefaults, TrackEditRequest, TrackState,
};

use crate::audio::{Decoded, SoundEngine};
use crate::net::{spawn_net, ImportSource, NetConfig, NetEvent, NetHandle};
use crate::prefs::Prefs;
use crate::usb::UsbSnapshot;

const fn c32(rgb: theme::Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

const BG: Color32 = c32(theme::BG);
const TOPBAR: Color32 = c32(theme::TOPBAR);
const PANEL: Color32 = c32(theme::PANEL);
const PANEL2: Color32 = c32(theme::PANEL2);
const INPUT_BG: Color32 = c32(theme::INPUT_BG);
const BTN_BG: Color32 = c32(theme::BTN_BG);
const BTN_HOVER: Color32 = c32(theme::BTN_HOVER);
const BTN_ACTIVE: Color32 = c32(theme::BTN_ACTIVE);
const LINE: Color32 = c32(theme::LINE);
const LINE2: Color32 = c32(theme::LINE2);
const LINE_HOVER: Color32 = c32(theme::LINE_HOVER);
const TEXT: Color32 = c32(theme::TEXT);
const DIM: Color32 = c32(theme::DIM);
const DIM2: Color32 = c32(theme::DIM2);
const AMBER: Color32 = c32(theme::AMBER);
const AMBER_HOVER: Color32 = c32(theme::AMBER_HOVER);
const AMBER_DOWN: Color32 = c32(theme::AMBER_DOWN);
const AMBER_DARK: Color32 = c32(theme::AMBER_DARK);
const AMBER_SUB: Color32 = c32(theme::AMBER_SUB);
const AMBER_CHIP_BG: Color32 = c32(theme::AMBER_CHIP_BG);
const AMBER_CHIP_BORDER: Color32 = c32(theme::AMBER_CHIP_BORDER);
const AMBER_ROW_BG: Color32 = c32(theme::AMBER_ROW_BG);
const AMBER_ROW_BORDER: Color32 = c32(theme::AMBER_ROW_BORDER);
const AMBER_PLAYING_BG: Color32 = c32(theme::AMBER_PLAYING_BG);
const AMBER_PLAYING_PRESS: Color32 = c32(theme::AMBER_PLAYING_PRESS);
const RED: Color32 = c32(theme::RED);
const RED_SOFT: Color32 = c32(theme::RED_SOFT);
const RED_BG: Color32 = c32(theme::RED_BG);
const RED_BG_DEEP: Color32 = c32(theme::RED_BG_DEEP);
const RED_BORDER: Color32 = c32(theme::RED_BORDER);
const RED_BORDER_STRONG: Color32 = c32(theme::RED_BORDER_STRONG);
const GREEN: Color32 = c32(theme::GREEN);
const GREEN_BG: Color32 = c32(theme::GREEN_BG);
const GREEN_BORDER: Color32 = c32(theme::GREEN_BORDER);

enum DecodedSlot {
    Loading { modified: u64 },
    Ready { modified: u64, decoded: Arc<Decoded> },
    Error { modified: u64, message: String },
}

struct Toast {
    message: String,
    error: bool,
    shown_at: Instant,
}

struct SceneEditor {
    scene_id: Option<String>,
    name: String,
    filter: String,
    selected: HashSet<String>,
    ordered_tracks: Vec<String>,
    focus_name: bool,
}

struct RenameSceneModal {
    scene_id: String,
    name: String,
    focus: bool,
}

struct RenameSoundModal {
    track_id: String,
    name: String,
    focus: bool,
}

struct EditSoundModal {
    track_id: String,
    name: String,
    folder: String,
    gain: f32,
    looping: bool,
    fade_in: f32,
    scenes_checked: HashSet<String>,
    focus: bool,
}

enum PadStatus {
    Loading,
    Ready,
    Error,
}

struct PadView {
    track: Track,
    status: PadStatus,
    playing: bool,
    duration: f32,
    defaults: TrackDefaults,
}

struct LiveRow {
    iid: u64,
    track_id: String,
    name: String,
    scene: Option<String>,
    gain: f32,
    muted: bool,
    looping: bool,
    duration: f32,
    pos: f32,
}

enum LiveAction {
    Gain(u64, f32),
    Mute(u64, bool),
    Loop(u64, bool),
    Stop(u64),
    EditTrack(String),
}

pub struct SoundyApp {
    net: NetHandle,
    events: Receiver<NetEvent>,
    engine: SoundEngine,
    prefs: Prefs,
    persist_prefs: bool,
    prefs_dirty: bool,
    last_prefs_save: Instant,

    library: Vec<Track>,
    track_index: HashMap<String, Track>,
    track_config: TrackConfig,
    decoded: HashMap<String, DecodedSlot>,
    scenes: Vec<Scene>,
    scenes_loaded: bool,
    scene_id: Option<String>,
    had_saved_scene: bool,
    scene_sig: String,
    master: f32,
    mixers: usize,
    desktops: usize,
    connected: bool,
    info: Option<InfoResponse>,
    addresses: Vec<AddressInfo>,

    pad_search: String,
    editor: Option<SceneEditor>,
    rename_scene: Option<RenameSceneModal>,
    rename_sound: Option<RenameSoundModal>,
    edit_sound: Option<EditSoundModal>,
    pending_track_scenes: Option<(String, HashSet<String>)>,
    confirm_delete: Option<Scene>,
    confirm_delete_track: Option<Track>,
    pair_open: bool,
    pairing: Option<PairingResponse>,
    pairing_error: Option<String>,
    usb_open: bool,
    usb_snapshot: UsbSnapshot,
    usb_busy: bool,
    importing: bool,
    import_queue: VecDeque<(String, ImportSource)>,
    toast: Option<Toast>,
    go_flash: Option<Instant>,
    state_due: Option<Instant>,
    last_periodic: Instant,
}

impl SoundyApp {
    pub fn new(net: NetHandle, events: Receiver<NetEvent>, cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);
        let prefs = Prefs::load();
        Self::with_prefs(net, events, prefs, true)
    }

    fn with_prefs(
        net: NetHandle,
        events: Receiver<NetEvent>,
        prefs: Prefs,
        persist_prefs: bool,
    ) -> Self {
        let master = prefs.master.clamp(0.0, 1.0);
        let engine = SoundEngine::new(master);
        let (scene_id, had_saved_scene) = match prefs.saved_scene() {
            Some(selection) => (selection, true),
            None => (None, false),
        };
        let now = Instant::now();
        Self {
            net,
            events,
            engine,
            prefs,
            persist_prefs,
            prefs_dirty: false,
            last_prefs_save: now,
            library: Vec::new(),
            track_index: HashMap::new(),
            track_config: TrackConfig::default(),
            decoded: HashMap::new(),
            scenes: Vec::new(),
            scenes_loaded: false,
            scene_id,
            had_saved_scene,
            scene_sig: String::new(),
            master,
            mixers: 0,
            desktops: 0,
            connected: false,
            info: None,
            addresses: Vec::new(),
            pad_search: String::new(),
            editor: None,
            rename_scene: None,
            rename_sound: None,
            edit_sound: None,
            pending_track_scenes: None,
            confirm_delete: None,
            confirm_delete_track: None,
            pair_open: false,
            pairing: None,
            pairing_error: None,
            usb_open: false,
            usb_snapshot: UsbSnapshot::default(),
            usb_busy: false,
            importing: false,
            import_queue: VecDeque::new(),
            toast: None,
            go_flash: None,
            state_due: Some(now),
            last_periodic: now,
        }
    }

    // ---- Networking / state -------------------------------------------------

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle_event(event);
        }
    }

    fn handle_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::Info(info) => {
                let first = self.info.is_none();
                let port = info.port;
                self.info = Some(info);
                if first {
                    self.net.usb_scan(port);
                }
            }
            NetEvent::Addresses(addrs) => self.addresses = addrs,
            NetEvent::Connected => {
                self.connected = true;
                self.request_state();
            }
            NetEvent::Disconnected => self.connected = false,
            NetEvent::Tracks(tracks) => {
                self.set_tracks(tracks);
                self.net.fetch_track_config();
            }
            NetEvent::Scenes(scenes) => self.set_scenes(scenes),
            NetEvent::TrackConfig(cfg) => self.track_config = cfg,
            NetEvent::TrackEdited(result) => match result {
                Ok(resp) => {
                    let old_id = resp.old_id;
                    let new_track = resp.track;
                    if old_id != new_track.id {
                        if let Some(DecodedSlot::Ready { decoded, .. }) = self.decoded.get(&old_id) {
                            let decoded = decoded.clone();
                            self.decoded.insert(
                                new_track.id.clone(),
                                DecodedSlot::Ready {
                                    modified: new_track.modified,
                                    decoded,
                                },
                            );
                        }
                        self.engine
                            .rename_track(&old_id, &new_track.id, &new_track.name);
                    } else {
                        self.engine
                            .rename_track(&old_id, &new_track.id, &new_track.name);
                    }
                    self.track_config = resp.config;
                    self.set_scenes(resp.scenes);
                    if let Some((pending_id, target_scenes)) = self.pending_track_scenes.take() {
                        if pending_id == old_id {
                            self.apply_track_scene_membership(&new_track.id, &target_scenes);
                        }
                    }
                    self.net.refresh_library();
                    self.show_toast(format!("Saved \"{}\"", new_track.name), false);
                }
                Err(err) => {
                    self.pending_track_scenes = None;
                    self.show_toast(format!("Could not update sound: {err}"), true);
                }
            },
            NetEvent::TrackDeleted(result) => match result {
                Ok(track_id) => {
                    self.engine.stop_track(&track_id, 0.05);
                    self.decoded.remove(&track_id);
                    self.net.refresh_library();
                    self.show_toast("Sound deleted", false);
                }
                Err(err) => self.show_toast(format!("Could not delete sound: {err}"), true),
            },
            NetEvent::UsbStatus(snapshot) => {
                self.usb_busy = false;
                self.usb_snapshot = snapshot;
            }
            NetEvent::UsbActionDone(result) => {
                self.usb_busy = false;
                match result {
                    Ok(msg) => self.show_toast(msg, false),
                    Err(err) => self.show_toast(err, true),
                }
            }
            NetEvent::Clients { mixers, desktops } => {
                self.mixers = mixers;
                self.desktops = desktops;
            }
            NetEvent::Command(command) => self.handle_command(command),
            NetEvent::Pairing(result) => match result {
                Ok(pairing) => {
                    self.pairing = Some(pairing);
                    self.pairing_error = None;
                }
                Err(err) => {
                    self.pairing = None;
                    self.pairing_error = Some(err);
                }
            },
            NetEvent::ImportDone { name, result } => {
                self.importing = false;
                match result {
                    Ok(response) => {
                        let imported = response
                            .scenes
                            .iter()
                            .filter(|scene| scene.id.is_some())
                            .count();
                        if let Some(first) = response.scenes.iter().find_map(|s| s.id.clone()) {
                            self.scene_id = Some(first);
                            self.ensure_scene();
                            self.persist_scene();
                        }
                        // Refresh the library right away as well as relying on
                        // the server's WebSocket broadcast.
                        self.net.refresh_library();
                        let skipped = if response.skipped > 0 {
                            format!(" - {} skipped", response.skipped)
                        } else {
                            String::new()
                        };
                        let where_ = if imported > 1 {
                            format!("{imported} scenes")
                        } else {
                            format!(
                                "\"{}\"",
                                response
                                    .scenes
                                    .first()
                                    .map(|s| s.name.as_str())
                                    .unwrap_or("Imported")
                            )
                        };
                        let _ = name;
                        self.show_toast(
                            format!(
                                "Imported {} sound{} into {}{}",
                                response.imported,
                                if response.imported == 1 { "" } else { "s" },
                                where_,
                                skipped
                            ),
                            false,
                        );
                    }
                    Err(err) => self.show_toast(format!("Import failed: {err}"), true),
                }
                self.start_next_import();
            }
            NetEvent::Decoded {
                track_id,
                modified,
                result,
            } => {
                let Some(track) = self.track_index.get(&track_id) else {
                    return;
                };
                if track.modified != modified {
                    return;
                }
                match result {
                    Ok(decoded) => {
                        self.decoded.insert(
                            track_id,
                            DecodedSlot::Ready {
                                modified,
                                decoded,
                            },
                        );
                    }
                    Err(message) => {
                        eprintln!("soundy-desktop: could not decode {track_id}: {message}");
                        self.decoded.insert(
                            track_id,
                            DecodedSlot::Error { modified, message },
                        );
                    }
                }
            }
            NetEvent::Toast(message) => self.show_toast(message, true),
            NetEvent::RevealDone(result) => match result {
                Ok(()) => self.show_toast("Opening library folder", false),
                Err(err) => self.show_toast(format!("Could not open library folder: {err}"), true),
            },
        }
    }

    fn handle_command(&mut self, command: MixerCommand) {
        match command {
            MixerCommand::Gain { iid, value } => {
                if self.engine.set_gain(iid, value) {
                    self.request_state();
                }
            }
            MixerCommand::Mute { iid, value } => {
                if self.engine.set_muted(iid, value) {
                    self.request_state();
                }
            }
            MixerCommand::Stop { iid } => {
                if self.engine.stop(iid, 0.08) {
                    self.request_state();
                }
            }
            MixerCommand::Master { value } => self.set_master(value),
        }
    }

    fn set_tracks(&mut self, tracks: Vec<Track>) {
        let ids: HashSet<String> = tracks.iter().map(|track| track.id.clone()).collect();
        for track in &tracks {
            let current = match self.decoded.get(&track.id) {
                Some(DecodedSlot::Loading { modified })
                | Some(DecodedSlot::Ready { modified, .. })
                | Some(DecodedSlot::Error { modified, .. }) => *modified == track.modified,
                None => false,
            };
            if !current {
                self.decoded.insert(
                    track.id.clone(),
                    DecodedSlot::Loading {
                        modified: track.modified,
                    },
                );
            }
        }
        self.decoded.retain(|id, _| ids.contains(id));
        let mut index = HashMap::with_capacity(tracks.len());
        for track in &tracks {
            index.insert(track.id.clone(), track.clone());
        }
        self.library = tracks;
        self.track_index = index;
        self.request_state();
    }

    fn set_scenes(&mut self, list: Vec<Scene>) {
        let scenes: Vec<Scene> = list
            .into_iter()
            .filter(|scene| !scene.id.is_empty() && !scene.name.is_empty())
            .collect();
        let signature = scenes_signature(&scenes);
        if signature == self.scene_sig && self.scenes_loaded {
            return;
        }
        self.scene_sig = signature;
        self.scenes = scenes;
        self.scenes_loaded = true;
        self.ensure_scene();
        self.request_state();
    }

    fn decode_counts(&self) -> (usize, usize, usize) {
        let mut ready = 0;
        let mut loading = 0;
        let mut failed = 0;
        for track in &self.library {
            match self.decoded.get(&track.id) {
                Some(DecodedSlot::Ready { modified, .. }) if *modified == track.modified => {
                    ready += 1
                }
                Some(DecodedSlot::Error { modified, .. }) if *modified == track.modified => {
                    failed += 1
                }
                _ => loading += 1,
            }
        }
        (ready, loading, failed)
    }

    fn load_status(&self) -> (String, Color32) {
        let total = self.library.len();
        if total == 0 {
            return ("No sounds yet".to_string(), DIM);
        }
        let (ready, loading, failed) = self.decode_counts();
        if loading > 0 {
            (
                format!("Loading {}/{}...", total - loading, total),
                AMBER,
            )
        } else if failed > 0 {
            (
                format!("{} ready - {} failed", ready, failed),
                AMBER,
            )
        } else {
            (format!("{total} sounds ready"), GREEN)
        }
    }

    fn request_state(&mut self) {
        if self.state_due.is_none() {
            self.state_due = Some(Instant::now() + Duration::from_millis(60));
        }
    }

    fn flush_state(&mut self) {
        let now = Instant::now();
        if self.state_due.map(|due| now >= due).unwrap_or(false) {
            self.state_due = None;
            self.send_state();
        }
        if now.duration_since(self.last_periodic) >= Duration::from_secs(1) {
            self.last_periodic = now;
            self.send_state();
        }
        if self.prefs_dirty && now.duration_since(self.last_prefs_save) >= Duration::from_millis(400) {
            self.prefs.master = self.master;
            if self.persist_prefs {
                self.prefs.save();
            }
            self.prefs_dirty = false;
            self.last_prefs_save = now;
        }
    }

    fn send_state(&self) {
        self.net.send_state(self.build_state());
    }

    fn build_state(&self) -> DesktopState {
        let index = self
            .scene_id
            .as_ref()
            .and_then(|id| self.scenes.iter().position(|scene| &scene.id == id));
        let next = self.next_scene_target();
        DesktopState {
            master: self.master,
            tracks: self
                .engine
                .list()
                .iter()
                .map(|inst| TrackState {
                    iid: inst.iid,
                    track_id: inst.track_id.clone(),
                    name: inst.name.clone(),
                    scene: inst.scene.clone(),
                    gain: inst.gain,
                    muted: inst.muted,
                    looping: inst.looping,
                    duration: inst.duration,
                    pos: self.engine.position(inst.iid),
                })
                .collect(),
            scene: SceneState {
                key: self.scene_id.clone(),
                label: self.active_scene_label(),
                index: index.map(|i| i + 1).unwrap_or(0),
                total: self.scenes.len(),
            },
            next_scene: next.map(|i| NextSceneState {
                label: self.scenes[i].name.clone(),
                index: i + 1,
            }),
            library_count: self.library.len(),
            sent_at: now_ms(),
        }
    }

    fn show_toast(&mut self, message: impl Into<String>, error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            error,
            shown_at: Instant::now(),
        });
    }

    fn persist_scene(&mut self) {
        self.had_saved_scene = true;
        self.prefs.set_scene(self.scene_id.as_deref());
        self.prefs_dirty = true;
    }

    fn master_changed(&mut self) {
        self.prefs.master = self.master;
        self.prefs_dirty = true;
    }

    fn set_master(&mut self, value: f32) {
        let clamped = if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.master = clamped;
        self.engine.set_master(clamped);
        self.master_changed();
        self.request_state();
    }

    // ---- Scenes -------------------------------------------------------------

    fn active_scene(&self) -> Option<&Scene> {
        self.scene_id
            .as_ref()
            .and_then(|id| self.scenes.iter().find(|scene| &scene.id == id))
    }

    fn active_scene_label(&self) -> String {
        self.active_scene()
            .map(|scene| scene.name.clone())
            .unwrap_or_else(|| "All sounds".to_string())
    }

    fn ensure_scene(&mut self) {
        if !self.scenes_loaded {
            return;
        }
        if self.scenes.is_empty() {
            self.scene_id = None;
            return;
        }
        if let Some(id) = &self.scene_id {
            if !self.scenes.iter().any(|scene| &scene.id == id) {
                self.scene_id = Some(self.scenes[0].id.clone());
                self.persist_scene();
                return;
            }
        }
        if self.scene_id.is_none() && !self.had_saved_scene {
            self.scene_id = Some(self.scenes[0].id.clone());
            self.persist_scene();
        }
    }

    fn next_scene_target(&self) -> Option<usize> {
        if self.scenes.is_empty() {
            return None;
        }
        match &self.scene_id {
            None => Some(0),
            Some(id) => match self.scenes.iter().position(|scene| &scene.id == id) {
                Some(index) => {
                    if index + 1 < self.scenes.len() {
                        Some(index + 1)
                    } else {
                        None
                    }
                }
                None => Some(0),
            },
        }
    }

    fn previous_scene_target(&self) -> Option<usize> {
        if self.scenes.is_empty() {
            return None;
        }
        match &self.scene_id {
            None => Some(self.scenes.len() - 1),
            Some(id) => {
                let index = self.scenes.iter().position(|scene| &scene.id == id)?;
                if index == 0 {
                    None
                } else {
                    Some(index - 1)
                }
            }
        }
    }

    fn select_scene(&mut self, id: Option<String>) {
        if self.scene_id == id {
            return;
        }
        self.scene_id = id;
        self.persist_scene();
        self.request_state();
    }

    fn next_scene(&mut self) {
        let Some(index) = self.next_scene_target() else {
            self.show_toast(
                if self.scenes.is_empty() {
                    "No scenes yet - create one first"
                } else {
                    "End of scenes"
                },
                false,
            );
            return;
        };
        let id = self.scenes[index].id.clone();
        self.select_scene(Some(id));
        self.go_flash = Some(Instant::now());
    }

    fn previous_scene(&mut self) {
        let Some(index) = self.previous_scene_target() else {
            self.show_toast(
                if self.scenes.is_empty() {
                    "No scenes yet"
                } else {
                    "First scene"
                },
                false,
            );
            return;
        };
        let id = self.scenes[index].id.clone();
        self.select_scene(Some(id));
    }

    fn save_scenes(&mut self, next: Vec<Scene>, select: Option<Option<String>>) {
        self.scenes = next.clone();
        self.scenes_loaded = true;
        self.scene_sig = scenes_signature(&next);
        if let Some(selection) = select {
            self.scene_id = selection;
        }
        self.ensure_scene();
        self.persist_scene();
        self.request_state();
        self.net.put_scenes(next);
    }

    fn move_scene(&mut self, id: &str, delta: i32) {
        let Some(index) = self.scenes.iter().position(|scene| scene.id == id) else {
            return;
        };
        let target = index as i32 + delta;
        if target < 0 || target as usize >= self.scenes.len() {
            return;
        }
        let target = target as usize;
        let mut next = self.scenes.clone();
        next.swap(index, target);
        self.save_scenes(next, None);
    }

    fn move_scene_extreme(&mut self, id: &str, to_top: bool) {
        let Some(index) = self.scenes.iter().position(|scene| scene.id == id) else {
            return;
        };
        let mut next = self.scenes.clone();
        let scene = next.remove(index);
        if to_top {
            next.insert(0, scene);
        } else {
            next.push(scene);
        }
        self.save_scenes(next, None);
    }

    fn duplicate_scene(&mut self, scene: &Scene) {
        let base_name = clean_name(&format!("{} copy", scene.name));
        let mut candidate = if base_name.is_empty() {
            "Scene copy".to_string()
        } else {
            base_name
        };
        let mut suffix = 2usize;
        while self
            .scenes
            .iter()
            .any(|s| s.name.to_lowercase() == candidate.to_lowercase())
        {
            candidate = clean_name(&format!("{} {suffix}", scene.name));
            suffix += 1;
        }
        let id = new_scene_id(&self.scenes);
        let mut next = self.scenes.clone();
        let insert_at = next
            .iter()
            .position(|s| s.id == scene.id)
            .map(|i| i + 1)
            .unwrap_or(next.len());
        next.insert(
            insert_at,
            Scene {
                id: id.clone(),
                name: candidate.clone(),
                tracks: scene.tracks.clone(),
            },
        );
        self.save_scenes(next, Some(Some(id)));
        self.show_toast(format!("Duplicated as \"{candidate}\""), false);
    }

    fn rename_scene_by_id(&mut self, scene_id: &str, new_name: &str) -> bool {
        let cleaned = clean_name(new_name);
        if cleaned.is_empty() {
            self.show_toast("Give the scene a name", true);
            return false;
        }
        if let Some(dup) = self.scenes.iter().find(|s| {
            s.name.to_lowercase() == cleaned.to_lowercase() && s.id != scene_id
        }) {
            self.show_toast(format!("\"{}\" already exists", dup.name), true);
            return false;
        }
        let mut next = self.scenes.clone();
        if let Some(scene) = next.iter_mut().find(|s| s.id == scene_id) {
            scene.name = cleaned.clone();
        }
        self.save_scenes(next, None);
        self.show_toast(format!("Renamed scene to \"{cleaned}\""), false);
        true
    }

    fn delete_scene(&mut self, scene: &Scene) {
        let next: Vec<Scene> = self
            .scenes
            .iter()
            .filter(|item| item.id != scene.id)
            .cloned()
            .collect();
        let select = if self.scene_id.as_deref() == Some(scene.id.as_str()) {
            Some(next.first().map(|item| item.id.clone()))
        } else {
            None
        };
        let name = scene.name.clone();
        self.save_scenes(next, select);
        self.show_toast(format!("Deleted \"{name}\""), false);
    }

    fn open_scene_editor(&mut self, scene: Option<&Scene>) {
        let editor = match scene {
            Some(scene) => SceneEditor {
                scene_id: Some(scene.id.clone()),
                name: scene.name.clone(),
                filter: String::new(),
                selected: scene.tracks.iter().cloned().collect(),
                ordered_tracks: scene.tracks.clone(),
                focus_name: true,
            },
            None => SceneEditor {
                scene_id: None,
                name: String::new(),
                filter: String::new(),
                selected: HashSet::new(),
                ordered_tracks: Vec::new(),
                focus_name: true,
            },
        };
        self.editor = Some(editor);
    }

    fn submit_scene(&mut self, editor: SceneEditor) {
        let cleaned = clean_name(&editor.name);
        if cleaned.is_empty() {
            self.show_toast("Give the scene a name", true);
            let mut keep = editor;
            keep.focus_name = true;
            self.editor = Some(keep);
            return;
        }
        let duplicate = self.scenes.iter().find(|scene| {
            scene.name.to_lowercase() == cleaned.to_lowercase()
                && editor.scene_id.as_deref() != Some(scene.id.as_str())
        });
        if let Some(duplicate) = duplicate {
            self.show_toast(format!("\"{}\" already exists", duplicate.name), true);
            let mut keep = editor;
            keep.name = cleaned;
            keep.focus_name = true;
            self.editor = Some(keep);
            return;
        }
        // Keep existing custom order for already-ordered sounds, then append new picks.
        let mut tracks: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for id in &editor.ordered_tracks {
            if editor.selected.contains(id) && seen.insert(id.clone()) {
                tracks.push(id.clone());
            }
        }
        for track in &self.ordered_library() {
            if editor.selected.contains(&track.id) && seen.insert(track.id.clone()) {
                tracks.push(track.id.clone());
            }
        }
        if let Some(previous) = editor
            .scene_id
            .as_ref()
            .and_then(|id| self.scenes.iter().find(|scene| &scene.id == id))
        {
            for id in &previous.tracks {
                if !self.track_index.contains_key(id)
                    && editor.selected.contains(id)
                    && seen.insert(id.clone())
                {
                    tracks.push(id.clone());
                }
            }
        }
        let is_edit = editor.scene_id.is_some();
        if let Some(scene_id) = editor.scene_id {
            let mut next = self.scenes.clone();
            if let Some(scene) = next.iter_mut().find(|scene| scene.id == scene_id) {
                scene.name = cleaned.clone();
                scene.tracks = tracks;
            }
            self.save_scenes(next, Some(Some(scene_id)));
        } else {
            let id = new_scene_id(&self.scenes);
            let mut next = self.scenes.clone();
            next.push(Scene {
                id: id.clone(),
                name: cleaned.clone(),
                tracks,
            });
            self.save_scenes(next, Some(Some(id)));
        }
        self.editor = None;
        self.show_toast(
            if is_edit {
                format!("Saved \"{cleaned}\"")
            } else {
                format!("Created \"{cleaned}\"")
            },
            false,
        );
    }

    fn seed_scenes_from_folders(&mut self) {
        if !self.scenes.is_empty() || self.library.is_empty() {
            return;
        }
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for track in &self.library {
            let root = track
                .folder
                .split('/')
                .next()
                .unwrap_or("")
                .to_string();
            match groups.iter_mut().find(|(name, _)| *name == root) {
                Some((_, ids)) => ids.push(track.id.clone()),
                None => groups.push((root, vec![track.id.clone()])),
            }
        }
        groups.sort_by(|a, b| {
            let a_name = if a.0.is_empty() { "Library" } else { &a.0 };
            let b_name = if b.0.is_empty() { "Library" } else { &b.0 };
            natural_cmp(a_name, b_name)
        });
        let scenes: Vec<Scene> = groups
            .into_iter()
            .map(|(folder, tracks)| Scene {
                id: new_scene_id(&[]),
                name: if folder.is_empty() {
                    "Library".to_string()
                } else {
                    folder
                },
                tracks,
            })
            .collect();
        let first = scenes.first().map(|scene| scene.id.clone());
        let count = scenes.len();
        self.save_scenes(scenes, Some(first));
        self.show_toast(
            format!(
                "Created {} scene{} from folders",
                count,
                if count == 1 { "" } else { "s" }
            ),
            false,
        );
    }

    // ---- Track ordering & editing -------------------------------------------

    fn ordered_library(&self) -> Vec<Track> {
        if self.track_config.order.is_empty() {
            return self.library.clone();
        }
        let mut out = Vec::with_capacity(self.library.len());
        let mut seen = HashSet::new();
        for id in &self.track_config.order {
            if let Some(track) = self.track_index.get(id) {
                if seen.insert(id.clone()) {
                    out.push(track.clone());
                }
            }
        }
        for track in &self.library {
            if seen.insert(track.id.clone()) {
                out.push(track.clone());
            }
        }
        out
    }

    fn move_pad(&mut self, track_id: &str, delta: i32, extreme: Option<bool>) {
        if let Some(active) = self.active_scene().cloned() {
            let mut next_scenes = self.scenes.clone();
            let Some(scene) = next_scenes.iter_mut().find(|s| s.id == active.id) else {
                return;
            };
            let Some(idx) = scene.tracks.iter().position(|id| id == track_id) else {
                return;
            };
            match extreme {
                Some(true) => {
                    let id = scene.tracks.remove(idx);
                    scene.tracks.insert(0, id);
                }
                Some(false) => {
                    let id = scene.tracks.remove(idx);
                    scene.tracks.push(id);
                }
                None => {
                    let target = idx as i32 + delta;
                    if target < 0 || target as usize >= scene.tracks.len() {
                        return;
                    }
                    scene.tracks.swap(idx, target as usize);
                }
            }
            self.save_scenes(next_scenes, None);
        } else {
            let mut order: Vec<String> = self
                .ordered_library()
                .into_iter()
                .map(|t| t.id)
                .collect();
            let Some(idx) = order.iter().position(|id| id == track_id) else {
                return;
            };
            match extreme {
                Some(true) => {
                    let id = order.remove(idx);
                    order.insert(0, id);
                }
                Some(false) => {
                    let id = order.remove(idx);
                    order.push(id);
                }
                None => {
                    let target = idx as i32 + delta;
                    if target < 0 || target as usize >= order.len() {
                        return;
                    }
                    order.swap(idx, target as usize);
                }
            }
            self.track_config.order = order.clone();
            self.net.put_track_order(order);
        }
    }

    fn reset_library_order(&mut self) {
        self.track_config.order.clear();
        self.net.put_track_order(Vec::new());
        self.show_toast("Reset sounds to alphabetical order", false);
    }

    fn toggle_track_in_scene(&mut self, track_id: &str, scene_id: &str) {
        let mut next = self.scenes.clone();
        let mut added = false;
        let mut scene_name = String::new();
        if let Some(scene) = next.iter_mut().find(|s| s.id == scene_id) {
            scene_name = scene.name.clone();
            if let Some(pos) = scene.tracks.iter().position(|id| id == track_id) {
                scene.tracks.remove(pos);
            } else {
                scene.tracks.push(track_id.to_string());
                added = true;
            }
        }
        self.save_scenes(next, None);
        if !scene_name.is_empty() {
            self.show_toast(
                if added {
                    format!("Added to \"{scene_name}\"")
                } else {
                    format!("Removed from \"{scene_name}\"")
                },
                false,
            );
        }
    }

    fn apply_track_scene_membership(&mut self, track_id: &str, target_scenes: &HashSet<String>) {
        let mut next = self.scenes.clone();
        let mut changed = false;
        for scene in &mut next {
            let wants = target_scenes.contains(&scene.id);
            let has = scene.tracks.iter().any(|id| id == track_id);
            if wants && !has {
                scene.tracks.push(track_id.to_string());
                changed = true;
            } else if !wants && has {
                scene.tracks.retain(|id| id != track_id);
                changed = true;
            }
        }
        if changed {
            self.save_scenes(next, None);
        }
    }

    fn open_rename_scene(&mut self, scene: &Scene) {
        self.rename_scene = Some(RenameSceneModal {
            scene_id: scene.id.clone(),
            name: scene.name.clone(),
            focus: true,
        });
    }

    fn open_rename_sound(&mut self, track: &Track) {
        self.rename_sound = Some(RenameSoundModal {
            track_id: track.id.clone(),
            name: track.name.clone(),
            focus: true,
        });
    }

    fn open_edit_sound(&mut self, track: &Track) {
        let defaults = self
            .track_config
            .settings
            .get(&track.id)
            .cloned()
            .unwrap_or_default();
        let scenes_checked = self
            .scenes
            .iter()
            .filter(|s| s.tracks.iter().any(|id| id == &track.id))
            .map(|s| s.id.clone())
            .collect();
        self.edit_sound = Some(EditSoundModal {
            track_id: track.id.clone(),
            name: track.name.clone(),
            folder: track.folder.clone(),
            gain: defaults.gain,
            looping: defaults.looping,
            fade_in: defaults.fade_in,
            scenes_checked,
            focus: true,
        });
    }

    // ---- Playback -----------------------------------------------------------

    fn play_track(&mut self, track_id: &str, force_loop: Option<bool>) {
        let decoded = match self.decoded.get(track_id) {
            Some(DecodedSlot::Ready { decoded, .. }) => decoded.clone(),
            Some(DecodedSlot::Error { message, .. }) => {
                let message = message.clone();
                self.show_toast(format!("Could not decode this sound: {message}"), true);
                return;
            }
            _ => {
                self.show_toast("This sound is still decoding...", false);
                return;
            }
        };
        let Some(track) = self.track_index.get(track_id).cloned() else {
            return;
        };
        let defaults = self
            .track_config
            .settings
            .get(track_id)
            .cloned()
            .unwrap_or_default();
        let scene = match self.active_scene() {
            Some(scene) => Some(scene.name.clone()),
            None => self
                .scenes
                .iter()
                .find(|scene| scene.tracks.iter().any(|id| id == track_id))
                .map(|scene| scene.name.clone()),
        };
        self.engine.play_with(
            &decoded,
            track_id,
            &track.name,
            scene,
            defaults.gain,
            force_loop.unwrap_or(defaults.looping),
            defaults.fade_in,
        );
        self.request_state();
    }

    fn toggle_pad(&mut self, track_id: &str) {
        if self.engine.count_for_track(track_id) > 0 {
            self.engine.stop_track(track_id, 0.05);
            self.request_state();
            return;
        }
        self.play_track(track_id, None);
    }

    fn panic(&mut self) {
        let count = self.engine.stop_all(0.6);
        self.request_state();
        if count > 0 {
            self.show_toast(
                format!("Faded out {} sound{}", count, if count == 1 { "" } else { "s" }),
                false,
            );
        }
    }

    fn stop_all_sounds(&mut self) {
        let count = self.engine.stop_all(0.4);
        self.request_state();
        if count > 0 {
            self.show_toast(
                format!("Stopped {} sound{}", count, if count == 1 { "" } else { "s" }),
                false,
            );
        }
    }

    // ---- Imports / pairing --------------------------------------------------

    fn enqueue_imports(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let mut zips = Vec::new();
        let mut refused = 0usize;
        for path in paths {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            if !name.to_ascii_lowercase().ends_with(".zip") {
                refused += 1;
                continue;
            }
            zips.push((name, path));
        }
        if refused > 0 {
            self.show_toast("Scene packs must be .zip files", true);
        }
        if zips.is_empty() {
            return;
        }
        if self.importing {
            self.show_toast("An import is already running", false);
            return;
        }
        for (name, path) in zips {
            self.import_queue
                .push_back((name, ImportSource::Path(path)));
        }
        self.start_next_import();
    }

    fn start_next_import(&mut self) {
        if self.importing {
            return;
        }
        let Some((name, source)) = self.import_queue.pop_front() else {
            return;
        };
        self.importing = true;
        self.net.import_zip(name, source);
    }

    fn pick_zip_files(&mut self) {
        if self.importing {
            self.show_toast("An import is already running", false);
            return;
        }
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Soundy scene pack (.zip)", &["zip"])
            .pick_files()
        {
            self.enqueue_imports(paths);
        }
    }

    fn open_pair(&mut self) {
        self.pair_open = true;
        self.pairing = None;
        self.pairing_error = None;
        self.net.fetch_pairing();
        self.net.fetch_addresses();
    }

    fn open_usb(&mut self) {
        self.usb_open = true;
        self.usb_busy = true;
        let port = self.info.as_ref().map(|i| i.port).unwrap_or(4400);
        self.net.usb_scan(port);
        self.net.fetch_addresses();
    }

    // ---- Update / keyboard / drops -----------------------------------------

    fn any_modal_open(&self) -> bool {
        self.editor.is_some()
            || self.rename_scene.is_some()
            || self.rename_sound.is_some()
            || self.edit_sound.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_delete_track.is_some()
            || self.pair_open
            || self.usb_open
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        if self.any_modal_open() || ctx.memory(|memory| memory.focused().is_some()) {
            return;
        }
        let (space, backspace, escape, ctrl_o, ctrl_n, f5) = ctx.input(|input| {
            (
                input.key_pressed(egui::Key::Space),
                input.key_pressed(egui::Key::Backspace),
                input.key_pressed(egui::Key::Escape),
                input.modifiers.ctrl && input.key_pressed(egui::Key::O),
                input.modifiers.ctrl && input.key_pressed(egui::Key::N),
                input.key_pressed(egui::Key::F5),
            )
        });
        if escape {
            self.panic();
        } else if ctrl_o {
            self.pick_zip_files();
        } else if ctrl_n {
            self.open_scene_editor(None);
        } else if f5 {
            self.net.refresh_library();
            self.show_toast("Refreshing library...", false);
        } else if space {
            self.next_scene();
        } else if backspace {
            self.previous_scene();
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.enqueue_imports(dropped);
        }
    }

    // ---- UI: menu & toolbar ------------------------------------------------

    fn menu_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let active_scene = self.active_scene().cloned();
        let has_active_scene = active_scene.is_some();
        let has_custom_order = !self.track_config.order.is_empty();

        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Import .zip...   Ctrl+O").clicked() {
                    self.pick_zip_files();
                    ui.close();
                }
                if ui.button("Refresh library   F5").clicked() {
                    self.net.refresh_library();
                    self.show_toast("Refreshing library...", false);
                    ui.close();
                }
                if ui.button("Open library folder").clicked() {
                    self.net.reveal();
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    ui.close();
                }
            });

            ui.menu_button("Scenes", |ui| {
                if ui.button("New scene...   Ctrl+N").clicked() {
                    self.open_scene_editor(None);
                    ui.close();
                }
                if ui
                    .add_enabled(has_active_scene, Button::new("Edit current scene..."))
                    .clicked()
                {
                    if let Some(scene) = &active_scene {
                        self.open_scene_editor(Some(scene));
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(has_active_scene, Button::new("Rename current scene..."))
                    .clicked()
                {
                    if let Some(scene) = &active_scene {
                        self.open_rename_scene(scene);
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(has_active_scene, Button::new("Duplicate current scene"))
                    .clicked()
                {
                    if let Some(scene) = &active_scene {
                        self.duplicate_scene(scene);
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.scenes.is_empty() && !self.library.is_empty(),
                        Button::new("Create scenes from folders"),
                    )
                    .clicked()
                {
                    self.seed_scenes_from_folders();
                    ui.close();
                }
                ui.separator();
                if ui.button("Next scene   Space").clicked() {
                    self.next_scene();
                    ui.close();
                }
                if ui.button("Previous scene   Backspace").clicked() {
                    self.previous_scene();
                    ui.close();
                }
            });

            ui.menu_button("Sounds", |ui| {
                if ui
                    .add_enabled(has_custom_order, Button::new("Reset All-Sounds order"))
                    .clicked()
                {
                    self.reset_library_order();
                    ui.close();
                }
                if ui
                    .add_enabled(!self.pad_search.is_empty(), Button::new("Clear filter"))
                    .clicked()
                {
                    self.pad_search.clear();
                    ui.close();
                }
            });

            ui.menu_button("Audio", |ui| {
                if ui.button("Panic (fade out all)   Esc").clicked() {
                    self.panic();
                    ui.close();
                }
                if ui.button("Stop all sounds").clicked() {
                    self.stop_all_sounds();
                    ui.close();
                }
                if ui.button("Reset master to 80%").clicked() {
                    self.set_master(theme::MASTER_DEFAULT);
                    ui.close();
                }
            });

            ui.menu_button("Phone", |ui| {
                if ui.button("Connect over USB...").clicked() {
                    self.open_usb();
                    ui.close();
                }
                if ui.button("Pair Wi-Fi / WebUI / QR...").clicked() {
                    self.open_pair();
                    ui.close();
                }
            });

            if ui.available_width() > 360.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        Label::new(
                            RichText::new("Right-click scenes & pads to rename, edit or rearrange")
                                .size(10.0)
                                .color(DIM2),
                        )
                        .truncate(),
                    );
                });
            }
        });
    }

    fn action_toolbar(&mut self, ui: &mut Ui) {
        let usb_active = self.usb_snapshot.active_count();
        let usb_devices = self.usb_snapshot.devices.len();
        let active_playing = self.engine.active_count();

        ui.horizontal_wrapped(|ui| {
            if ui.add(small_primary_button("+ Scene")).clicked() {
                self.open_scene_editor(None);
            }
            if ui
                .add_enabled(
                    !self.importing,
                    small_button(if self.importing {
                        "Importing..."
                    } else {
                        "Import .zip"
                    }),
                )
                .clicked()
            {
                self.pick_zip_files();
            }
            if ui.add(small_button("Refresh")).clicked() {
                self.net.refresh_library();
                self.show_toast("Refreshing library...", false);
            }
            if ui.add(small_button("Open folder")).clicked() {
                self.net.reveal();
            }

            let usb_text = if usb_active > 0 {
                format!("USB: {usb_active} linked")
            } else if usb_devices > 0 {
                format!("USB ({usb_devices})")
            } else {
                "USB Phone".to_string()
            };
            let usb_btn = Button::new(
                RichText::new(usb_text).size(11.0).color(if usb_active > 0 {
                    GREEN
                } else if usb_devices > 0 {
                    AMBER
                } else {
                    TEXT
                }),
            )
            .fill(if usb_active > 0 { GREEN_BG } else { BTN_BG })
            .stroke(Stroke::new(
                1.0,
                if usb_active > 0 { GREEN_BORDER } else { LINE2 },
            ))
            .min_size(Vec2::new(0.0, 26.0));
            if ui.add(usb_btn).clicked() {
                self.open_usb();
            }

            let pair_btn = Button::new(RichText::new("Phone / WebUI").size(11.0).strong().color(AMBER))
                .fill(AMBER_CHIP_BG)
                .stroke(Stroke::new(1.0, AMBER_CHIP_BORDER))
                .min_size(Vec2::new(0.0, 26.0));
            if ui.add(pair_btn).clicked() {
                self.open_pair();
            }

            if active_playing > 0 {
                let stop_btn = Button::new(
                    RichText::new(format!("Stop all ({active_playing})"))
                        .size(11.0)
                        .color(RED_SOFT),
                )
                .fill(RED_BG_DEEP)
                .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                .min_size(Vec2::new(0.0, 26.0));
                if ui.add(stop_btn).clicked() {
                    self.stop_all_sounds();
                }
            }
        });
    }

    // ---- UI: top bar --------------------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui) {
        let next_name = match self.next_scene_target() {
            Some(index) => self.scenes[index].name.clone(),
            None => {
                if self.scenes.is_empty() {
                    "-".to_string()
                } else {
                    "END".to_string()
                }
            }
        };
        let (load_text, load_color) = self.load_status();
        let mixer_label = if !self.connected {
            "remote offline".to_string()
        } else if self.mixers == 0 {
            "no mixers".to_string()
        } else if self.mixers == 1 {
            "1 mixer".to_string()
        } else {
            format!("{} mixers", self.mixers)
        };
        let dot_color = if self.connected { GREEN } else { AMBER };
        if self
            .go_flash
            .map(|at| at.elapsed() > Duration::from_millis(360))
            .unwrap_or(false)
        {
            self.go_flash = None;
        }
        let flash = self
            .go_flash
            .map(|at| (at.elapsed().as_secs_f32() / 0.36).clamp(0.0, 1.0));

        ui.horizontal_wrapped(|ui| {
            ui.set_row_height(48.0);
            brand_logo(ui);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.add(Label::new(
                    RichText::new("SOUNDY").strong().size(15.5).color(TEXT),
                ));
                ui.add(Label::new(
                    RichText::new("SHOW CONTROL").size(8.5).color(DIM2),
                ));
            });
            ui.add_space(6.0);

            let (go_rect, go_resp) = ui.allocate_exact_size(Vec2::new(144.0, 46.0), Sense::click());
            let go_fill = if go_resp.is_pointer_button_down_on() {
                AMBER_DOWN
            } else if go_resp.hovered() {
                AMBER_HOVER
            } else {
                AMBER
            };
            let painter = ui.painter();
            painter.rect_filled(go_rect, CornerRadius::same(theme::RADIUS_CARD), go_fill);
            if let Some(progress) = flash {
                let spread = 2.0 + progress * 10.0;
                let alpha = ((1.0 - progress) * 120.0) as u8;
                painter.rect_stroke(
                    go_rect.expand(spread),
                    CornerRadius::same(theme::RADIUS_PANEL),
                    Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 180, 84, alpha)),
                    StrokeKind::Inside,
                );
            }
            let text_painter = painter.with_clip_rect(go_rect.shrink(6.0));
            text_painter.text(
                egui::pos2(go_rect.center().x, go_rect.top() + 6.0),
                Align2::CENTER_TOP,
                "NEXT",
                FontId::proportional(17.5),
                AMBER_DARK,
            );
            text_painter.text(
                egui::pos2(go_rect.center().x, go_rect.top() + 28.0),
                Align2::CENTER_TOP,
                shorten(&next_name, 18),
                FontId::proportional(10.0),
                AMBER_SUB,
            );
            if go_resp.clicked() {
                self.next_scene();
            }

            if secondary_button(ui, "Prev").clicked() {
                self.previous_scene();
            }
            let panic_button = Button::new(
                RichText::new("PANIC  Esc")
                    .size(11.5)
                    .strong()
                    .color(RED_SOFT),
            )
            .fill(RED_BG)
            .stroke(Stroke::new(1.0, RED_BORDER))
            .min_size(Vec2::new(0.0, 36.0));
            if ui.add(panic_button).clicked() {
                self.panic();
            }

            ui.add_space(4.0);
            ui.add(Label::new(RichText::new("MASTER").size(10.0).strong().color(DIM)));
            let mut master = self.master.clamp(0.0, 1.0);
            let fader_w = if ui.available_width() > 360.0 {
                138.0
            } else {
                110.0
            };
            if studio_fader(ui, &mut master, 0.0..=1.0, None, AMBER, fader_w, 28.0).changed() {
                self.set_master(master);
            }
            ui.add(Label::new(
                RichText::new(format!("{}%", (self.master * 100.0).round() as i32))
                    .size(11.5)
                    .strong()
                    .color(AMBER),
            ));

            // Push status chips right only if ample horizontal room remains so they never collide.
            let est_chips_w = 210.0;
            if ui.available_width() > est_chips_w + 12.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    status_chip(ui, dot_color, &mixer_label);
                    status_chip_with_color(ui, load_color, &load_text);
                });
            } else {
                status_chip_with_color(ui, load_color, &load_text);
                status_chip(ui, dot_color, &mixer_label);
            }
        });
    }

    // ---- UI: scenes panel ---------------------------------------------------

    fn scenes_panel(&mut self, ui: &mut Ui) {
        let full = ui.available_size();
        let inner = Vec2::new((full.x - 24.0).max(160.0), (full.y - 24.0).max(140.0));
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(theme::RADIUS_PANEL))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);
                let mut new_scene = false;
                let mut import = false;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.importing,
                                small_button(if self.importing {
                                    "Importing..."
                                } else {
                                    "Import .zip"
                                }),
                            )
                            .clicked()
                        {
                            import = true;
                        }
                        if ui.add(small_primary_button("+ Scene")).clicked() {
                            new_scene = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Label::new(RichText::new("SCENES").size(10.5).strong().color(DIM))
                                    .truncate(),
                            );
                        });
                    });
                });
                ui.add_space(4.0);

                let position = match &self.scene_id {
                    None => "ALL SOUNDS".to_string(),
                    Some(id) => match self.scenes.iter().position(|scene| &scene.id == id) {
                        Some(index) => format!("SCENE {}/{}", index + 1, self.scenes.len()),
                        None => "NO SCENES".to_string(),
                    },
                };
                ui.horizontal(|ui| {
                    amber_chip(ui, &position);
                    if let Some(next_index) = self.next_scene_target() {
                        ui.add(
                            Label::new(
                                RichText::new(format!(
                                    "NEXT: {}",
                                    self.scenes[next_index].name
                                ))
                                .size(9.5)
                                .color(DIM2),
                            )
                            .truncate(),
                        );
                    } else if !self.scenes.is_empty() {
                        ui.add(Label::new(RichText::new("NEXT: END").size(9.5).color(DIM2)));
                    }
                });
                ui.add_space(6.0);

                let live_ids: HashSet<String> = self
                    .engine
                    .list()
                    .iter()
                    .map(|inst| inst.track_id.clone())
                    .collect();
                let any_live = !live_ids.is_empty();

                let mut clicked_scene: Option<Option<String>> = None;
                let mut action: Option<SceneRowAction> = None;
                let mut ctx_action: Option<SceneContextAction> = None;
                let scenes_snapshot = self.scenes.clone();
                let library = self.library.clone();
                let has_custom_order = !self.track_config.order.is_empty();

                let footer_reserve = 42.0;
                let scroll_h = (ui.available_height() - footer_reserve).max(60.0);
                ScrollArea::vertical()
                    .id_salt("scenes_scroll")
                    .max_height(scroll_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if scenes_snapshot.is_empty() {
                            ui.add_space(8.0);
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "No scenes yet. Create one with + Scene, or import a .zip whose folders become scenes.",
                                    )
                                    .size(11.5)
                                    .color(DIM2),
                                )
                                .wrap(),
                            );
                        } else {
                            let all_active = self.scene_id.is_none();
                            let all_row = scene_row(
                                ui,
                                "ALL",
                                "All sounds",
                                &format!(
                                    "{} sound{}{}",
                                    library.len(),
                                    if library.len() == 1 { "" } else { "s" },
                                    if any_live { " - playing" } else { "" }
                                ),
                                all_active,
                                any_live,
                                None,
                            );
                            if all_row.select {
                                clicked_scene = Some(None);
                            }
                            all_row.row_response.container_context_menu(|ui| {
                                if ui.button("Show all sounds").clicked() {
                                    ctx_action = Some(SceneContextAction::Select(None));
                                    ui.close();
                                }
                                if ui.button("New scene...").clicked() {
                                    ctx_action = Some(SceneContextAction::NewScene);
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(has_custom_order, Button::new("Reset sound order"))
                                    .clicked()
                                {
                                    ctx_action = Some(SceneContextAction::ResetSoundOrder);
                                    ui.close();
                                }
                            });
                            for (index, scene) in scenes_snapshot.iter().enumerate() {
                                let active = self.scene_id.as_deref() == Some(scene.id.as_str());
                                let count = scene
                                    .tracks
                                    .iter()
                                    .filter(|id| self.track_index.contains_key(id.as_str()))
                                    .count();
                                let playing = scene
                                    .tracks
                                    .iter()
                                    .any(|id| live_ids.contains(id.as_str()));
                                let is_first = index == 0;
                                let is_last = index + 1 == scenes_snapshot.len();
                                let row = scene_row(
                                    ui,
                                    &(index + 1).to_string(),
                                    &scene.name,
                                    &format!(
                                        "{} sound{}{}",
                                        count,
                                        if count == 1 { "" } else { "s" },
                                        if playing { " - playing" } else { "" }
                                    ),
                                    active,
                                    playing,
                                    Some((is_first, is_last)),
                                );
                                if row.select {
                                    clicked_scene = Some(Some(scene.id.clone()));
                                }
                                if let Some(act) = row.action {
                                    action = Some(SceneRowAction {
                                        scene: scene.clone(),
                                        kind: act,
                                    });
                                }
                                row.row_response.container_context_menu(|ui| {
                                    if ui.button("Select scene").clicked() {
                                        ctx_action =
                                            Some(SceneContextAction::Select(Some(scene.id.clone())));
                                        ui.close();
                                    }
                                    if ui.button("Rename scene...").clicked() {
                                        ctx_action = Some(SceneContextAction::Rename(scene.clone()));
                                        ui.close();
                                    }
                                    if ui.button("Edit sounds & order...").clicked() {
                                        ctx_action = Some(SceneContextAction::Edit(scene.clone()));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.add_enabled(!is_first, Button::new("Move up")).clicked() {
                                        ctx_action = Some(SceneContextAction::Move(
                                            scene.id.clone(),
                                            -1,
                                            None,
                                        ));
                                        ui.close();
                                    }
                                    if ui.add_enabled(!is_last, Button::new("Move down")).clicked()
                                    {
                                        ctx_action = Some(SceneContextAction::Move(
                                            scene.id.clone(),
                                            1,
                                            None,
                                        ));
                                        ui.close();
                                    }
                                    if ui
                                        .add_enabled(!is_first, Button::new("Move to top"))
                                        .clicked()
                                    {
                                        ctx_action = Some(SceneContextAction::Move(
                                            scene.id.clone(),
                                            0,
                                            Some(true),
                                        ));
                                        ui.close();
                                    }
                                    if ui
                                        .add_enabled(!is_last, Button::new("Move to bottom"))
                                        .clicked()
                                    {
                                        ctx_action = Some(SceneContextAction::Move(
                                            scene.id.clone(),
                                            0,
                                            Some(false),
                                        ));
                                        ui.close();
                                    }
                                    if ui.button("Duplicate scene").clicked() {
                                        ctx_action =
                                            Some(SceneContextAction::Duplicate(scene.clone()));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui
                                        .button(
                                            RichText::new("Delete scene...").color(RED_SOFT),
                                        )
                                        .clicked()
                                    {
                                        ctx_action = Some(SceneContextAction::Delete(scene.clone()));
                                        ui.close();
                                    }
                                });
                            }
                        }
                    });

                if let Some(select) = clicked_scene {
                    self.select_scene(select);
                }
                if let Some(action) = action {
                    match action.kind {
                        RowActionKind::Up => self.move_scene(&action.scene.id, -1),
                        RowActionKind::Down => self.move_scene(&action.scene.id, 1),
                        RowActionKind::Edit => self.open_scene_editor(Some(&action.scene)),
                        RowActionKind::Delete => self.confirm_delete = Some(action.scene),
                    }
                }
                if let Some(act) = ctx_action {
                    match act {
                        SceneContextAction::Select(id) => self.select_scene(id),
                        SceneContextAction::Rename(scene) => self.open_rename_scene(&scene),
                        SceneContextAction::Edit(scene) => self.open_scene_editor(Some(&scene)),
                        SceneContextAction::Move(id, delta, None) => self.move_scene(&id, delta),
                        SceneContextAction::Move(id, _, Some(top)) => {
                            self.move_scene_extreme(&id, top)
                        }
                        SceneContextAction::Duplicate(scene) => self.duplicate_scene(&scene),
                        SceneContextAction::Delete(scene) => self.confirm_delete = Some(scene),
                        SceneContextAction::NewScene => self.open_scene_editor(None),
                        SceneContextAction::ResetSoundOrder => self.reset_library_order(),
                    }
                }

                ui.add_space(4.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(format!(
                                    "{} scene{} - {} sound{}",
                                    self.scenes.len(),
                                    if self.scenes.len() == 1 { "" } else { "s" },
                                    self.library.len(),
                                    if self.library.len() == 1 { "" } else { "s" }
                                ))
                                .size(10.0)
                                .color(DIM2),
                            )
                            .truncate(),
                        );
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let stop = Button::new(
                                RichText::new("Stop all")
                                    .size(11.0)
                                    .color(RED_SOFT),
                            )
                            .fill(RED_BG_DEEP)
                            .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                            .small();
                            if ui.add(stop).clicked() {
                                self.stop_all_sounds();
                            }
                        });
                    });
                });

                if new_scene {
                    self.open_scene_editor(None);
                }
                if import {
                    self.pick_zip_files();
                }
            });
    }

    // ---- UI: pads panel -----------------------------------------------------

    fn pads_panel(&mut self, ui: &mut Ui) {
        let full = ui.available_size();
        let inner = Vec2::new((full.x - 24.0).max(160.0), (full.y - 24.0).max(140.0));
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(theme::RADIUS_PANEL))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);

                let scene_label = self.active_scene_label();
                let active_scene = self.active_scene().cloned();
                let scene_sounds = match &active_scene {
                    Some(scene) => scene
                        .tracks
                        .iter()
                        .filter_map(|id| self.track_index.get(id).cloned())
                        .collect::<Vec<_>>(),
                    None => self.ordered_library(),
                };
                let query = self.pad_search.trim().to_lowercase();
                let filtered: Vec<Track> = scene_sounds
                    .iter()
                    .filter(|track| {
                        if query.is_empty() {
                            true
                        } else {
                            format!("{} {}", track.name, track.folder)
                                .to_lowercase()
                                .contains(&query)
                        }
                    })
                    .cloned()
                    .collect();

                let mut import_clicked = false;
                let mut reveal_clicked = false;
                let mut edit_clicked = false;
                let mut new_scene_clicked = false;
                let mut seed_clicked = false;
                let mut show_all_clicked = false;
                let mut clear_search_clicked = false;

                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(small_button("Open folder")).clicked() {
                            reveal_clicked = true;
                        }
                        ui.add(Label::new(
                            RichText::new(format!(
                                "{} sound{}",
                                filtered.len(),
                                if filtered.len() == 1 { "" } else { "s" }
                            ))
                            .size(10.0)
                            .color(DIM2),
                        ));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(
                                RichText::new("PADS").size(10.5).strong().color(DIM),
                            ));
                            amber_chip(ui, &scene_label);
                        });
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let edit_enabled = active_scene.is_some();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let edit_resp = ui
                            .add_enabled(edit_enabled, small_button("Edit sounds"))
                            .on_hover_text(if edit_enabled {
                                "Choose which sounds are in this scene"
                            } else {
                                "Select a scene first"
                            })
                            .on_disabled_hover_text("Select a scene first");
                        if edit_resp.clicked() {
                            edit_clicked = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let w = (ui.available_width() - 4.0).max(60.0);
                            ui.add(
                                TextEdit::singleline(&mut self.pad_search)
                                    .hint_text("Filter sounds...")
                                    .desired_width(w),
                            );
                        });
                    });
                });
                ui.add_space(8.0);

                if self.library.is_empty() {
                    if !self.connected {
                        centered_message(
                            ui,
                            "Connecting...",
                            "Waiting for the Soundy server to come online.",
                        );
                    } else {
                        ui.add_space(28.0);
                        ui.vertical_centered(|ui| {
                            ui.add(Label::new(
                                RichText::new("No sounds yet.").strong().size(15.0).color(TEXT),
                            ));
                            ui.add_space(4.0);
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "Drop a .zip here, import one, or copy audio files into the library folder.",
                                    )
                                    .size(12.0)
                                    .color(DIM),
                                )
                                .wrap(),
                            );
                            ui.add_space(10.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui.add(primary_button("Import .zip")).clicked() {
                                    import_clicked = true;
                                }
                                if secondary_button(ui, "Open library folder").clicked() {
                                    reveal_clicked = true;
                                }
                            });
                            if let Some(info) = &self.info {
                                ui.add_space(8.0);
                                ui.add(
                                    Label::new(
                                        RichText::new(&info.library_dir).size(10.0).color(DIM2),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    }
                } else {
                    if self.scenes_loaded && self.scenes.is_empty() {
                        Frame::new()
                            .fill(PANEL2)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(Label::new(
                                    RichText::new("No scenes yet.").strong().size(12.5).color(TEXT),
                                ));
                                ui.add(Label::new(
                                    RichText::new(
                                        "Scenes are your ordered cue list. Create one and pick its sounds, or import a .zip - each subfolder becomes a scene.",
                                    )
                                    .size(11.0)
                                    .color(DIM),
                                ).wrap());
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.add(primary_button("+ New scene")).clicked() {
                                        new_scene_clicked = true;
                                    }
                                    if ui.add(small_button("Import .zip")).clicked() {
                                        import_clicked = true;
                                    }
                                    if ui.add(small_button("Use library folders")).clicked() {
                                        seed_clicked = true;
                                    }
                                });
                            });
                        ui.add_space(8.0);
                    }

                    let live_ids: HashSet<String> = self
                        .engine
                        .list()
                        .iter()
                        .map(|inst| inst.track_id.clone())
                        .collect();
                    let pads: Vec<PadView> = filtered
                        .iter()
                        .map(|track| {
                            let (status, duration) = match self.decoded.get(&track.id) {
                                Some(DecodedSlot::Ready { modified, decoded })
                                    if *modified == track.modified =>
                                {
                                    (PadStatus::Ready, decoded.duration)
                                }
                                Some(DecodedSlot::Error { modified, .. })
                                    if *modified == track.modified =>
                                {
                                    (PadStatus::Error, 0.0)
                                }
                                _ => (PadStatus::Loading, 0.0),
                            };
                            PadView {
                                track: track.clone(),
                                status,
                                playing: live_ids.contains(&track.id),
                                duration,
                                defaults: self
                                    .track_config
                                    .settings
                                    .get(&track.id)
                                    .cloned()
                                    .unwrap_or_default(),
                            }
                        })
                        .collect();

                    if pads.is_empty() {
                        if !query.is_empty() {
                            centered_message(
                                ui,
                                "Nothing matches",
                                &format!(
                                    "Nothing matches \"{}\" in {}.",
                                    self.pad_search.trim(),
                                    scene_label
                                ),
                            );
                            ui.vertical_centered(|ui| {
                                if ui.add(small_button("Clear filter")).clicked() {
                                    clear_search_clicked = true;
                                }
                            });
                        } else {
                            centered_message(
                                ui,
                                "No sounds in this scene",
                                "Add sounds to this scene, or switch to All sounds.",
                            );
                            ui.vertical_centered(|ui| {
                                if ui.add(small_button("Show all sounds")).clicked() {
                                    show_all_clicked = true;
                                }
                            });
                        }
                    } else {
                        let gap = 8.0;
                        let mut clicked_pad: Option<usize> = None;
                        let mut pad_action: Option<PadContextAction> = None;
                        let scenes_list = self.scenes.clone();
                        let active_scene_id = active_scene.as_ref().map(|s| s.id.clone());
                        let active_scene_name = active_scene.as_ref().map(|s| s.name.clone());
                        let can_reorder = query.is_empty();
                        let has_custom_order = !self.track_config.order.is_empty();
                        let total_pads = pads.len();
                        let scroll_h = ui.available_height().max(60.0);
                        ScrollArea::vertical()
                            .id_salt("pads_scroll")
                            .max_height(scroll_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let available = (ui.available_width() - 8.0).max(110.0);
                                let min_pad = 148.0;
                                let cols = (((available + gap) / (min_pad + gap)).floor() as usize).max(1);
                                let pad_w = ((available - gap * (cols as f32 - 1.0)) / cols as f32).max(100.0);
                                Grid::new("pads_grid")
                                    .num_columns(cols)
                                    .spacing(Vec2::new(gap, gap))
                                    .show(ui, |ui| {
                                        for (index, pad) in pads.iter().enumerate() {
                                            let resp = pad_cell(ui, pad, pad_w);
                                            if resp.clicked() {
                                                clicked_pad = Some(index);
                                            }
                                            let track = pad.track.clone();
                                            let is_playing = pad.playing;
                                            let is_first = index == 0;
                                            let is_last = index + 1 == total_pads;
                                            resp.context_menu(|ui| {
                                                if is_playing {
                                                    if ui.button("Stop sound").clicked() {
                                                        pad_action = Some(PadContextAction::Stop(
                                                            track.id.clone(),
                                                        ));
                                                        ui.close();
                                                    }
                                                } else if ui.button("Play sound").clicked() {
                                                    pad_action = Some(PadContextAction::Play(
                                                        track.id.clone(),
                                                    ));
                                                    ui.close();
                                                }
                                                if ui.button("Play looping").clicked() {
                                                    pad_action = Some(PadContextAction::PlayLoop(
                                                        track.id.clone(),
                                                    ));
                                                    ui.close();
                                                }
                                                ui.separator();
                                                if ui.button("Rename sound...").clicked() {
                                                    pad_action = Some(PadContextAction::Rename(
                                                        track.clone(),
                                                    ));
                                                    ui.close();
                                                }
                                                if ui.button("Edit sound & scenes...").clicked() {
                                                    pad_action = Some(PadContextAction::Edit(
                                                        track.clone(),
                                                    ));
                                                    ui.close();
                                                }
                                                ui.menu_button("Rearrange", |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            can_reorder && !is_first,
                                                            Button::new("Move earlier"),
                                                        )
                                                        .clicked()
                                                    {
                                                        pad_action = Some(PadContextAction::Move(
                                                            track.id.clone(),
                                                            -1,
                                                            None,
                                                        ));
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            can_reorder && !is_last,
                                                            Button::new("Move later"),
                                                        )
                                                        .clicked()
                                                    {
                                                        pad_action = Some(PadContextAction::Move(
                                                            track.id.clone(),
                                                            1,
                                                            None,
                                                        ));
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            can_reorder && !is_first,
                                                            Button::new("Move to start"),
                                                        )
                                                        .clicked()
                                                    {
                                                        pad_action = Some(PadContextAction::Move(
                                                            track.id.clone(),
                                                            0,
                                                            Some(true),
                                                        ));
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            can_reorder && !is_last,
                                                            Button::new("Move to end"),
                                                        )
                                                        .clicked()
                                                    {
                                                        pad_action = Some(PadContextAction::Move(
                                                            track.id.clone(),
                                                            0,
                                                            Some(false),
                                                        ));
                                                        ui.close();
                                                    }
                                                    if active_scene_id.is_none() {
                                                        ui.separator();
                                                        if ui
                                                            .add_enabled(
                                                                has_custom_order,
                                                                Button::new(
                                                                    "Reset alphabetical order",
                                                                ),
                                                            )
                                                            .clicked()
                                                        {
                                                            pad_action =
                                                                Some(PadContextAction::ResetOrder);
                                                            ui.close();
                                                        }
                                                    }
                                                });
                                                if !scenes_list.is_empty() {
                                                    ui.menu_button("Scenes", |ui| {
                                                        for scene in &scenes_list {
                                                            let mut in_scene = scene
                                                                .tracks
                                                                .iter()
                                                                .any(|id| id == &track.id);
                                                            if ui
                                                                .checkbox(&mut in_scene, &scene.name)
                                                                .changed()
                                                            {
                                                                pad_action = Some(
                                                                    PadContextAction::ToggleScene(
                                                                        track.id.clone(),
                                                                        scene.id.clone(),
                                                                    ),
                                                                );
                                                                ui.close();
                                                            }
                                                        }
                                                    });
                                                }
                                                if let (Some(sid), Some(sname)) =
                                                    (&active_scene_id, &active_scene_name)
                                                {
                                                    if ui
                                                        .button(format!("Remove from \"{sname}\""))
                                                        .clicked()
                                                    {
                                                        pad_action = Some(
                                                            PadContextAction::RemoveFromScene(
                                                                track.id.clone(),
                                                                sid.clone(),
                                                            ),
                                                        );
                                                        ui.close();
                                                    }
                                                }
                                                ui.separator();
                                                if ui.button("Open library folder").clicked() {
                                                    pad_action = Some(PadContextAction::Reveal);
                                                    ui.close();
                                                }
                                                if ui
                                                    .button(
                                                        RichText::new("Delete sound...")
                                                            .color(RED_SOFT),
                                                    )
                                                    .clicked()
                                                {
                                                    pad_action = Some(PadContextAction::Delete(
                                                        track.clone(),
                                                    ));
                                                    ui.close();
                                                }
                                            });
                                            if (index + 1) % cols == 0 {
                                                ui.end_row();
                                            }
                                        }
                                    });
                            });
                        if let Some(index) = clicked_pad {
                            let track_id = pads[index].track.id.clone();
                            self.toggle_pad(&track_id);
                        }
                        if let Some(act) = pad_action {
                            match act {
                                PadContextAction::Play(id) => self.play_track(&id, None),
                                PadContextAction::PlayLoop(id) => self.play_track(&id, Some(true)),
                                PadContextAction::Stop(id) => {
                                    self.engine.stop_track(&id, 0.05);
                                    self.request_state();
                                }
                                PadContextAction::Rename(track) => self.open_rename_sound(&track),
                                PadContextAction::Edit(track) => self.open_edit_sound(&track),
                                PadContextAction::Move(id, delta, ext) => {
                                    self.move_pad(&id, delta, ext);
                                }
                                PadContextAction::ResetOrder => self.reset_library_order(),
                                PadContextAction::ToggleScene(tid, sid) => {
                                    self.toggle_track_in_scene(&tid, &sid);
                                }
                                PadContextAction::RemoveFromScene(tid, sid) => {
                                    self.toggle_track_in_scene(&tid, &sid);
                                }
                                PadContextAction::Reveal => self.net.reveal(),
                                PadContextAction::Delete(track) => {
                                    self.confirm_delete_track = Some(track);
                                }
                            }
                        }
                    }
                }

                if reveal_clicked {
                    self.net.reveal();
                }
                if import_clicked {
                    self.pick_zip_files();
                }
                if edit_clicked {
                    if let Some(scene) = self.active_scene().cloned() {
                        self.open_scene_editor(Some(&scene));
                    }
                }
                if new_scene_clicked {
                    self.open_scene_editor(None);
                }
                if seed_clicked {
                    self.seed_scenes_from_folders();
                }
                if show_all_clicked {
                    self.pad_search.clear();
                    self.select_scene(None);
                }
                if clear_search_clicked {
                    self.pad_search.clear();
                }
            });
    }

    // ---- UI: Now Playing panel ---------------------------------------------

    fn playing_panel(&mut self, ui: &mut Ui) {
        let full = ui.available_size();
        let inner = Vec2::new((full.x - 24.0).max(160.0), (full.y - 24.0).max(140.0));
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(theme::RADIUS_PANEL))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);
                let count = self.engine.active_count();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if count > 0 {
                            ui.add(Label::new(
                                RichText::new(format!("{count} live"))
                                    .size(10.0)
                                    .strong()
                                    .color(AMBER),
                            ));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(
                                RichText::new("NOW PLAYING").size(10.5).strong().color(DIM),
                            ));
                        });
                    });
                });
                ui.add_space(8.0);

                let rows: Vec<LiveRow> = self
                    .engine
                    .list()
                    .iter()
                    .map(|inst| LiveRow {
                        iid: inst.iid,
                        track_id: inst.track_id.clone(),
                        name: inst.name.clone(),
                        scene: inst.scene.clone(),
                        gain: inst.gain,
                        muted: inst.muted,
                        looping: inst.looping,
                        duration: inst.duration,
                        pos: self.engine.position(inst.iid),
                    })
                    .collect();

                if rows.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.add(Label::new(
                            RichText::new("Nothing playing.").size(12.5).color(DIM),
                        ));
                        ui.add(
                            Label::new(
                                RichText::new("Sounds you trigger show up here.")
                                    .size(10.5)
                                    .color(DIM2),
                            )
                            .wrap(),
                        );
                    });
                } else {
                    let mut actions: Vec<LiveAction> = Vec::new();
                    let scroll_h = ui.available_height().max(60.0);
                    ScrollArea::vertical()
                        .id_salt("playing_scroll")
                        .max_height(scroll_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for row in &rows {
                                let card = Frame::new()
                                    .fill(PANEL2)
                                    .stroke(Stroke::new(
                                        1.0,
                                        if row.muted { AMBER_CHIP_BORDER } else { LINE },
                                    ))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if let Some(scene) = &row.scene {
                                                        let max_tag = (ui.available_width() * 0.4)
                                                            .clamp(54.0, 110.0);
                                                        ui.scope(|ui| {
                                                            ui.set_max_width(max_tag);
                                                            amber_chip(ui, scene);
                                                        });
                                                    }
                                                    ui.with_layout(
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            ui.add(
                                                                Label::new(
                                                                    RichText::new(&row.name)
                                                                        .size(12.5)
                                                                        .strong()
                                                                        .color(TEXT),
                                                                )
                                                                .truncate(),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        let ratio = if row.duration > 0.0 {
                                            (row.pos / row.duration).clamp(0.0, 1.0)
                                        } else {
                                            0.0
                                        };
                                        let (bar_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), 5.0),
                                            Sense::hover(),
                                        );
                                        let painter = ui.painter();
                                        painter.rect_filled(
                                            bar_rect,
                                            CornerRadius::same(3),
                                            INPUT_BG,
                                        );
                                        if ratio > 0.0 {
                                            let width = bar_rect.width() * ratio;
                                            let fill = egui::Rect::from_min_size(
                                                bar_rect.min,
                                                Vec2::new(width.max(2.0), bar_rect.height()),
                                            );
                                            painter.rect_filled(
                                                fill,
                                                CornerRadius::same(3),
                                                AMBER,
                                            );
                                        }
                                        ui.add_space(3.0);
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.add(Label::new(
                                                        RichText::new(if row.looping {
                                                            "LOOP"
                                                        } else {
                                                            "ONE-SHOT"
                                                        })
                                                        .size(9.5)
                                                        .strong()
                                                        .color(if row.looping { AMBER } else { DIM2 }),
                                                    ));
                                                    ui.with_layout(
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            ui.add(Label::new(
                                                                RichText::new(format!(
                                                                    "{} / {}",
                                                                    fmt_time(row.pos),
                                                                    fmt_time(row.duration)
                                                                ))
                                                                .size(9.5)
                                                                .color(DIM),
                                                            ));
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(5.0);
                                        let mut gain = row.gain.clamp(0.0, theme::TRACK_GAIN_MAX);
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let pct_lbl = if row.muted {
                                                        format!(
                                                            "MUTED ({}%)",
                                                            (gain * 100.0).round() as i32
                                                        )
                                                    } else {
                                                        format!("{}%", (gain * 100.0).round() as i32)
                                                    };
                                                    ui.add(Label::new(
                                                        RichText::new(pct_lbl)
                                                            .size(10.5)
                                                            .strong()
                                                            .color(if row.muted { AMBER } else { TEXT }),
                                                    ));
                                                    ui.with_layout(
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            ui.add(Label::new(
                                                                RichText::new("VOLUME")
                                                                    .size(9.5)
                                                                    .strong()
                                                                    .color(DIM2),
                                                            ));
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(3.0);
                                        let fader_w = ui.available_width();
                                        let fader_color =
                                            if row.muted { AMBER_CHIP_BORDER } else { AMBER };
                                        if studio_fader(
                                            ui,
                                            &mut gain,
                                            0.0..=theme::TRACK_GAIN_MAX,
                                            Some(1.0),
                                            fader_color,
                                            fader_w,
                                            26.0,
                                        )
                                        .changed()
                                        {
                                            actions.push(LiveAction::Gain(row.iid, gain));
                                        }
                                        ui.add_space(5.0);
                                        let gap = 6.0;
                                        let btn_w = ((ui.available_width() - gap * 2.0) / 3.0).max(52.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            let mute_btn = if row.muted {
                                                Button::new(
                                                    RichText::new("UNMUTE")
                                                        .size(10.5)
                                                        .strong()
                                                        .color(AMBER_DARK),
                                                )
                                                .fill(AMBER)
                                                .stroke(Stroke::NONE)
                                            } else {
                                                Button::new(
                                                    RichText::new("MUTE").size(10.5).color(TEXT),
                                                )
                                                .fill(BTN_BG)
                                                .stroke(Stroke::new(1.0, LINE2))
                                            }
                                            .min_size(Vec2::new(btn_w, 26.0));
                                            if ui.add(mute_btn).clicked() {
                                                actions.push(LiveAction::Mute(row.iid, !row.muted));
                                            }

                                            let loop_btn = Button::new(
                                                RichText::new(if row.looping {
                                                    "LOOP"
                                                } else {
                                                    "ONE-SHOT"
                                                })
                                                .size(10.5)
                                                .color(if row.looping { AMBER } else { TEXT }),
                                            )
                                            .fill(if row.looping { AMBER_CHIP_BG } else { BTN_BG })
                                            .stroke(Stroke::new(
                                                1.0,
                                                if row.looping { AMBER_CHIP_BORDER } else { LINE2 },
                                            ))
                                            .min_size(Vec2::new(btn_w, 26.0));
                                            if ui.add(loop_btn).clicked() {
                                                actions.push(LiveAction::Loop(row.iid, !row.looping));
                                            }

                                            let stop_btn = Button::new(
                                                RichText::new("STOP")
                                                    .size(10.5)
                                                    .strong()
                                                    .color(RED_SOFT),
                                            )
                                            .fill(RED_BG_DEEP)
                                            .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                                            .min_size(Vec2::new(btn_w, 26.0));
                                            if ui.add(stop_btn).clicked() {
                                                actions.push(LiveAction::Stop(row.iid));
                                            }
                                        });
                                    });
                                card.response.container_context_menu(|ui| {
                                    if ui
                                        .button(if row.muted { "Unmute" } else { "Mute" })
                                        .clicked()
                                    {
                                        actions.push(LiveAction::Mute(row.iid, !row.muted));
                                        ui.close();
                                    }
                                    if ui
                                        .button(if row.looping {
                                            "Switch to One-shot"
                                        } else {
                                            "Switch to Loop"
                                        })
                                        .clicked()
                                    {
                                        actions.push(LiveAction::Loop(row.iid, !row.looping));
                                        ui.close();
                                    }
                                    if ui.button("Reset volume to 100%").clicked() {
                                        actions.push(LiveAction::Gain(row.iid, 1.0));
                                        ui.close();
                                    }
                                    if ui.button("Edit sound...").clicked() {
                                        actions.push(LiveAction::EditTrack(row.track_id.clone()));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button(RichText::new("Stop").color(RED_SOFT)).clicked() {
                                        actions.push(LiveAction::Stop(row.iid));
                                        ui.close();
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        });
                    if !actions.is_empty() {
                        for action in actions {
                            match action {
                                LiveAction::Gain(iid, value) => {
                                    if self.engine.set_gain(iid, value) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::Mute(iid, value) => {
                                    if self.engine.set_muted(iid, value) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::Loop(iid, value) => {
                                    if self.engine.set_loop(iid, value) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::Stop(iid) => {
                                    if self.engine.stop(iid, 0.08) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::EditTrack(track_id) => {
                                    if let Some(track) = self.track_index.get(&track_id).cloned() {
                                        self.open_edit_sound(&track);
                                    }
                                }
                            }
                        }
                    }
                }
            });
    }

    // ---- Modals / overlays --------------------------------------------------

    fn scene_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.editor.take() else {
            return;
        };
        let is_edit = editor.scene_id.is_some();
        let mut closed = false;
        let mut submit = false;
        let mut delete = false;

        let tracks = self.ordered_library();
        let query = editor.filter.trim().to_lowercase();
        let visible: Vec<Track> = tracks
            .iter()
            .filter(|track| {
                query.is_empty()
                    || format!("{} {}", track.name, track.folder)
                        .to_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect();

        let (modal_w, modal_h) = modal_bounds(ctx, 500.0);
        let modal = egui::Modal::new(egui::Id::unique("scene_editor")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.add(Label::new(
                RichText::new(if is_edit { "Edit scene" } else { "New scene" })
                    .size(16.0)
                    .strong()
                    .color(TEXT),
            ));
            ui.add_space(8.0);
            ui.add(Label::new(
                RichText::new("Scene name").size(10.5).color(DIM),
            ));
            let name_resp = ui.add(
                TextEdit::singleline(&mut editor.name)
                    .hint_text("Opening")
                    .char_limit(60)
                    .desired_width(f32::INFINITY),
            );
            if editor.focus_name {
                name_resp.request_focus();
                editor.focus_name = false;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Clear")).clicked() {
                        editor.filter.clear();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let width = (ui.available_width() - 4.0).max(80.0);
                        ui.add(
                            TextEdit::singleline(&mut editor.filter)
                                .hint_text("Filter sounds...")
                                .desired_width(width),
                        );
                    });
                });
            });
            ui.add_space(6.0);
            let active_order: Vec<String> = editor
                .ordered_tracks
                .iter()
                .filter(|id| editor.selected.contains(*id) && self.track_index.contains_key(*id))
                .cloned()
                .collect();
            let body_h = (modal_h - 175.0).max(160.0);
            let pick_h = if active_order.len() > 1 {
                (body_h * 0.56).max(110.0)
            } else {
                body_h
            };
            ScrollArea::vertical()
                .id_salt("pick_scroll")
                .max_height(pick_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if visible.is_empty() {
                        ui.add(Label::new(
                            RichText::new(if tracks.is_empty() {
                                "No sounds in the library yet. Import a .zip first."
                            } else {
                                "No sounds match this filter."
                            })
                            .size(11.5)
                            .color(DIM2),
                        ));
                    }
                    for track in &visible {
                        ui.push_id(("pick", &track.id), |ui| {
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.scope(|ui| {
                                        ui.set_max_width(140.0);
                                        ui.add(
                                            Label::new(
                                                RichText::new(if track.folder.is_empty() {
                                                    "Library"
                                                } else {
                                                    track.folder.as_str()
                                                })
                                                .size(9.5)
                                                .color(DIM2),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        let mut checked = editor.selected.contains(&track.id);
                                        if ui.checkbox(&mut checked, "").changed() {
                                            if checked {
                                                editor.selected.insert(track.id.clone());
                                                if !editor.ordered_tracks.contains(&track.id) {
                                                    editor.ordered_tracks.push(track.id.clone());
                                                }
                                            } else {
                                                editor.selected.remove(&track.id);
                                                editor.ordered_tracks.retain(|id| id != &track.id);
                                            }
                                        }
                                        ui.add(
                                            Label::new(
                                                RichText::new(&track.name).size(12.0).color(TEXT),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                            });
                        });
                    }
                });
            if active_order.len() > 1 {
                ui.add_space(6.0);
                ui.add(Label::new(
                    RichText::new("Order in scene").size(10.5).color(DIM),
                ));
                let mut swap_req: Option<(usize, usize)> = None;
                let order_h = (body_h * 0.36).clamp(80.0, 130.0);
                ScrollArea::vertical()
                    .id_salt("order_scroll")
                    .max_height(order_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (idx, id) in active_order.iter().enumerate() {
                            if let Some(track) = self.track_index.get(id) {
                                ui.push_id(("ord", id), |ui| {
                                    ui.horizontal(|ui| {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .add_enabled(
                                                    idx + 1 < active_order.len(),
                                                    Button::new(RichText::new("v").size(9.5))
                                                        .min_size(Vec2::new(22.0, 20.0)),
                                                )
                                                .clicked()
                                            {
                                                swap_req = Some((idx, idx + 1));
                                            }
                                            if ui
                                                .add_enabled(
                                                    idx > 0,
                                                    Button::new(RichText::new("^").size(9.5))
                                                        .min_size(Vec2::new(22.0, 20.0)),
                                                )
                                                .clicked()
                                            {
                                                swap_req = Some((idx, idx - 1));
                                            }
                                            ui.with_layout(
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        Label::new(
                                                            RichText::new(format!(
                                                                "{}. {}",
                                                                idx + 1,
                                                                track.name
                                                            ))
                                                            .size(11.0)
                                                            .color(TEXT),
                                                        )
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                        });
                                    });
                                });
                            }
                        }
                    });
                if let Some((a, b)) = swap_req {
                    let mut next = active_order;
                    next.swap(a, b);
                    editor.ordered_tracks = next;
                }
            }
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Save scene")).clicked() {
                        submit = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        closed = true;
                    }
                    if is_edit
                        && ui
                            .add(
                                Button::new(
                                    RichText::new("Delete").size(11.0).color(RED_SOFT),
                                )
                                .fill(RED_BG_DEEP)
                                .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                                .small(),
                            )
                            .clicked()
                    {
                        delete = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(format!(
                                    "{} selected",
                                    editor.selected.len()
                                ))
                                .size(10.5)
                                .color(DIM),
                            )
                            .truncate(),
                        );
                    });
                });
            });
        });

        if submit {
            self.submit_scene(editor);
            return;
        }
        if delete {
            if let Some(id) = &editor.scene_id {
                if let Some(scene) = self.scenes.iter().find(|scene| &scene.id == id).cloned() {
                    self.confirm_delete = Some(scene);
                }
            }
            return;
        }
        if closed || modal.should_close() {
            return;
        }
        self.editor = Some(editor);
    }

    fn confirm_delete_modal(&mut self, ctx: &egui::Context) {
        let Some(scene) = self.confirm_delete.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let (modal_w, _) = modal_bounds(ctx, 380.0);
        let modal = egui::Modal::new(egui::Id::unique("confirm_delete")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.add(Label::new(
                RichText::new("Delete scene?").size(15.0).strong().color(TEXT),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "Delete \"{}\"?\n\nThe sound files stay in the library.",
                        scene.name
                    ))
                    .size(12.0)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let delete_button = Button::new(
                        RichText::new("Delete").size(11.5).strong().color(RED_SOFT),
                    )
                    .fill(RED_BG_DEEP)
                    .stroke(Stroke::new(1.0, RED_BORDER_STRONG));
                    if ui.add(delete_button).clicked() {
                        confirm = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if confirm {
            self.confirm_delete = None;
            self.delete_scene(&scene);
        } else if cancel || modal.should_close() {
            self.confirm_delete = None;
        }
    }

    fn rename_scene_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.rename_scene.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let (modal_w, _) = modal_bounds(ctx, 380.0);
        let modal = egui::Modal::new(egui::Id::unique("rename_scene")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.add(Label::new(
                RichText::new("Rename scene").size(15.0).strong().color(TEXT),
            ));
            ui.add_space(6.0);
            let resp = ui.add(
                TextEdit::singleline(&mut state.name)
                    .char_limit(60)
                    .desired_width(f32::INFINITY),
            );
            if state.focus {
                resp.request_focus();
                state.focus = false;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Rename")).clicked() {
                        submit = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if submit {
            if self.rename_scene_by_id(&state.scene_id, &state.name) {
                return;
            }
            state.focus = true;
            self.rename_scene = Some(state);
            return;
        }
        if cancel || modal.should_close() {
            return;
        }
        self.rename_scene = Some(state);
    }

    fn rename_sound_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.rename_sound.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let (modal_w, _) = modal_bounds(ctx, 400.0);
        let modal = egui::Modal::new(egui::Id::unique("rename_sound")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.add(Label::new(
                RichText::new("Rename sound").size(15.0).strong().color(TEXT),
            ));
            ui.add_space(4.0);
            ui.add(
                Label::new(
                    RichText::new("Renames the audio file on disk and updates all scenes.")
                        .size(11.0)
                        .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(8.0);
            let resp = ui.add(
                TextEdit::singleline(&mut state.name)
                    .char_limit(100)
                    .desired_width(f32::INFINITY),
            );
            if state.focus {
                resp.request_focus();
                state.focus = false;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Rename")).clicked() {
                        submit = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if submit {
            let trimmed = state.name.trim().to_string();
            if trimmed.is_empty() {
                self.show_toast("Sound name cannot be empty", true);
                state.focus = true;
                self.rename_sound = Some(state);
                return;
            }
            self.net.edit_track(
                state.track_id,
                TrackEditRequest {
                    name: Some(trimmed),
                    ..Default::default()
                },
            );
            return;
        }
        if cancel || modal.should_close() {
            return;
        }
        self.rename_sound = Some(state);
    }

    fn edit_sound_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.edit_sound.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let mut delete = false;
        let scenes_snapshot = self.scenes.clone();
        let existing_folders: Vec<String> = {
            let mut set: HashSet<String> = self
                .library
                .iter()
                .map(|t| t.folder.clone())
                .filter(|f| !f.is_empty())
                .collect();
            let mut list: Vec<String> = set.drain().collect();
            list.sort_by(|a, b| natural_cmp(a, b));
            list
        };

        let (modal_w, modal_h) = modal_bounds(ctx, 460.0);
        let modal = egui::Modal::new(egui::Id::unique("edit_sound")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.add(Label::new(
                RichText::new("Edit sound").size(16.0).strong().color(TEXT),
            ));
            ui.add_space(8.0);
            ScrollArea::vertical()
                .id_salt("edit_sound_body")
                .max_height((modal_h - 90.0).max(180.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(Label::new(RichText::new("Name").size(10.5).color(DIM)));
                    let name_resp = ui.add(
                        TextEdit::singleline(&mut state.name)
                            .char_limit(100)
                            .desired_width(f32::INFINITY),
                    );
                    if state.focus {
                        name_resp.request_focus();
                        state.focus = false;
                    }
                    ui.add_space(6.0);
                    ui.add(Label::new(
                        RichText::new("Library folder (empty = root)").size(10.5).color(DIM),
                    ));
                    ui.add(
                        TextEdit::singleline(&mut state.folder)
                            .hint_text("e.g. Doors or Act 1/SFX")
                            .desired_width(f32::INFINITY),
                    );
                    if !existing_folders.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(small_button("Root")).clicked() {
                                state.folder.clear();
                            }
                            for folder in existing_folders.iter().take(6) {
                                if ui.add(small_button(folder)).clicked() {
                                    state.folder = folder.clone();
                                }
                            }
                        });
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{}%", (state.gain * 100.0).round() as i32))
                                    .size(11.5)
                                    .strong()
                                    .color(AMBER),
                            );
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(Label::new(
                                    RichText::new("Default volume").size(11.0).color(DIM),
                                ));
                            });
                        });
                    });
                    ui.add_space(4.0);
                    let vol_w = ui.available_width();
                    studio_fader(
                        ui,
                        &mut state.gain,
                        0.0..=theme::TRACK_GAIN_MAX,
                        Some(1.0),
                        AMBER,
                        vol_w,
                        28.0,
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut state.looping, "Loop by default");
                        ui.add_space(10.0);
                        ui.add(Label::new(RichText::new("Fade in").size(11.0).color(DIM)));
                        ui.add(Slider::new(&mut state.fade_in, 0.0..=5.0).suffix("s").fixed_decimals(2));
                    });

                    if !scenes_snapshot.is_empty() {
                        ui.add_space(8.0);
                        ui.add(Label::new(
                            RichText::new("Included in scenes").size(10.5).color(DIM),
                        ));
                        ScrollArea::vertical()
                            .id_salt("edit_sound_scenes")
                            .max_height(130.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for scene in &scenes_snapshot {
                                    let mut checked = state.scenes_checked.contains(&scene.id);
                                    if ui.checkbox(&mut checked, &scene.name).changed() {
                                        if checked {
                                            state.scenes_checked.insert(scene.id.clone());
                                        } else {
                                            state.scenes_checked.remove(&scene.id);
                                        }
                                    }
                                }
                            });
                    }
                });
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Save")).clicked() {
                        submit = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let del_btn = Button::new(RichText::new("Delete sound").size(11.0).color(RED_SOFT))
                            .fill(RED_BG_DEEP)
                            .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                            .small();
                        if ui.add(del_btn).clicked() {
                            delete = true;
                        }
                    });
                });
            });
        });

        if delete {
            if let Some(track) = self.track_index.get(&state.track_id).cloned() {
                self.confirm_delete_track = Some(track);
            }
            return;
        }
        if submit {
            if state.name.trim().is_empty() {
                self.show_toast("Sound name cannot be empty", true);
                state.focus = true;
                self.edit_sound = Some(state);
                return;
            }
            self.pending_track_scenes = Some((state.track_id.clone(), state.scenes_checked));
            self.net.edit_track(
                state.track_id,
                TrackEditRequest {
                    name: Some(state.name.trim().to_string()),
                    folder: Some(state.folder.trim().to_string()),
                    gain: Some(state.gain),
                    looping: Some(state.looping),
                    fade_in: Some(state.fade_in),
                },
            );
            return;
        }
        if cancel || modal.should_close() {
            return;
        }
        self.edit_sound = Some(state);
    }

    fn confirm_delete_track_modal(&mut self, ctx: &egui::Context) {
        let Some(track) = self.confirm_delete_track.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        let (modal_w, _) = modal_bounds(ctx, 400.0);
        let modal = egui::Modal::new(egui::Id::unique("confirm_delete_track")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.add(Label::new(
                RichText::new("Delete sound file?").size(15.0).strong().color(TEXT),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "Permanently delete \"{}\" ({}) from disk and remove it from all scenes?",
                        track.name, track.rel
                    ))
                    .size(12.0)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let delete_button =
                        Button::new(RichText::new("Delete").size(11.5).strong().color(RED_SOFT))
                            .fill(Color32::from_rgb(0x2a, 0x15, 0x19))
                            .stroke(Stroke::new(1.0, Color32::from_rgb(0x66, 0x2e, 0x37)));
                    if ui.add(delete_button).clicked() {
                        confirm = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if confirm {
            self.confirm_delete_track = None;
            self.net.delete_track(track.id);
        } else if cancel || modal.should_close() {
            self.confirm_delete_track = None;
        }
    }

    fn usb_modal(&mut self, ctx: &egui::Context) {
        if !self.usb_open {
            return;
        }
        let port = self.info.as_ref().map(|i| i.port).unwrap_or(4400);
        let snap = self.usb_snapshot.clone();
        let addrs = self.addresses.clone();
        let busy = self.usb_busy;
        let mut refresh = false;
        let mut connect_serial: Option<String> = None;
        let mut disconnect_serial: Option<String> = None;
        let mut install_serial: Option<String> = None;
        let mut copy_url: Option<String> = None;
        let mut close = false;

        let (modal_w, modal_h) = modal_bounds(ctx, 510.0);
        let modal = egui::Modal::new(egui::Id::unique("usb_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(!busy, small_button(if busy { "Scanning..." } else { "Refresh" }))
                        .clicked()
                    {
                        refresh = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new("Connect phone over USB")
                                    .size(16.0)
                                    .strong()
                                    .color(TEXT),
                            )
                            .truncate(),
                        );
                    });
                });
            });
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "Connect an Android phone with a USB data cable and USB Debugging enabled. Soundy tunnels localhost:4400 over USB so no Wi-Fi is needed.",
                    )
                    .size(11.5)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(10.0);

            ScrollArea::vertical()
                .id_salt("usb_modal_body")
                .max_height((modal_h - 140.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if let Some(err) = &snap.error {
                        ui.add(Label::new(RichText::new(err).size(11.5).color(RED_SOFT)).wrap());
                        ui.add_space(8.0);
                    }

                    if snap.adb_path.is_none() {
                        Frame::new()
                            .fill(PANEL2)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(
                                    Label::new(
                                        RichText::new("ADB (adb.exe) was not found automatically.")
                                            .size(12.0)
                                            .strong()
                                            .color(AMBER),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(4.0);
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            "Place adb.exe (Android Platform-Tools) next to soundy-desktop.exe, on PATH, or set SOUNDY_ADB. Alternatively, turn on USB Tethering on the phone and open any address below in your phone browser or app.",
                                        )
                                        .size(11.0)
                                        .color(DIM),
                                    )
                                    .wrap(),
                                );
                            });
                    } else if snap.devices.is_empty() {
                        Frame::new()
                            .fill(PANEL2)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(Label::new(
                                    RichText::new("No USB Android devices detected yet.")
                                        .size(12.0)
                                        .color(TEXT),
                                ));
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            "Plug in the phone via USB, enable Developer Options -> USB Debugging, and click Refresh.",
                                        )
                                        .size(11.0)
                                        .color(DIM),
                                    )
                                    .wrap(),
                                );
                            });
                    } else {
                        for dev in &snap.devices {
                            Frame::new()
                                .fill(PANEL2)
                                .stroke(Stroke::new(
                                    1.0,
                                    if dev.reversed { GREEN } else { LINE },
                                ))
                                .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let label = if dev.model.is_empty() {
                                            dev.serial.clone()
                                        } else {
                                            format!("{} ({})", dev.model, dev.serial)
                                        };
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let (tag, col) = if dev.state != "device" {
                                                (dev.state.as_str(), AMBER)
                                            } else if dev.reversed {
                                                ("USB TUNNEL ACTIVE", GREEN)
                                            } else {
                                                ("READY", DIM)
                                            };
                                            ui.add(Label::new(RichText::new(tag).size(10.0).strong().color(col)));
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(label).size(12.5).strong().color(TEXT),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                        });
                                    });
                                    if dev.state == "unauthorized" {
                                        ui.add_space(4.0);
                                        ui.add(
                                            Label::new(
                                                RichText::new("Tap \"Allow USB debugging\" on the phone screen, then click Refresh.")
                                                    .size(11.0)
                                                    .color(AMBER),
                                            )
                                            .wrap(),
                                        );
                                    } else if dev.state == "device" {
                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            if dev.reversed {
                                                if ui.add_enabled(!busy, small_button("Disconnect USB")).clicked() {
                                                    disconnect_serial = Some(dev.serial.clone());
                                                }
                                            } else if ui.add_enabled(!busy, primary_button("Connect USB")).clicked() {
                                                connect_serial = Some(dev.serial.clone());
                                            }
                                            if snap.apk_path.is_some()
                                                && ui
                                                    .add_enabled(!busy, small_button("Install soundy-mixer.apk"))
                                                    .clicked()
                                            {
                                                install_serial = Some(dev.serial.clone());
                                            }
                                        });
                                    }
                                });
                            ui.add_space(6.0);
                        }
                    }

                    if !addrs.is_empty() {
                        ui.add_space(6.0);
                        ui.add(Label::new(
                            RichText::new("USB Tethering / Local WebUI addresses (no ADB needed):")
                                .size(10.5)
                                .color(DIM),
                        ));
                        ui.add_space(4.0);
                        for addr in addrs.iter().take(4) {
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(small_button("Copy")).clicked() {
                                        copy_url = Some(format!("{}/mixer", addr.url));
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(
                                            Label::new(
                                                RichText::new(format!("{}  -  {}", addr.url, addr.name))
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(TEXT),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                            });
                        }
                    }
                });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Done")).clicked() {
                        close = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new("Phone app: tap \"USB\" or \"Find on Wi-Fi\"")
                                    .size(10.5)
                                    .color(DIM2),
                            )
                            .truncate(),
                        );
                    });
                });
            });
        });

        if refresh {
            self.usb_busy = true;
            self.net.usb_scan(port);
            self.net.fetch_addresses();
        }
        if let Some(serial) = connect_serial {
            self.usb_busy = true;
            self.net.usb_connect(serial, port);
        }
        if let Some(serial) = disconnect_serial {
            self.usb_busy = true;
            self.net.usb_disconnect(serial, port);
        }
        if let Some(serial) = install_serial {
            self.usb_busy = true;
            self.net.usb_install_apk(serial, port);
        }
        if let Some(url) = copy_url {
            ctx.copy_text(url);
            self.show_toast("Address copied", false);
        }
        if close || modal.should_close() {
            self.usb_open = false;
        }
    }

    fn pairing_modal(&mut self, ctx: &egui::Context) {
        if !self.pair_open {
            return;
        }
        let pairing = self.pairing.clone();
        let error = self.pairing_error.clone();
        let mixers = self.mixers;
        let mut copy_url: Option<String> = None;
        let mut open_usb_clicked = false;
        let mut close = false;

        let (modal_w, modal_h) = modal_bounds(ctx, 500.0);
        let modal = egui::Modal::new(egui::Id::unique("pairing")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.add(Label::new(
                RichText::new("Connect a phone (WebUI or App)")
                    .size(16.0)
                    .strong()
                    .color(TEXT),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "Scan the Mixer WebUI QR to control Soundy in any phone browser (iOS/Android, no install needed), or connect using the native Android app over Wi-Fi or USB.",
                    )
                    .size(11.5)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            if let Some(pairing) = &pairing {
                let webui_url = pairing.url.clone();
                let server_url = server_url_from_pairing(&pairing.url);
                ScrollArea::vertical()
                    .id_salt("pairing_modal_body")
                    .max_height((modal_h - 150.0).max(160.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.vertical(|ui| {
                                draw_qr(ui, &webui_url, 172.0);
                                ui.add_space(3.0);
                                ui.add(Label::new(
                                    RichText::new("Browser WebUI (/mixer)").size(10.5).strong().color(AMBER),
                                ));
                            });
                            if let Some(app_url) = &pairing.app_url {
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    draw_qr(ui, app_url, 172.0);
                                    ui.add_space(3.0);
                                    ui.add(Label::new(
                                        RichText::new("Android app (.apk)").size(10.5).color(DIM),
                                    ));
                                });
                            }
                        });
                        ui.add_space(8.0);
                        ui.add(
                            Label::new(
                                RichText::new(format!("WebUI:  {webui_url}"))
                                    .monospace()
                                    .size(11.0)
                                    .color(TEXT),
                            )
                            .wrap(),
                        );
                        ui.add(
                            Label::new(
                                RichText::new(format!("Server: {server_url}"))
                                    .monospace()
                                    .size(10.5)
                                    .color(DIM),
                            )
                            .wrap(),
                        );
                        ui.add_space(2.0);
                        ui.add(Label::new(
                            RichText::new(format!(
                                "{} mixer{} connected",
                                mixers,
                                if mixers == 1 { "" } else { "s" }
                            ))
                            .size(10.5)
                            .color(DIM),
                        ));
                    });
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(small_button("Copy WebUI URL")).clicked() {
                        copy_url = Some(webui_url);
                    }
                    if ui.add(small_button("Connect via USB...")).clicked() {
                        open_usb_clicked = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary_button("Done")).clicked() {
                            close = true;
                        }
                    });
                });
            } else if let Some(err) = &error {
                ui.add(
                    Label::new(
                        RichText::new(format!("Could not create pairing code: {err}"))
                            .size(12.0)
                            .color(RED_SOFT),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(small_button("Retry")).clicked() {
                        self.pairing_error = None;
                        self.net.fetch_pairing();
                    }
                    if ui.add(small_button("Close")).clicked() {
                        close = true;
                    }
                });
            } else {
                ui.add(Label::new(
                    RichText::new("Loading pairing code...").size(12.0).color(DIM),
                ));
                ui.add_space(8.0);
                if ui.add(small_button("Close")).clicked() {
                    close = true;
                }
            }
        });

        if let Some(url) = copy_url {
            ctx.copy_text(url);
            self.show_toast("Server address copied", false);
        }
        if open_usb_clicked {
            self.pair_open = false;
            self.open_usb();
            return;
        }
        if close || modal.should_close() {
            self.pair_open = false;
        }
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else {
            return;
        };
        if toast.shown_at.elapsed() > Duration::from_millis(2600) {
            self.toast = None;
            return;
        }
        let color = if toast.error { RED_SOFT } else { TEXT };
        let max_w = (ctx.content_rect().width() - 48.0).clamp(180.0, 480.0);
        egui::Area::new(egui::Id::unique("toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0))
            .show(ctx, |ui| {
                ui.set_max_width(max_w);
                Frame::new()
                    .fill(Color32::from_rgb(0x1e, 0x24, 0x2c))
                    .stroke(Stroke::new(1.0, LINE2))
                    .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                    .inner_margin(Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(&toast.message).size(12.0).color(color)).wrap());
                    });
            });
    }

    fn draw_drop_overlay(&self, ctx: &egui::Context) {
        let hovering = ctx.input(|input| !input.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let full = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("drop_overlay"),
        ));
        painter.rect_filled(
            full,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(0, 0, 0, 150),
        );
        let card_w = (full.width() - 40.0).clamp(240.0, 430.0);
        let card = egui::Rect::from_center_size(full.center(), Vec2::new(card_w, 86.0));
        painter.rect_filled(card, CornerRadius::same(theme::RADIUS_PANEL), PANEL2);
        painter.rect_stroke(
            card,
            CornerRadius::same(theme::RADIUS_PANEL),
            Stroke::new(1.0, LINE2),
            StrokeKind::Inside,
        );
        painter
            .with_clip_rect(card.shrink(12.0))
            .text(
                card.center(),
                Align2::CENTER_CENTER,
                "Drop a .zip to import - each subfolder becomes a scene",
                FontId::proportional(13.5),
                TEXT,
            );
    }
}

impl eframe::App for SoundyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_events();
        self.handle_dropped_files(&ctx);
        self.handle_keyboard(&ctx);

        let before = self.engine.active_count();
        self.engine.tick();
        if self.engine.active_count() != before {
            self.request_state();
        }

        egui::Panel::top("menubar")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(BG)
                    .stroke(Stroke::new(1.0, LINE))
                    .inner_margin(Margin::symmetric(10, 3)),
            )
            .show(ui, |ui| self.menu_bar(ui, &ctx));

        egui::Panel::top("toolbar")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(BG)
                    .stroke(Stroke::new(1.0, LINE))
                    .inner_margin(Margin::symmetric(12, 5)),
            )
            .show(ui, |ui| self.action_toolbar(ui));

        egui::Panel::top("topbar")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(TOPBAR)
                    .stroke(Stroke::new(1.0, LINE))
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| self.top_bar(ui));

        egui::Panel::left("scenes_panel")
            .resizable(false)
            .exact_size(304.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.scenes_panel(ui));

        egui::Panel::right("playing_panel")
            .resizable(false)
            .exact_size(304.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.playing_panel(ui));

        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.pads_panel(ui));

        self.scene_editor_modal(&ctx);
        self.rename_scene_modal(&ctx);
        self.rename_sound_modal(&ctx);
        self.edit_sound_modal(&ctx);
        self.confirm_delete_modal(&ctx);
        self.confirm_delete_track_modal(&ctx);
        self.pairing_modal(&ctx);
        self.usb_modal(&ctx);
        self.draw_toast(&ctx);
        self.draw_drop_overlay(&ctx);
        self.flush_state();
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.persist_prefs {
            self.prefs.master = self.master;
            self.prefs.save();
        }
    }
}

// ---- Helpers ----------------------------------------------------------------

enum SceneContextAction {
    Select(Option<String>),
    Rename(Scene),
    Edit(Scene),
    Move(String, i32, Option<bool>),
    Duplicate(Scene),
    Delete(Scene),
    NewScene,
    ResetSoundOrder,
}

enum PadContextAction {
    Play(String),
    PlayLoop(String),
    Stop(String),
    Rename(Track),
    Edit(Track),
    Move(String, i32, Option<bool>),
    ResetOrder,
    ToggleScene(String, String),
    RemoveFromScene(String, String),
    Reveal,
    Delete(Track),
}

enum RowActionKind {
    Up,
    Down,
    Edit,
    Delete,
}

struct SceneRowAction {
    scene: Scene,
    kind: RowActionKind,
}

struct SceneRowResult {
    select: bool,
    action: Option<RowActionKind>,
    row_response: egui::Response,
}

fn scene_row(
    ui: &mut Ui,
    number: &str,
    name: &str,
    sub: &str,
    active: bool,
    playing: bool,
    actions: Option<(bool, bool)>,
) -> SceneRowResult {
    let mut select = false;
    let mut action = None;
    let mut actions_min_x: Option<f32> = None;
    let fill = if active { AMBER_ROW_BG } else { PANEL2 };
    let stroke_color = if active { AMBER_ROW_BORDER } else { LINE };
    let row = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((first, last)) = actions {
                        let del_r = mini_action_button(ui, "x", if active { RED } else { DIM2 })
                            .on_hover_text("Delete scene");
                        if del_r.clicked() {
                            action = Some(RowActionKind::Delete);
                        }
                        let edit_r = mini_action_button(ui, "E", DIM).on_hover_text("Edit scene");
                        if edit_r.clicked() {
                            action = Some(RowActionKind::Edit);
                        }
                        let down_r = ui
                            .add_enabled(
                                !last,
                                Button::new(RichText::new("v").size(10.0))
                                    .min_size(Vec2::new(20.0, 20.0))
                                    .fill(BTN_BG)
                                    .stroke(Stroke::new(1.0, LINE)),
                            )
                            .on_hover_text("Move scene down");
                        if down_r.clicked() {
                            action = Some(RowActionKind::Down);
                        }
                        let up_r = ui
                            .add_enabled(
                                !first,
                                Button::new(RichText::new("^").size(10.0))
                                    .min_size(Vec2::new(20.0, 20.0))
                                    .fill(BTN_BG)
                                    .stroke(Stroke::new(1.0, LINE)),
                            )
                            .on_hover_text("Move scene up");
                        if up_r.clicked() {
                            action = Some(RowActionKind::Up);
                        }
                        actions_min_x = Some(up_r.rect.left() - 4.0);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add_sized(
                            Vec2::new(26.0, 20.0),
                            Label::new(
                                RichText::new(number)
                                    .size(9.0)
                                    .strong()
                                    .color(if active { AMBER } else { DIM2 }),
                            ),
                        );
                        ui.vertical(|ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(name).size(12.5).strong().color(TEXT),
                                )
                                .truncate(),
                            );
                            ui.add(
                                Label::new(
                                    RichText::new(sub)
                                        .size(9.5)
                                        .color(if playing { GREEN } else { DIM2 }),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
            });
        });
    let rect = row.response.rect;
    let click_right = actions_min_x.unwrap_or(rect.right()).clamp(rect.left() + 8.0, rect.right());
    let click_rect = egui::Rect::from_min_max(rect.min, egui::pos2(click_right, rect.bottom()));
    let response = ui.interact(
        click_rect,
        ui.scope_id().with(("scene_click", number, name)),
        Sense::click(),
    );
    if response.clicked() {
        select = true;
    }
    if response.hovered() {
        ui.painter().rect_stroke(
            click_rect,
            CornerRadius::same(theme::RADIUS_ROW),
            Stroke::new(1.0, LINE2),
            StrokeKind::Inside,
        );
    }
    SceneRowResult {
        select,
        action,
        row_response: row.response,
    }
}

fn pad_cell(ui: &mut Ui, pad: &PadView, width: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 76.0), Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let fill = if pad.playing {
        if pressed {
            AMBER_PLAYING_PRESS
        } else {
            AMBER_PLAYING_BG
        }
    } else if hovered {
        Color32::from_rgb(0x1e, 0x23, 0x2b)
    } else {
        PANEL2
    };
    let border = if pad.playing {
        AMBER
    } else if matches!(pad.status, PadStatus::Error) {
        RED_BORDER
    } else if hovered {
        LINE2
    } else {
        LINE
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS_ROW), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_ROW),
        Stroke::new(if pad.playing { 1.5 } else { 1.0 }, border),
        StrokeKind::Inside,
    );

    let name_color = match pad.status {
        PadStatus::Error => DIM2,
        _ => TEXT,
    };
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                rect.min + Vec2::new(10.0, 8.0),
                egui::pos2(rect.right() - 10.0, rect.bottom() - 22.0),
            ))
            .layout(Layout::top_down(Align::LEFT)),
    );
    child.set_clip_rect(rect.shrink(4.0));
    child.add(
        Label::new(
            RichText::new(&pad.track.name)
                .size(12.5)
                .strong()
                .color(name_color),
        )
        .truncate(),
    );
    child.add(
        Label::new(
            RichText::new(if pad.track.folder.is_empty() {
                "Library"
            } else {
                pad.track.folder.as_str()
            })
            .size(9.5)
            .color(DIM2),
        )
        .truncate(),
    );

    let (foot_text, foot_color) = match pad.status {
        PadStatus::Ready => {
            let mut label = fmt_duration(pad.duration);
            if pad.defaults.looping {
                label.push_str("  LOOP");
            }
            if (pad.defaults.gain - 1.0).abs() > 0.02 {
                label.push_str(&format!("  {}%", (pad.defaults.gain * 100.0).round() as i32));
            }
            (label, DIM)
        }
        PadStatus::Loading => ("loading".to_string(), DIM2),
        PadStatus::Error => ("error".to_string(), Color32::from_rgb(0xff, 0x8a, 0x96)),
    };
    let foot_clip = egui::Rect::from_min_max(
        rect.left_top(),
        egui::pos2((rect.right() - 22.0).max(rect.left() + 16.0), rect.bottom() - 2.0),
    );
    ui.painter().with_clip_rect(foot_clip).text(
        rect.left_bottom() + Vec2::new(10.0, -8.0),
        Align2::LEFT_BOTTOM,
        foot_text,
        FontId::proportional(9.5),
        foot_color,
    );
    let dot_color = if pad.playing {
        AMBER
    } else {
        match pad.status {
            PadStatus::Ready => GREEN,
            PadStatus::Loading => DIM2,
            PadStatus::Error => RED,
        }
    };
    ui.painter().with_clip_rect(rect.shrink(2.0)).circle_filled(
        rect.right_bottom() + Vec2::new(-12.0, -13.0),
        if pad.playing { 4.0 } else { 3.0 },
        dot_color,
    );
    response
}

fn modal_bounds(ctx: &egui::Context, preferred_w: f32) -> (f32, f32) {
    let vp = ctx.content_rect();
    let w = preferred_w.min((vp.width() - 32.0).max(260.0));
    let h = (vp.height() - 64.0).max(260.0);
    (w, h)
}

fn studio_fader(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    unity_mark: Option<f32>,
    accent: Color32,
    width: f32,
    height: f32,
) -> egui::Response {
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f32::EPSILON);
    let w = width.max(72.0);
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(w, height), Sense::click_and_drag());
    let thumb_w = 16.0f32;
    let thumb_h = (height - 4.0).clamp(16.0, 24.0);
    let track_h = 10.0f32;
    let usable_w = (rect.width() - thumb_w).max(1.0);
    let min_x = rect.left() + thumb_w * 0.5;

    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let norm = ((pos.x - min_x) / usable_w).clamp(0.0, 1.0);
            let next = (min + norm * span).clamp(min, max);
            if (*value - next).abs() > 0.001 {
                *value = next;
                response.mark_changed();
            }
        }
    }

    let norm = ((*value - min) / span).clamp(0.0, 1.0);
    let thumb_cx = min_x + norm * usable_w;
    let track_rect = egui::Rect::from_center_size(rect.center(), Vec2::new(rect.width(), track_h));
    let painter = ui.painter().with_clip_rect(rect);

    painter.rect_filled(track_rect, CornerRadius::same(5), INPUT_BG);
    painter.rect_stroke(
        track_rect,
        CornerRadius::same(5),
        Stroke::new(1.0, LINE),
        StrokeKind::Inside,
    );

    if let Some(unity) = unity_mark {
        let u_norm = ((unity - min) / span).clamp(0.0, 1.0);
        let ux = min_x + u_norm * usable_w;
        painter.line_segment(
            [
                egui::pos2(ux, track_rect.top() + 2.0),
                egui::pos2(ux, track_rect.bottom() - 2.0),
            ],
            Stroke::new(1.5, LINE2),
        );
    }

    let fill_w = (thumb_cx - track_rect.left()).clamp(0.0, track_rect.width());
    if fill_w > 1.0 {
        let fill_rect = egui::Rect::from_min_size(
            track_rect.min,
            Vec2::new(fill_w.max(5.0).min(track_rect.width()), track_rect.height()),
        );
        painter.rect_filled(fill_rect, CornerRadius::same(5), accent);
    }

    let active = response.dragged() || response.hovered();
    let thumb_rect = egui::Rect::from_center_size(
        egui::pos2(thumb_cx, rect.center().y),
        Vec2::new(thumb_w, thumb_h),
    );
    painter.rect_filled(
        thumb_rect,
        CornerRadius::same(5),
        if active { BTN_HOVER } else { BTN_ACTIVE },
    );
    painter.rect_stroke(
        thumb_rect,
        CornerRadius::same(5),
        Stroke::new(if active { 1.4 } else { 1.0 }, if response.dragged() { AMBER } else { LINE_HOVER }),
        StrokeKind::Inside,
    );
    response
}

fn secondary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(text).size(11.5).color(TEXT))
            .fill(BTN_BG)
            .stroke(Stroke::new(1.0, LINE2))
            .min_size(Vec2::new(0.0, 36.0)),
    )
}

fn small_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).color(TEXT))
        .fill(BTN_BG)
        .stroke(Stroke::new(1.0, LINE2))
        .min_size(Vec2::new(0.0, 26.0))
}

fn small_primary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).strong().color(AMBER_DARK))
        .fill(AMBER)
        .stroke(Stroke::NONE)
        .min_size(Vec2::new(0.0, 26.0))
}

fn primary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(12.0).strong().color(AMBER_DARK))
        .fill(AMBER)
        .stroke(Stroke::NONE)
        .min_size(Vec2::new(0.0, 32.0))
}

fn mini_action_button(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(
        Button::new(RichText::new(text).size(10.0).color(color))
            .min_size(Vec2::new(20.0, 20.0))
            .fill(BTN_BG)
            .stroke(Stroke::new(1.0, LINE)),
    )
}

fn status_chip(ui: &mut Ui, dot_color: Color32, text: &str) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
                ui.add(Label::new(RichText::new(text).size(10.5).color(DIM)));
            });
        });
}

fn status_chip_with_color(ui: &mut Ui, color: Color32, text: &str) {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(text).size(10.5).color(color)));
        });
}

fn amber_chip(ui: &mut Ui, text: &str) {
    let max_w = ui.available_width().max(24.0);
    Frame::new()
        .fill(AMBER_CHIP_BG)
        .stroke(Stroke::new(1.0, AMBER_CHIP_BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_max_width((max_w - 18.0).max(20.0));
            ui.add(Label::new(RichText::new(text).size(10.0).color(AMBER)).truncate());
        });
}

fn centered_message(ui: &mut Ui, title: &str, body: &str) {
    ui.add_space(28.0);
    ui.vertical_centered(|ui| {
        ui.add(Label::new(
            RichText::new(title).strong().size(15.0).color(TEXT),
        ));
        ui.add_space(4.0);
        ui.add(
            Label::new(RichText::new(body).size(12.0).color(DIM)).wrap(),
        );
    });
}

fn brand_logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), AMBER);
    let bars = [(7.0, 10.0, 3.0, 8.0), (12.5, 6.0, 3.0, 16.0), (18.0, 12.0, 3.0, 6.0)];
    for (x, y, w, h) in bars {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + Vec2::new(x, y), Vec2::new(w, h)),
            CornerRadius::same(1),
            AMBER_DARK,
        );
    }
}

fn draw_qr(ui: &mut Ui, data: &str, size: f32) {
    match QrCode::new(data.as_bytes()) {
        Ok(code) => {
            let width = code.width();
            let colors = code.to_colors();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(size, size), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(8), Color32::WHITE);
            let pad = 10.0;
            let cell = (size - pad * 2.0) / width as f32;
            for y in 0..width {
                for x in 0..width {
                    if colors[y * width + x] == QrColor::Dark {
                        let min = rect.left_top() + Vec2::new(pad + x as f32 * cell, pad + y as f32 * cell);
                        let module = egui::Rect::from_min_size(min, Vec2::new(cell + 0.25, cell + 0.25));
                        painter.rect_filled(module, CornerRadius::ZERO, Color32::from_rgb(12, 14, 18));
                    }
                }
            }
        }
        Err(err) => {
            ui.add(Label::new(
                RichText::new(format!("Could not create QR: {err}")).size(11.0).color(RED_SOFT),
            ));
        }
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0, LINE2);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = PANEL2;
    visuals.error_fg_color = RED;
    visuals.warn_fg_color = AMBER;
    visuals.hyperlink_color = AMBER;
    visuals.selection.bg_fill = Color32::from_rgb(0x5a, 0x3f, 0x1c);
    visuals.selection.stroke = Stroke::new(1.0, AMBER);

    let radius = CornerRadius::same(8);
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = BTN_BG;
    visuals.widgets.inactive.weak_bg_fill = BTN_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE2);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = BTN_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BTN_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x46, 0x52, 0x62));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x2a, 0x31, 0x3d);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x2a, 0x31, 0x3d);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.corner_radius = radius;

    visuals.widgets.open.bg_fill = BTN_HOVER;
    visuals.widgets.open.weak_bg_fill = BTN_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, LINE2);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.open.corner_radius = radius;

    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.spacing.window_margin = Margin::same(14);
        style.text_styles.insert(
            TextStyle::Body,
            FontId::proportional(12.5),
        );
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(12.0));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(16.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(10.0));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(11.5));
    });
}

fn new_scene_id(existing: &[Scene]) -> String {
    for _ in 0..16 {
        let id = random_hex(5);
        if !existing.iter().any(|scene| scene.id == id) {
            return id;
        }
    }
    random_hex(5)
}

fn scenes_signature(scenes: &[Scene]) -> String {
    scenes
        .iter()
        .map(|scene| format!("{}:{}:{}", scene.id, scene.name, scene.tracks.join(",")))
        .collect::<Vec<_>>()
        .join("|")
}

fn server_url_from_pairing(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    if let Some(base) = trimmed.strip_suffix("/mixer") {
        base.to_string()
    } else {
        trimmed.to_string()
    }
}

fn shorten(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push_str("...");
    out
}

fn fmt_duration(seconds: f32) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "-".to_string();
    }
    if seconds < 10.0 {
        format!("{seconds:.1}s")
    } else {
        fmt_time(seconds)
    }
}

fn fmt_time(seconds: f32) -> String {
    let s = seconds.max(0.0);
    if s < 10.0 && s > 0.0 && s.fract() != 0.0 && s < 10.0 {
        return format!("{s:.1}s");
    }
    let whole = s.floor() as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

// ---- Headless smoke mode ----------------------------------------------------

/// Runs the desktop logic (embedded or external server, WS state publisher,
/// audio decode/playback lifecycle, pairing REST) without creating a window.
pub fn run_headless_smoke(cfg: NetConfig, timeout: Duration) -> Result<(), String> {
    let (net, events, thread) = spawn_net(cfg);
    let mut app = SoundyApp::with_prefs(net.clone(), events, Prefs::default(), false);
    let deadline = Instant::now() + timeout;

    while Instant::now() < deadline {
        app.drain_events();
        app.engine.tick();
        app.flush_state();
        let all_decoded = app.decode_counts().1 == 0;
        if app.connected && app.info.is_some() && app.scenes_loaded && all_decoded {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let mut errors: Vec<String> = Vec::new();
    if !app.connected {
        errors.push("desktop WebSocket never connected".to_string());
    }
    if app.info.is_none() {
        errors.push("GET /api/info was not received".to_string());
    }
    if !app.scenes_loaded {
        errors.push("initial library/scenes sync was not received".to_string());
    }
    let (ready, loading, failed) = app.decode_counts();
    if loading > 0 {
        errors.push(format!("{loading} sounds still decoding at timeout"));
    }

    // Pairing REST check.
    app.net.fetch_pairing();
    let pairing_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < pairing_deadline && app.pairing.is_none() && app.pairing_error.is_none()
    {
        app.drain_events();
        app.engine.tick();
        app.flush_state();
        std::thread::sleep(Duration::from_millis(20));
    }
    let pairing_ok = match &app.pairing {
        Some(pairing) => {
            if pairing.url.is_empty() || pairing.port == 0 {
                errors.push("pairing response is incomplete".to_string());
                false
            } else {
                true
            }
        }
        None => {
            errors.push(format!(
                "pairing request failed: {}",
                app.pairing_error
                    .clone()
                    .unwrap_or_else(|| "timeout".to_string())
            ));
            false
        }
    };

    // Playback lifecycle check on the first decodable track (if any).
    let first_track = app
        .library
        .iter()
        .find(|track| {
            matches!(
                app.decoded.get(&track.id),
                Some(DecodedSlot::Ready { modified, .. }) if *modified == track.modified
            )
        })
        .cloned();
    let mut playback_tested = false;
    if let Some(track) = first_track {
        if let Some(DecodedSlot::Ready { decoded, .. }) = app.decoded.get(&track.id) {
            let decoded = decoded.clone();
            let scene = app.scenes.first().map(|scene| scene.name.clone());
            let state_before = app.build_state();
            if state_before.library_count != app.library.len() {
                errors.push("state libraryCount mismatch".to_string());
            }
            let iid = app
                .engine
                .play(&decoded, &track.id, &track.name, scene, false);
            app.request_state();
            std::thread::sleep(Duration::from_millis(120));
            app.engine.tick();
            if app.engine.active_count() == 0 {
                errors.push("playback voice disappeared immediately".to_string());
            }
            if !app.engine.set_gain(iid, 0.5) {
                errors.push("could not set gain on live voice".to_string());
            }
            app.engine.set_muted(iid, true);
            app.engine.set_muted(iid, false);
            let state_live = app.build_state();
            if state_live.tracks.len() != 1
                || state_live.tracks[0].track_id != track.id
                || (state_live.tracks[0].gain - 0.5).abs() > 0.001
            {
                errors.push("published state does not match live voice".to_string());
            }
            app.send_state();
            std::thread::sleep(Duration::from_millis(100));
            let stopped = app.engine.stop_all(0.05);
            if stopped == 0 {
                errors.push("stop_all did not stop the live voice".to_string());
            }
            std::thread::sleep(Duration::from_millis(80));
            app.engine.tick();
            if app.engine.active_count() != 0 {
                errors.push("voice still active after stop_all".to_string());
            }
            playback_tested = true;
        }
    }
    app.flush_state();

    println!(
        "smoke: connected={} info={} library={} ready={} failed={} scenes={} pairing={} audio_device={} playback_tested={}",
        app.connected,
        app.info.is_some(),
        app.library.len(),
        ready,
        failed,
        app.scenes.len(),
        pairing_ok,
        app.engine.audio_available,
        playback_tested
    );

    drop(app);
    net.shutdown();
    let _ = thread.join();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}
