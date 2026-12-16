//! Native egui desktop UI for Soundy: flat dark styling, scene list, pad grid,
//! Now Playing cards, pairing QR dialog, scene editor and zip import.

use std::collections::{HashMap, HashSet, VecDeque};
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
    clean_name, natural_cmp, now_ms, random_hex, DesktopState, InfoResponse, MixerCommand,
    NextSceneState, PairingResponse, Scene, SceneState, Track, TrackState,
};

use crate::audio::{Decoded, SoundEngine};
use crate::net::{spawn_net, ImportSource, NetConfig, NetEvent, NetHandle};
use crate::prefs::Prefs;

const BG: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x10);
const TOPBAR: Color32 = Color32::from_rgb(0x0d, 0x10, 0x14);
const PANEL: Color32 = Color32::from_rgb(0x12, 0x15, 0x19);
const PANEL2: Color32 = Color32::from_rgb(0x18, 0x1c, 0x22);
const INPUT_BG: Color32 = Color32::from_rgb(0x0d, 0x10, 0x14);
const BTN_BG: Color32 = Color32::from_rgb(0x1a, 0x1f, 0x26);
const BTN_HOVER: Color32 = Color32::from_rgb(0x22, 0x28, 0x33);
const LINE: Color32 = Color32::from_rgb(0x24, 0x2b, 0x34);
const LINE2: Color32 = Color32::from_rgb(0x31, 0x3a, 0x46);
const TEXT: Color32 = Color32::from_rgb(0xe9, 0xed, 0xf2);
const DIM: Color32 = Color32::from_rgb(0x8a, 0x94, 0xa2);
const DIM2: Color32 = Color32::from_rgb(0x5f, 0x69, 0x75);
const AMBER: Color32 = Color32::from_rgb(0xff, 0xb4, 0x54);
const AMBER_HOVER: Color32 = Color32::from_rgb(0xff, 0xc3, 0x6d);
const AMBER_DOWN: Color32 = Color32::from_rgb(0xf2, 0xa7, 0x48);
const AMBER_DARK: Color32 = Color32::from_rgb(0x24, 0x16, 0x07);
const RED: Color32 = Color32::from_rgb(0xff, 0x55, 0x66);
const RED_SOFT: Color32 = Color32::from_rgb(0xff, 0xb3, 0xbb);
const GREEN: Color32 = Color32::from_rgb(0x5e, 0xe3, 0x9a);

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
    focus_name: bool,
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
}

struct LiveRow {
    iid: u64,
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

    pad_search: String,
    editor: Option<SceneEditor>,
    confirm_delete: Option<Scene>,
    pair_open: bool,
    pairing: Option<PairingResponse>,
    pairing_error: Option<String>,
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
            pad_search: String::new(),
            editor: None,
            confirm_delete: None,
            pair_open: false,
            pairing: None,
            pairing_error: None,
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
            NetEvent::Info(info) => self.info = Some(info),
            NetEvent::Connected => {
                self.connected = true;
                self.request_state();
            }
            NetEvent::Disconnected => self.connected = false,
            NetEvent::Tracks(tracks) => self.set_tracks(tracks),
            NetEvent::Scenes(scenes) => self.set_scenes(scenes),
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
                focus_name: true,
            },
            None => SceneEditor {
                scene_id: None,
                name: String::new(),
                filter: String::new(),
                selected: HashSet::new(),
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
        let mut tracks: Vec<String> = self
            .library
            .iter()
            .filter(|track| editor.selected.contains(&track.id))
            .map(|track| track.id.clone())
            .collect();
        if let Some(previous) = editor
            .scene_id
            .as_ref()
            .and_then(|id| self.scenes.iter().find(|scene| &scene.id == id))
        {
            for id in &previous.tracks {
                if !self.track_index.contains_key(id)
                    && editor.selected.contains(id)
                    && !tracks.contains(id)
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

    // ---- Playback -----------------------------------------------------------

    fn toggle_pad(&mut self, track_id: &str) {
        if self.engine.count_for_track(track_id) > 0 {
            self.engine.stop_track(track_id, 0.05);
            self.request_state();
            return;
        }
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
        let scene = match self.active_scene() {
            Some(scene) => Some(scene.name.clone()),
            None => self
                .scenes
                .iter()
                .find(|scene| scene.tracks.iter().any(|id| id == track_id))
                .map(|scene| scene.name.clone()),
        };
        self.engine
            .play(&decoded, track_id, &track.name, scene, false);
        self.request_state();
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
    }

    // ---- Update / keyboard / drops -----------------------------------------

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        if self.editor.is_some()
            || self.confirm_delete.is_some()
            || self.pair_open
            || ctx.memory(|memory| memory.focused().is_some())
        {
            return;
        }
        let (space, backspace, escape) = ctx.input(|input| {
            (
                input.key_pressed(egui::Key::Space),
                input.key_pressed(egui::Key::Backspace),
                input.key_pressed(egui::Key::Escape),
            )
        });
        if escape {
            self.panic();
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

        ui.horizontal_centered(|ui| {
            brand_logo(ui);
            ui.vertical(|ui| {
                ui.add_space(1.0);
                ui.add(Label::new(RichText::new("SOUNDY").strong().size(16.0).color(TEXT)));
                ui.add(Label::new(
                    RichText::new("SHOW CONTROL").size(8.5).color(DIM2),
                ));
            });
            ui.add_space(12.0);

            let (go_rect, go_resp) = ui.allocate_exact_size(Vec2::new(154.0, 50.0), Sense::click());
            let go_fill = if go_resp.is_pointer_button_down_on() {
                AMBER_DOWN
            } else if go_resp.hovered() {
                AMBER_HOVER
            } else {
                AMBER
            };
            let painter = ui.painter();
            painter.rect_filled(go_rect, CornerRadius::same(12), go_fill);
            if let Some(progress) = flash {
                let spread = 2.0 + progress * 12.0;
                let alpha = ((1.0 - progress) * 120.0) as u8;
                painter.rect_stroke(
                    go_rect.expand(spread),
                    CornerRadius::same(14),
                    Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 180, 84, alpha)),
                    StrokeKind::Inside,
                );
            }
            painter.text(
                egui::pos2(go_rect.center().x, go_rect.top() + 7.0),
                Align2::CENTER_TOP,
                "NEXT",
                FontId::proportional(18.0),
                AMBER_DARK,
            );
            painter.text(
                egui::pos2(go_rect.center().x, go_rect.top() + 32.0),
                Align2::CENTER_TOP,
                shorten(&next_name, 24),
                FontId::proportional(10.0),
                Color32::from_rgb(0x3a, 0x25, 0x08),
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
            .fill(Color32::from_rgb(0x22, 0x13, 0x16))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0x5a, 0x2a, 0x30)))
            .min_size(Vec2::new(0.0, 38.0));
            if ui.add(panic_button).clicked() {
                self.panic();
            }

            ui.add_space(6.0);
            ui.add(Label::new(RichText::new("MASTER").size(9.5).color(DIM2)));
            let mut master_pct = (self.master * 100.0).round();
            let mut master_changed = false;
            ui.scope(|ui| {
                ui.style_mut().spacing.slider_width = 104.0;
                if ui
                    .add(
                        Slider::new(&mut master_pct, 0.0..=100.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    master_changed = true;
                }
            });
            if master_changed {
                self.set_master(master_pct / 100.0);
            }
            ui.add(Label::new(
                RichText::new(format!("{}%", (self.master * 100.0).round() as i32))
                    .size(10.5)
                    .color(DIM),
            ));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let pair_button = Button::new(
                    RichText::new("Pair phone")
                        .size(11.5)
                        .strong()
                        .color(AMBER),
                )
                .fill(Color32::from_rgb(0x20, 0x19, 0x0f))
                .stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x37, 0x1f)));
                if ui.add(pair_button).clicked() {
                    self.open_pair();
                }
                status_chip(ui, dot_color, &mixer_label);
                status_chip_with_color(ui, load_color, &load_text);
            });
        });
    }

    // ---- UI: scenes panel ---------------------------------------------------

    fn scenes_panel(&mut self, ui: &mut Ui) {
        let full = ui.available_size();
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(full.x - 24.0, full.y - 24.0));
                let mut new_scene = false;
                let mut import = false;
                ui.horizontal(|ui| {
                    ui.add(Label::new(
                        RichText::new("SCENES").size(10.5).strong().color(DIM),
                    ));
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
                                    shorten(&self.scenes[next_index].name, 22)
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
                let scenes_snapshot = self.scenes.clone();
                let library = self.library.clone();

                ScrollArea::vertical()
                    .id_salt("scenes_scroll")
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
                                    Some((index == 0, index + 1 == scenes_snapshot.len())),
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

                ui.add_space(4.0);
                ui.separator();
                ui.horizontal(|ui| {
                    let stop = Button::new(
                        RichText::new("Stop all sounds")
                            .size(11.0)
                            .color(Color32::from_rgb(0xff, 0x9a, 0xa4)),
                    )
                    .fill(Color32::from_rgb(0x1c, 0x14, 0x17))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x26, 0x2c)))
                    .small();
                    if ui.add(stop).clicked() {
                        self.stop_all_sounds();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(Label::new(
                            RichText::new(format!(
                                "{} scene{} - {} sound{}",
                                self.scenes.len(),
                                if self.scenes.len() == 1 { "" } else { "s" },
                                self.library.len(),
                                if self.library.len() == 1 { "" } else { "s" }
                            ))
                            .size(10.0)
                            .color(DIM2),
                        ));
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
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(full.x - 24.0, full.y - 24.0));

                let scene_label = self.active_scene_label();
                let active_scene = self.active_scene().cloned();
                let scene_sounds = match &active_scene {
                    Some(scene) => scene
                        .tracks
                        .iter()
                        .filter_map(|id| self.track_index.get(id).cloned())
                        .collect::<Vec<_>>(),
                    None => self.library.clone(),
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
                    ui.add(Label::new(
                        RichText::new("PADS").size(10.5).strong().color(DIM),
                    ));
                    amber_chip(ui, &shorten(&scene_label, 28));
                    ui.add(Label::new(
                        RichText::new(format!(
                            "{} sound{}",
                            filtered.len(),
                            if filtered.len() == 1 { "" } else { "s" }
                        ))
                        .size(10.0)
                        .color(DIM2),
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(small_button("Open folder")).clicked() {
                            reveal_clicked = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let edit_enabled = active_scene.is_some();
                    let button_width = 96.0;
                    let search_width = (ui.available_width() - button_width - 12.0).max(80.0);
                    ui.add(
                        TextEdit::singleline(&mut self.pad_search)
                            .hint_text("Filter sounds...")
                            .desired_width(search_width),
                    );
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
                            ui.horizontal(|ui| {
                                let width = ui.available_width();
                                ui.add_space((width - 300.0).max(0.0) / 2.0);
                                if ui.add(primary_button("Import .zip")).clicked() {
                                    import_clicked = true;
                                }
                                if secondary_button(ui, "Open library folder").clicked() {
                                    reveal_clicked = true;
                                }
                            });
                            if let Some(info) = &self.info {
                                ui.add_space(8.0);
                                ui.add(Label::new(
                                    RichText::new(&info.library_dir).size(10.0).color(DIM2),
                                ));
                            }
                        });
                    }
                } else {
                    if self.scenes_loaded && self.scenes.is_empty() {
                        Frame::new()
                            .fill(PANEL2)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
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
                        let available = (ui.available_width() - 12.0).max(120.0);
                        let min_pad = 148.0;
                        let cols = (((available + gap) / (min_pad + gap)).floor() as usize).max(1);
                        let pad_w = ((available - gap * (cols as f32 - 1.0)) / cols as f32).max(110.0);
                        let mut clicked_pad: Option<usize> = None;
                        ScrollArea::vertical()
                            .id_salt("pads_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                Grid::new("pads_grid")
                                    .num_columns(cols)
                                    .spacing(Vec2::new(gap, gap))
                                    .show(ui, |ui| {
                                        for (index, pad) in pads.iter().enumerate() {
                                            if pad_cell(ui, pad, pad_w) {
                                                clicked_pad = Some(index);
                                            }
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
        Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(full.x - 24.0, full.y - 24.0));
                ui.horizontal(|ui| {
                    ui.add(Label::new(
                        RichText::new("NOW PLAYING").size(10.5).strong().color(DIM),
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let count = self.engine.active_count();
                        if count > 0 {
                            ui.add(Label::new(
                                RichText::new(format!(
                                    "{count} live"
                                ))
                                .size(10.0)
                                .color(AMBER),
                            ));
                        }
                    });
                });
                ui.add_space(8.0);

                let rows: Vec<LiveRow> = self
                    .engine
                    .list()
                    .iter()
                    .map(|inst| LiveRow {
                        iid: inst.iid,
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
                        ui.add(Label::new(
                            RichText::new("Sounds you trigger show up here.").size(10.5).color(DIM2),
                        ));
                    });
                } else {
                    let mut actions: Vec<LiveAction> = Vec::new();
                    ScrollArea::vertical()
                        .id_salt("playing_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for row in &rows {
                                Frame::new()
                                    .fill(PANEL2)
                                    .stroke(Stroke::new(1.0, LINE))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(9))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                Label::new(
                                                    RichText::new(&row.name)
                                                        .size(12.5)
                                                        .strong()
                                                        .color(TEXT),
                                                )
                                                .truncate(),
                                            );
                                            if let Some(scene) = &row.scene {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.add(Label::new(
                                                            RichText::new(shorten(scene, 16))
                                                                .size(9.5)
                                                                .color(DIM2),
                                                        ));
                                                    },
                                                );
                                            }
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
                                            Color32::from_rgb(0x0d, 0x10, 0x14),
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
                                            ui.add(Label::new(
                                                RichText::new(format!(
                                                    "{} / {}",
                                                    fmt_time(row.pos),
                                                    fmt_time(row.duration)
                                                ))
                                                .size(9.5)
                                                .color(DIM),
                                            ));
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.add(Label::new(
                                                        RichText::new(if row.looping {
                                                            "LOOP"
                                                        } else {
                                                            "ONE-SHOT"
                                                        })
                                                        .size(9.0)
                                                        .color(if row.looping { AMBER } else { DIM2 }),
                                                    ));
                                                },
                                            );
                                        });
                                        ui.add_space(2.0);
                                        ui.horizontal(|ui| {
                                            let mut volume_pct = if row.muted {
                                                0.0
                                            } else {
                                                row.gain * 100.0
                                            };
                                            ui.style_mut().spacing.slider_width = 74.0;
                                            if ui
                                                .add(
                                                    Slider::new(&mut volume_pct, 0.0..=150.0)
                                                        .show_value(false)
                                                        .trailing_fill(true),
                                                )
                                                .changed()
                                            {
                                                actions.push(LiveAction::Gain(
                                                    row.iid,
                                                    volume_pct / 100.0,
                                                ));
                                            }
                                            if ui
                                                .add(small_button(if row.muted {
                                                    "UNMUTE"
                                                } else {
                                                    "MUTE"
                                                }))
                                                .clicked()
                                            {
                                                actions.push(LiveAction::Mute(row.iid, !row.muted));
                                            }
                                            if ui
                                                .add(small_button(if row.looping {
                                                    "LOOP"
                                                } else {
                                                    "ONE-SHOT"
                                                }))
                                                .clicked()
                                            {
                                                actions.push(LiveAction::Loop(row.iid, !row.looping));
                                            }
                                            if ui.add(small_button("STOP")).clicked() {
                                                actions.push(LiveAction::Stop(row.iid));
                                            }
                                        });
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

        let tracks = self.library.clone();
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

        let modal = egui::Modal::new(egui::Id::unique("scene_editor")).show(ctx, |ui| {
            ui.set_width(440.0);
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
                let width = (ui.available_width() - 64.0).max(80.0);
                ui.add(
                    TextEdit::singleline(&mut editor.filter)
                        .hint_text("Filter sounds...")
                        .desired_width(width),
                );
                if ui.add(small_button("Clear")).clicked() {
                    editor.filter.clear();
                }
            });
            ui.add_space(6.0);
            ScrollArea::vertical()
                .id_salt("pick_scroll")
                .max_height(250.0)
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
                                let mut checked = editor.selected.contains(&track.id);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        editor.selected.insert(track.id.clone());
                                    } else {
                                        editor.selected.remove(&track.id);
                                    }
                                }
                                ui.add(
                                    Label::new(
                                        RichText::new(&track.name).size(12.0).color(TEXT),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add(Label::new(
                                        RichText::new(if track.folder.is_empty() {
                                            "Library"
                                        } else {
                                            track.folder.as_str()
                                        })
                                        .size(9.5)
                                        .color(DIM2),
                                    ));
                                });
                            });
                        });
                    }
                });
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.add(Label::new(
                    RichText::new(format!(
                        "{} sound{} selected",
                        editor.selected.len(),
                        if editor.selected.len() == 1 { "" } else { "s" }
                    ))
                    .size(10.5)
                    .color(DIM),
                ));
                if is_edit
                    && ui
                        .add(
                            Button::new(
                                RichText::new("Delete scene")
                                    .size(11.0)
                                    .color(Color32::from_rgb(0xff, 0x9a, 0xa4)),
                            )
                            .fill(Color32::from_rgb(0x1c, 0x14, 0x17))
                            .stroke(Stroke::new(1.0, Color32::from_rgb(0x4a, 0x26, 0x2c)))
                            .small(),
                        )
                        .clicked()
                {
                    delete = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Save scene")).clicked() {
                        submit = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        closed = true;
                    }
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
        let modal = egui::Modal::new(egui::Id::unique("confirm_delete")).show(ctx, |ui| {
            ui.set_width(360.0);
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
            self.confirm_delete = None;
            self.delete_scene(&scene);
        } else if cancel || modal.should_close() {
            self.confirm_delete = None;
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
        let mut close = false;

        let modal = egui::Modal::new(egui::Id::unique("pairing")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.add(Label::new(
                RichText::new("Connect a phone").size(16.0).strong().color(TEXT),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "On the same Wi-Fi the Android app finds this laptop by itself. If discovery is blocked, enter the server address shown below by hand. The mixer lists every live track with its position, scene and a fader of its own.",
                    )
                    .size(11.5)
                    .color(DIM),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            if let Some(pairing) = &pairing {
                let server_url = server_url_from_pairing(&pairing.url);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        draw_qr(ui, &server_url, 176.0);
                        ui.add_space(3.0);
                        ui.add(Label::new(
                            RichText::new("Server address").size(10.0).color(DIM),
                        ));
                    });
                    if let Some(app_url) = &pairing.app_url {
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            draw_qr(ui, app_url, 176.0);
                            ui.add_space(3.0);
                            ui.add(Label::new(
                                RichText::new("Android app (.apk)").size(10.0).color(DIM),
                            ));
                        });
                    }
                });
                ui.add_space(8.0);
                ui.add(Label::new(
                    RichText::new(&server_url).monospace().size(11.0).color(TEXT),
                ));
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
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add(small_button("Copy address")).clicked() {
                        copy_url = Some(server_url);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(primary_button("Done")).clicked() {
                            close = true;
                        }
                    });
                });
            } else if let Some(err) = &error {
                ui.add(Label::new(
                    RichText::new(format!("Could not create pairing code: {err}"))
                        .size(12.0)
                        .color(RED_SOFT),
                ));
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
        egui::Area::new(egui::Id::unique("toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::from_rgb(0x1e, 0x24, 0x2c))
                    .stroke(Stroke::new(1.0, LINE2))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(&toast.message).size(12.0).color(color)));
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
        let card = egui::Rect::from_center_size(full.center(), Vec2::new(430.0, 86.0));
        painter.rect_filled(card, CornerRadius::same(14), PANEL2);
        painter.rect_stroke(
            card,
            CornerRadius::same(14),
            Stroke::new(1.0, LINE2),
            StrokeKind::Inside,
        );
        painter.text(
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

        egui::Panel::top("topbar")
            .exact_size(66.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(TOPBAR)
                    .stroke(Stroke::new(1.0, LINE))
                    .inner_margin(Margin::symmetric(14, 0)),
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
            .exact_size(296.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.playing_panel(ui));

        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.pads_panel(ui));

        self.scene_editor_modal(&ctx);
        self.confirm_delete_modal(&ctx);
        self.pairing_modal(&ctx);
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
    let fill = if active {
        Color32::from_rgb(0x1f, 0x19, 0x10)
    } else {
        PANEL2
    };
    let stroke_color = if active { Color32::from_rgb(0x6b, 0x4a, 0x21) } else { LINE };
    let row = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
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
                    ui.add(Label::new(
                        RichText::new(name).size(12.5).strong().color(TEXT),
                    ));
                    ui.add(Label::new(
                        RichText::new(sub)
                            .size(9.5)
                            .color(if playing { GREEN } else { DIM2 }),
                    ));
                });
                if let Some((first, last)) = actions {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if mini_action_button(ui, "x", if active { RED } else { DIM2 })
                            .on_hover_text("Delete scene")
                            .clicked()
                        {
                            action = Some(RowActionKind::Delete);
                        }
                        if mini_action_button(ui, "E", DIM)
                            .on_hover_text("Edit scene")
                            .clicked()
                        {
                            action = Some(RowActionKind::Edit);
                        }
                        if ui
                            .add_enabled(
                                !last,
                                Button::new(RichText::new("v").size(10.0))
                                    .min_size(Vec2::new(20.0, 20.0))
                                    .fill(BTN_BG)
                                    .stroke(Stroke::new(1.0, LINE)),
                            )
                            .on_hover_text("Move scene down")
                            .clicked()
                        {
                            action = Some(RowActionKind::Down);
                        }
                        if ui
                            .add_enabled(
                                !first,
                                Button::new(RichText::new("^").size(10.0))
                                    .min_size(Vec2::new(20.0, 20.0))
                                    .fill(BTN_BG)
                                    .stroke(Stroke::new(1.0, LINE)),
                            )
                            .on_hover_text("Move scene up")
                            .clicked()
                        {
                            action = Some(RowActionKind::Up);
                        }
                    });
                }
            });
        });
    let actions_width = if actions.is_some() { 96.0 } else { 0.0 };
    let rect = row.response.rect;
    let click_rect = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right() - actions_width, rect.bottom()),
    );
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
            CornerRadius::same(10),
            Stroke::new(1.0, LINE2),
            StrokeKind::Inside,
        );
    }
    let _ = playing;
    SceneRowResult { select, action }
}

fn pad_cell(ui: &mut Ui, pad: &PadView, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 76.0), Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let fill = if pad.playing {
        if pressed {
            Color32::from_rgb(0x45, 0x33, 0x18)
        } else {
            Color32::from_rgb(0x3a, 0x2c, 0x16)
        }
    } else if hovered {
        Color32::from_rgb(0x1e, 0x23, 0x2b)
    } else {
        PANEL2
    };
    let border = if pad.playing {
        AMBER
    } else if matches!(pad.status, PadStatus::Error) {
        Color32::from_rgb(0x5a, 0x2a, 0x30)
    } else if hovered {
        LINE2
    } else {
        LINE
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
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
        PadStatus::Ready => (fmt_duration(pad.duration), DIM),
        PadStatus::Loading => ("loading".to_string(), DIM2),
        PadStatus::Error => ("error".to_string(), Color32::from_rgb(0xff, 0x8a, 0x96)),
    };
    painter_with_rect(ui, rect).text(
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
    painter_with_rect(ui, rect).circle_filled(
        rect.right_bottom() + Vec2::new(-12.0, -13.0),
        if pad.playing { 4.0 } else { 3.0 },
        dot_color,
    );
    response.clicked()
}

fn painter_with_rect(ui: &Ui, rect: egui::Rect) -> egui::Painter {
    let painter = ui.painter().with_clip_rect(rect.shrink(2.0));
    painter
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
        .small()
}

fn small_primary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).strong().color(AMBER_DARK))
        .fill(AMBER)
        .stroke(Stroke::NONE)
        .small()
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
        .corner_radius(CornerRadius::same(12))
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
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(text).size(10.5).color(color)));
        });
}

fn amber_chip(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(255, 180, 84, 24))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 180, 84, 60),
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(text).size(10.0).color(AMBER)));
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
