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
use soundy_core::bt_proto::BtStatusSummary;
use soundy_core::midi_proto::{MidiPacket, MidiStatusSummary};
use soundy_core::{
    clean_hotkey, clean_name, icons, natural_cmp, now_ms, random_hex, theme, AddressInfo,
    DesktopState, DuckRole, EqSettings, InfoResponse, LibraryResponse, MixerCommand,
    MixerPermission, NextSceneState, PadCategory, PairingResponse, Scene, SceneState, ScriptCue,
    ThemeConfig, ThemePalette, ThemePreset, Track, TrackBookmark, TrackConfig, TrackDefaults,
    TrackEditRequest, TrackState, UpdateCheck,
};

use crate::audio::{
    list_output_devices, suggested_normalize_db, Decoded, MasterDsp, PlayOptions, SoundEngine,
};
use crate::bt::{BtEvent, BtHandle, BtSyncSnapshot};
use crate::midi::{MidiEvent, MidiHandle};
use crate::net::{spawn_net, ImportSource, NetConfig, NetEvent, NetHandle};
use crate::pdf_view::PdfViewerState;
use crate::prefs::{
    AnimationStyle, GestureAction, GestureMap, MidiBinding, MidiSourceKind, MidiTarget,
    PadDensity, PreShowCheckItem, Prefs, SavedVoice, SessionSnapshot, ShortcutMap, ShowProfile,
};
use crate::tray::{TrayCommand, TrayHandle};
use crate::usb::UsbSnapshot;

const fn c32(rgb: theme::Rgb) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

#[derive(Clone, Copy)]
struct UiPalette {
    bg: Color32,
    topbar: Color32,
    panel: Color32,
    panel2: Color32,
    input_bg: Color32,
    btn_bg: Color32,
    btn_hover: Color32,
    btn_active: Color32,
    line: Color32,
    line2: Color32,
    line_hover: Color32,
    text: Color32,
    dim: Color32,
    dim2: Color32,
    amber: Color32,
    amber_hover: Color32,
    amber_down: Color32,
    amber_dark: Color32,
    amber_sub: Color32,
    amber_chip_bg: Color32,
    amber_chip_border: Color32,
    amber_row_bg: Color32,
    amber_row_border: Color32,
    amber_playing_bg: Color32,
    amber_playing_press: Color32,
    accent_selection: Color32,
    is_light: bool,
}

impl UiPalette {
    const DEFAULT: Self = Self {
        bg: c32(theme::BG),
        topbar: c32(theme::TOPBAR),
        panel: c32(theme::PANEL),
        panel2: c32(theme::PANEL2),
        input_bg: c32(theme::INPUT_BG),
        btn_bg: c32(theme::BTN_BG),
        btn_hover: c32(theme::BTN_HOVER),
        btn_active: c32(theme::BTN_ACTIVE),
        line: c32(theme::LINE),
        line2: c32(theme::LINE2),
        line_hover: c32(theme::LINE_HOVER),
        text: c32(theme::TEXT),
        dim: c32(theme::DIM),
        dim2: c32(theme::DIM2),
        amber: c32(theme::AMBER),
        amber_hover: c32(theme::AMBER_HOVER),
        amber_down: c32(theme::AMBER_DOWN),
        amber_dark: c32(theme::AMBER_DARK),
        amber_sub: c32(theme::AMBER_SUB),
        amber_chip_bg: c32(theme::AMBER_CHIP_BG),
        amber_chip_border: c32(theme::AMBER_CHIP_BORDER),
        amber_row_bg: c32(theme::AMBER_ROW_BG),
        amber_row_border: c32(theme::AMBER_ROW_BORDER),
        amber_playing_bg: c32(theme::AMBER_PLAYING_BG),
        amber_playing_press: c32(theme::AMBER_PLAYING_PRESS),
        accent_selection: Color32::from_rgb(0x5a, 0x3f, 0x1c),
        is_light: false,
    };

    fn from_theme(p: &ThemePalette) -> Self {
        Self {
            bg: c32(p.bg),
            topbar: c32(p.topbar),
            panel: c32(p.panel),
            panel2: c32(p.panel2),
            input_bg: c32(p.input_bg),
            btn_bg: c32(p.btn_bg),
            btn_hover: c32(p.btn_hover),
            btn_active: c32(p.btn_active),
            line: c32(p.line),
            line2: c32(p.line2),
            line_hover: c32(p.line_hover),
            text: c32(p.text),
            dim: c32(p.dim),
            dim2: c32(p.dim2),
            amber: c32(p.accent),
            amber_hover: c32(p.accent_hover),
            amber_down: c32(p.accent_down),
            amber_dark: c32(p.accent_dark),
            amber_sub: c32(p.accent_sub),
            amber_chip_bg: c32(p.accent_chip_bg),
            amber_chip_border: c32(p.accent_chip_border),
            amber_row_bg: c32(p.accent_row_bg),
            amber_row_border: c32(p.accent_row_border),
            amber_playing_bg: c32(p.accent_playing_bg),
            amber_playing_press: c32(p.accent_playing_press),
            accent_selection: c32(p.accent_selection),
            is_light: p.is_light,
        }
    }
}

#[derive(Clone, Copy)]
struct AnimRuntime {
    enabled: bool,
    style: AnimationStyle,
    speed: f32,
    intensity: f32,
    hover_cards: bool,
    meters: bool,
    toasts_overlays: bool,
}

impl AnimRuntime {
    const DEFAULT: Self = Self {
        enabled: true,
        style: AnimationStyle::Smooth,
        speed: 1.0,
        intensity: 1.0,
        hover_cards: true,
        meters: true,
        toasts_overlays: true,
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimChannel {
    HoverCard,
    Meter,
    Overlay,
    General,
}

std::thread_local! {
    static UI_PAL: std::cell::Cell<UiPalette> = const { std::cell::Cell::new(UiPalette::DEFAULT) };
    static ANIM_PREFS: std::cell::Cell<AnimRuntime> = const { std::cell::Cell::new(AnimRuntime::DEFAULT) };
}

fn pal() -> UiPalette {
    UI_PAL.with(|cell| cell.get())
}

fn set_ui_palette(theme_pal: &ThemePalette) {
    let next = UiPalette::from_theme(theme_pal);
    UI_PAL.with(|cell| cell.set(next));
}

fn set_anim_prefs(prefs: &Prefs) {
    ANIM_PREFS.with(|cell| {
        cell.set(AnimRuntime {
            enabled: prefs.smooth_animations,
            style: prefs.animation_style,
            speed: prefs.animation_speed.clamp(0.35, 3.0),
            intensity: prefs.animation_intensity.clamp(0.2, 2.0),
            hover_cards: prefs.anim_hover_cards,
            meters: prefs.anim_meters,
            toasts_overlays: prefs.anim_toasts_overlays,
        });
    });
}

fn anim_channel_enabled(rt: AnimRuntime, ch: AnimChannel) -> bool {
    if !rt.enabled {
        return false;
    }
    match ch {
        AnimChannel::HoverCard => rt.hover_cards,
        AnimChannel::Meter => rt.meters,
        AnimChannel::Overlay => rt.toasts_overlays,
        AnimChannel::General => true,
    }
}

fn anim_intensity(ch: AnimChannel) -> f32 {
    let rt = ANIM_PREFS.with(|c| c.get());
    if !anim_channel_enabled(rt, ch) {
        return 0.0;
    }
    (rt.intensity * rt.style.intensity_scale()).clamp(0.15, 2.5)
}

fn anim_t_ch(ctx: &egui::Context, id: egui::Id, ch: AnimChannel, value: bool, base_secs: f32) -> f32 {
    let rt = ANIM_PREFS.with(|c| c.get());
    if !anim_channel_enabled(rt, ch) {
        return if value { 1.0 } else { 0.0 };
    }
    let dur = (base_secs * rt.style.duration_scale() / rt.speed).clamp(0.025, 0.75);
    ctx.animate_bool_with_time(id, value, dur)
}

fn anim_f_ch(ctx: &egui::Context, id: egui::Id, ch: AnimChannel, value: f32, base_secs: f32) -> f32 {
    let rt = ANIM_PREFS.with(|c| c.get());
    if !anim_channel_enabled(rt, ch) {
        return value;
    }
    let dur = (base_secs * rt.style.duration_scale() / rt.speed).clamp(0.025, 0.75);
    ctx.animate_value_with_time(id, value, dur)
}

fn anim_t(ctx: &egui::Context, id: egui::Id, value: bool, base_secs: f32) -> f32 {
    anim_t_ch(ctx, id, AnimChannel::General, value, base_secs)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.001 {
        return a;
    }
    if t >= 0.999 {
        return b;
    }
    let mix = |x: u8, y: u8| -> u8 { ((x as f32) + ((y as f32) - (x as f32)) * t).round().clamp(0.0, 255.0) as u8 };
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SettingsTab {
    #[default]
    General,
    Audio,
    Appearance,
    Shortcuts,
    Access,
    Midi,
}

impl SettingsTab {
    const ALL: [SettingsTab; 6] = [
        SettingsTab::General,
        SettingsTab::Audio,
        SettingsTab::Appearance,
        SettingsTab::Shortcuts,
        SettingsTab::Access,
        SettingsTab::Midi,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::General => "General & Safety",
            SettingsTab::Audio => "Audio & Fades",
            SettingsTab::Appearance => "Themes & Motion",
            SettingsTab::Shortcuts => "Shortcuts",
            SettingsTab::Access => "Access & Phone",
            SettingsTab::Midi => "MIDI",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            SettingsTab::General => icons::TUNE,
            SettingsTab::Audio => icons::GRAPHIC_EQ,
            SettingsTab::Appearance => icons::PALETTE,
            SettingsTab::Shortcuts => icons::KEYBOARD,
            SettingsTab::Access => icons::QR_CODE,
            SettingsTab::Midi => icons::PIANO,
        }
    }
}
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
    hotkey: String,
    note: String,
    listening_hotkey: bool,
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
    fade_out: f32,
    delay_secs: f32,
    duck_role: DuckRole,
    duck_depth: f32,
    hotkey: String,
    listening_hotkey: bool,
    category: PadCategory,
    color: Option<[u8; 3]>,
    eq: EqSettings,
    normalize_db: Option<f32>,
    note: String,
    bookmarks: Vec<TrackBookmark>,
    new_bm_label: String,
    new_bm_time: String,
    scenes_checked: HashSet<String>,
    focus: bool,
}

#[derive(Clone, Debug)]
struct SoundCheckEntry {
    track_id: String,
    name: String,
    peak_dbfs: f32,
    rms_dbfs: f32,
    suggested_db: f32,
    current_norm_db: Option<f32>,
    status: &'static str,
}

struct AccessModal {
    pin_input: String,
    permission: MixerPermission,
}

#[derive(Clone, Copy)]
struct SceneDrag(usize);

#[derive(Clone, Copy)]
struct PadDrag(usize);

#[derive(Clone, Copy)]
struct EditorOrderDrag(usize);

struct AudioSettingsModal {
    devices: Vec<String>,
    main_device: Option<String>,
    cue_device: Option<String>,
    stop_all_fade: f32,
    panic_fade: f32,
    crossfade_secs: f32,
}

#[derive(Clone, Debug)]
struct IntegrityIssue {
    severity: &'static str,
    title: String,
    detail: String,
    fix_clean_scene_refs: bool,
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
    armed_stop: bool,
    duration: f32,
    defaults: TrackDefaults,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptPaneMode {
    Split,
    CuesOnly,
    PdfOnly,
}

struct CueEditorModal {
    edit_index: Option<usize>,
    id: String,
    cue_number: String,
    title: String,
    note: String,
    scene_id: Option<String>,
    track_id: Option<String>,
    crossfade: bool,
    pdf_page_str: String,
    focus: bool,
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
    peak: f32,
    pending_delay: f32,
    peaks: Option<Arc<[f32]>>,
}

enum LiveAction {
    Gain(u64, f32),
    Mute(u64, bool),
    Loop(u64, bool),
    Seek(u64, f32),
    FadeOut(u64, f32),
    Stop(u64),
    EditTrack(String),
    ToggleQuickEq(u64),
    AddBookmark(String, f32),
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
    audio_settings: Option<AudioSettingsModal>,
    access_modal: Option<AccessModal>,
    usb_open: bool,
    usb_snapshot: UsbSnapshot,
    usb_busy: bool,
    midi: Option<MidiHandle>,
    midi_rx: Option<Receiver<MidiEvent>>,
    midi_summary: MidiStatusSummary,
    midi_modal_open: bool,
    midi_learn_target: Option<MidiTarget>,
    midi_guide_open: bool,
    last_midi_seen: Option<String>,
    bt: Option<BtHandle>,
    bt_rx: Option<Receiver<BtEvent>>,
    bt_summary: BtStatusSummary,
    bt_open: bool,
    tray: Option<TrayHandle>,
    quitting_from_tray: bool,
    update_open: bool,
    update_checking: bool,
    update_downloading: bool,
    update_checked_startup: bool,
    update_sync_apk: bool,
    update_info: Option<UpdateCheck>,
    update_error: Option<String>,
    update_progress: Option<(String, u64, u64)>,
    diagnostics_open: bool,
    integrity_issues: Vec<IntegrityIssue>,
    logs: VecDeque<String>,
    cues: Vec<ScriptCue>,
    cue_index: Option<usize>,
    script_open: bool,
    script_mode: ScriptPaneMode,
    cue_editor: Option<CueEditorModal>,
    shortcuts_open: bool,
    shortcut_listening: Option<usize>,
    pdf: PdfViewerState,
    pdf_restored: bool,
    pdf_page_input: String,
    double_tap_armed: HashMap<String, Instant>,
    detached_pads_open: bool,
    restore_session: Option<SessionSnapshot>,
    last_session_snap: Instant,
    applied_theme: Option<ThemeConfig>,
    themes_open: bool,
    settings_open: bool,
    settings_tab: SettingsTab,
    settings_devices: Vec<String>,
    sound_check_open: bool,
    sound_check_entries: Vec<SoundCheckEntry>,
    sound_check_new_item: String,
    quick_eq_iid: Option<u64>,
    quick_eq_dirty: Option<(String, EqSettings, Instant)>,
    pending_restore_voices: Vec<SavedVoice>,
    shortcut_escape_consumed: bool,
    hovered_pad_id: Option<String>,
    frame_hovered_pad: Option<String>,
    scene_swipe_pull: f32,
    horiz_swipe_pull: f32,
    scene_swipe_last_scroll: Option<Instant>,
    scene_swipe_cooldown: Option<Instant>,
    scroll_zone_at_top: bool,
    scroll_zone_at_bottom: bool,
    pads_area_hovered: bool,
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
        let engine = SoundEngine::with_devices(
            master,
            prefs.main_device.clone(),
            prefs.cue_device.clone(),
        );
        engine.set_master_dsp(MasterDsp {
            eq: prefs.master_dsp.eq,
            limiter_enabled: prefs.master_dsp.limiter_enabled,
            limiter_ceiling_db: prefs.master_dsp.limiter_ceiling_db,
        });
        let (scene_id, had_saved_scene) = match prefs.saved_scene() {
            Some(selection) => (selection, true),
            None => (None, false),
        };
        let now = Instant::now();
        let restore_session = if persist_prefs {
            SessionSnapshot::load_unclean()
        } else {
            None
        };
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
            audio_settings: None,
            access_modal: None,
            usb_open: false,
            usb_snapshot: UsbSnapshot::default(),
            usb_busy: false,
            midi: None,
            midi_rx: None,
            midi_summary: MidiStatusSummary::default(),
            midi_modal_open: false,
            midi_learn_target: None,
            midi_guide_open: false,
            last_midi_seen: None,
            bt: None,
            bt_rx: None,
            bt_summary: BtStatusSummary::default(),
            bt_open: false,
            tray: None,
            quitting_from_tray: false,
            update_open: false,
            update_checking: false,
            update_downloading: false,
            update_checked_startup: false,
            update_sync_apk: true,
            update_info: None,
            update_error: None,
            update_progress: None,
            diagnostics_open: false,
            integrity_issues: Vec::new(),
            logs: VecDeque::with_capacity(200),
            cues: Vec::new(),
            cue_index: None,
            script_open: false,
            script_mode: ScriptPaneMode::Split,
            cue_editor: None,
            shortcuts_open: false,
            shortcut_listening: None,
            pdf: PdfViewerState::default(),
            pdf_restored: false,
            pdf_page_input: "1".to_string(),
            double_tap_armed: HashMap::new(),
            detached_pads_open: false,
            restore_session,
            last_session_snap: now,
            applied_theme: None,
            themes_open: false,
            settings_open: false,
            settings_tab: SettingsTab::General,
            settings_devices: Vec::new(),
            sound_check_open: false,
            sound_check_entries: Vec::new(),
            sound_check_new_item: String::new(),
            quick_eq_iid: None,
            quick_eq_dirty: None,
            pending_restore_voices: Vec::new(),
            shortcut_escape_consumed: false,
            hovered_pad_id: None,
            frame_hovered_pad: None,
            scene_swipe_pull: 0.0,
            horiz_swipe_pull: 0.0,
            scene_swipe_last_scroll: None,
            scene_swipe_cooldown: None,
            scroll_zone_at_top: false,
            scroll_zone_at_bottom: false,
            pads_area_hovered: false,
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
        let mut had = false;
        while let Ok(event) = self.events.try_recv() {
            had = true;
            self.handle_event(event);
        }
        if had {
            self.sync_bt_snapshot();
        }
    }

    fn drain_bt(&mut self) {
        let mut cmds = Vec::new();
        if let Some(rx) = &self.bt_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    BtEvent::Status(summary) => self.bt_summary = summary,
                    BtEvent::Command(cmd) => cmds.push(cmd),
                }
            }
        }
        for cmd in cmds {
            self.handle_command(cmd);
        }
    }

    fn handle_event(&mut self, event: NetEvent) {
        match event {
            NetEvent::Info(info) => {
                let first = self.info.is_none();
                let port = info.port;
                if self.persist_prefs && !info.library_dir.is_empty() {
                    let p = PathBuf::from(&info.library_dir);
                    let show_name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| "Library".to_string());
                    self.prefs.register_show(show_name, info.library_dir.clone());
                    self.prefs_dirty = true;
                }
                if let Some(midi) = &self.midi {
                    midi.send_info(info.clone());
                }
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
            NetEvent::Cues(cues) => {
                self.cues = cues;
                if let Some(idx) = self.cue_index {
                    if self.cues.is_empty() {
                        self.cue_index = None;
                    } else if idx >= self.cues.len() {
                        self.cue_index = Some(self.cues.len() - 1);
                    }
                }
            }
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
                        let mut cues_changed = false;
                        for cue in &mut self.cues {
                            if cue.track_id.as_deref() == Some(old_id.as_str()) {
                                cue.track_id = Some(new_track.id.clone());
                                cues_changed = true;
                            }
                        }
                        if cues_changed {
                            self.net.put_cues(self.cues.clone());
                        }
                        self.engine
                            .rename_track(&old_id, &new_track.id, &new_track.name);
                    } else {
                        self.engine
                            .rename_track(&old_id, &new_track.id, &new_track.name);
                    }
                    self.track_config = resp.config;
                    self.set_scenes(resp.scenes);
                    if self
                        .pending_track_scenes
                        .as_ref()
                        .map(|(pid, _)| pid == &old_id)
                        .unwrap_or(false)
                    {
                        if let Some((_, target_scenes)) = self.pending_track_scenes.take() {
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
                    self.engine.stop_track(&track_id, Some(0.05));
                    self.decoded.remove(&track_id);
                    self.double_tap_armed.remove(&track_id);
                    for cue in &mut self.cues {
                        if cue.track_id.as_deref() == Some(track_id.as_str()) {
                            cue.track_id = None;
                        }
                    }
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
            NetEvent::ExportDone(result) => match result {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string());
                    self.show_toast(format!("Exported Show Pack \"{name}\""), false);
                }
                Err(err) => self.show_toast(format!("Export failed: {err}"), true),
            },
            NetEvent::AccessUpdated(result) => match result {
                Ok(()) => {
                    if self.pair_open {
                        self.net.fetch_pairing();
                    }
                    self.show_toast("Updated phone access & PIN settings", false);
                }
                Err(err) => self.show_toast(format!("Could not update access: {err}"), true),
            },
            NetEvent::ShowSwitched(new_dir) => {
                self.engine.stop_all(0.05);
                self.engine.stop_all_cues();
                self.library.clear();
                self.track_index.clear();
                self.track_config = TrackConfig::default();
                self.decoded.clear();
                self.scenes.clear();
                self.scenes_loaded = false;
                self.scene_id = None;
                let label = new_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| new_dir.display().to_string());
                self.show_toast(format!("Switched show to \"{label}\""), false);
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
            NetEvent::UpdateChecked(result) => {
                self.update_checking = false;
                match result {
                    Ok(check) => {
                        let avail = check.update_available;
                        let latest = check.latest_version.clone();
                        self.update_info = Some(check);
                        self.update_error = None;
                        if avail && self.update_open {
                            self.show_toast(format!("Soundy v{latest} is available!"), false);
                        }
                    }
                    Err(err) => {
                        self.update_error = Some(err.clone());
                        if self.update_open {
                            self.show_toast(format!("Update check failed: {err}"), true);
                        }
                    }
                }
            }
            NetEvent::UpdateProgress {
                stage,
                downloaded,
                total,
            } => {
                self.update_progress = Some((stage, downloaded, total));
            }
            NetEvent::UpdateReady(result) => {
                self.update_downloading = false;
                self.update_progress = None;
                match result {
                    Ok(staged_exe) => {
                        if let Err(err) = self.apply_self_update_and_relaunch(&staged_exe) {
                            self.update_error = Some(err.clone());
                            self.show_toast(format!("Could not install update: {err}"), true);
                        }
                    }
                    Err(err) => {
                        self.update_error = Some(err.clone());
                        self.show_toast(format!("Update download failed: {err}"), true);
                    }
                }
            }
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
            MixerCommand::Loop { iid, value } => {
                if self.engine.set_loop(iid, value) {
                    self.request_state();
                }
            }
            MixerCommand::Seek { iid, pos } => {
                if self.engine.seek(iid, pos) {
                    self.request_state();
                }
            }
            MixerCommand::Stop { iid } => {
                if self.engine.stop_with_default_fade(iid) {
                    self.request_state();
                }
            }
            MixerCommand::FadeOut { iid, duration } => {
                let fade = duration.unwrap_or(2.0).clamp(0.1, 10.0);
                if self.engine.stop(iid, fade) {
                    self.request_state();
                }
            }
            MixerCommand::Master { value } => self.set_master(value),
            MixerCommand::MasterMute { value } => self.set_master_muted(value),
            MixerCommand::Play { track_id, scene_id } => {
                if let Some(sid) = scene_id {
                    self.select_scene(Some(sid));
                }
                self.play_track(&track_id, None);
            }
            MixerCommand::StopTrack { track_id } => {
                if self.engine.stop_track(&track_id, None) > 0 {
                    self.request_state();
                }
            }
            MixerCommand::SelectScene { scene_id } => self.select_scene(scene_id),
            MixerCommand::CrossfadeScene { scene_id, duration } => {
                let fade = duration.unwrap_or(self.prefs.crossfade_secs).clamp(0.1, 10.0);
                self.crossfade_to_scene(Some(scene_id), fade);
            }
            MixerCommand::CrossfadeNext { duration } => {
                let fade = duration.unwrap_or(self.prefs.crossfade_secs).clamp(0.1, 10.0);
                self.crossfade_next(Some(fade));
            }
            MixerCommand::NextScene => self.next_scene(),
            MixerCommand::PrevScene => self.previous_scene(),
            MixerCommand::StopAll => self.stop_all_sounds(),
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
            return ("No sounds yet".to_string(), pal().dim);
        }
        let (ready, loading, failed) = self.decode_counts();
        if loading > 0 {
            (
                format!("Loading {}/{}...", total - loading, total),
                pal().amber,
            )
        } else if failed > 0 {
            (
                format!("{} ready - {} failed", ready, failed),
                pal().amber,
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
        let state = self.build_state();
        if let Some(midi) = &self.midi {
            midi.send_state(state.clone());
        }
        if let Some(bt) = &self.bt {
            bt.send_state(state.clone(), self.mixers, self.desktops);
        }
        self.net.send_state(state);
    }

    fn sync_bt_snapshot(&self) {
        let Some(bt) = &self.bt else {
            return;
        };
        let Some(info) = &self.info else {
            return;
        };
        bt.sync_snapshot(BtSyncSnapshot {
            info: info.clone(),
            library: LibraryResponse {
                tracks: self.library.clone(),
                scenes: self.scenes.clone(),
            },
            track_config: self.track_config.clone(),
            pin: self.prefs.pairing_pin.clone(),
            permission: self.prefs.mixer_permission,
        });
    }

    fn build_state(&self) -> DesktopState {
        let index = self
            .scene_id
            .as_ref()
            .and_then(|id| self.scenes.iter().position(|scene| &scene.id == id));
        let next = self.next_scene_target();
        DesktopState {
            master: self.master,
            master_muted: self.engine.master_muted,
            master_peak: self.engine.master_peak,
            master_clipping: self.engine.master_clipping,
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
                    peak: inst.peak,
                    pending_delay: inst.pending_delay,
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
            theme: Some(self.prefs.theme_config()),
            sent_at: now_ms(),
        }
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        if self.logs.len() >= 200 {
            self.logs.pop_front();
        }
        self.logs.push_back(msg.into());
    }

    fn show_toast(&mut self, message: impl Into<String>, error: bool) {
        let msg = message.into();
        if error {
            self.push_log(format!("[ERR] {msg}"));
        } else {
            self.push_log(format!("[INFO] {msg}"));
        }
        self.toast = Some(Toast {
            message: msg,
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

    fn set_master_muted(&mut self, muted: bool) {
        self.engine.set_master_muted(muted);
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

    fn crossfade_next(&mut self, duration: Option<f32>) {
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
        let fade = duration.unwrap_or(self.prefs.crossfade_secs).clamp(0.1, 10.0);
        let id = self.scenes[index].id.clone();
        self.crossfade_to_scene(Some(id), fade);
    }

    fn crossfade_to_scene(&mut self, scene_id: Option<String>, fade: f32) {
        let fade = fade.clamp(0.1, 10.0);
        let stopped = self.engine.stop_all(fade);
        self.select_scene(scene_id.clone());
        let first_playable = scene_id.as_ref().and_then(|sid| {
            self.scenes
                .iter()
                .find(|s| &s.id == sid)
                .and_then(|s| s.tracks.iter().find(|tid| self.track_index.contains_key(tid.as_str())).cloned())
        });
        if let Some(tid) = first_playable {
            self.play_track_with_overrides(&tid, None, Some(fade));
        } else if stopped > 0 {
            self.request_state();
        }
        self.go_flash = Some(Instant::now());
        self.push_log(format!("Crossfaded scene ({fade:.1}s)"));
    }

    fn track_is_ready(&self, track_id: &str) -> bool {
        self.track_index.contains_key(track_id)
            && matches!(self.decoded.get(track_id), Some(DecodedSlot::Ready { .. }))
    }

    fn crossfade_to_track(&mut self, track_id: &str, force_loop: Option<bool>, fade: f32) {
        if !self.track_is_ready(track_id) {
            self.play_track_with_overrides(track_id, force_loop, Some(fade));
            return;
        }
        let fade = fade.clamp(0.1, 10.0);
        self.engine.stop_all(fade);
        self.play_track_with_overrides(track_id, force_loop, Some(fade));
        self.push_log(format!("Crossfaded to track {track_id} ({fade:.1}s)"));
    }

    fn cut_to_track(&mut self, track_id: &str) {
        if !self.track_is_ready(track_id) {
            self.play_track_with_overrides(track_id, None, Some(0.01));
            return;
        }
        self.engine.stop_all(0.02);
        self.play_track_with_overrides(track_id, None, Some(0.01));
        self.push_log(format!("Cut into track {track_id}"));
    }

    fn perform_pad_hover_action(&mut self, track_id: &str, action: HoverPadAction) {
        let playing = self
            .engine
            .list()
            .iter()
            .any(|inst| inst.track_id == track_id);
        match action {
            HoverPadAction::Fade => {
                if playing {
                    self.engine.stop_track(track_id, Some(2.0));
                    self.request_state();
                } else {
                    self.play_track_with_overrides(track_id, None, Some(2.0));
                }
            }
            HoverPadAction::Crossfade => {
                self.crossfade_to_track(track_id, None, self.prefs.crossfade_secs);
            }
            HoverPadAction::Cut => {
                self.cut_to_track(track_id);
            }
            HoverPadAction::StopOrLoop => {
                if playing {
                    self.engine.stop_track(track_id, None);
                    self.request_state();
                } else {
                    self.play_track(track_id, Some(true));
                }
            }
        }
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

    fn reorder_scene_to(&mut self, from: usize, to: usize) {
        if from >= self.scenes.len() || to >= self.scenes.len() || from == to {
            return;
        }
        let mut next = self.scenes.clone();
        let scene = next.remove(from);
        next.insert(to, scene);
        self.save_scenes(next, None);
    }

    fn reorder_pad_to(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        if let Some(scene_id) = self.scene_id.clone() {
            let mut next_scenes = self.scenes.clone();
            let Some(scene) = next_scenes.iter_mut().find(|s| s.id == scene_id) else {
                return;
            };
            let visible_ids: Vec<String> = scene
                .tracks
                .iter()
                .filter(|id| self.track_index.contains_key(id.as_str()))
                .cloned()
                .collect();
            if from >= visible_ids.len() || to >= visible_ids.len() {
                return;
            }
            let moving_id = visible_ids[from].clone();
            let target_id = visible_ids[to].clone();
            let Some(orig_from) = scene.tracks.iter().position(|id| id == &moving_id) else {
                return;
            };
            let item = scene.tracks.remove(orig_from);
            let target_pos = scene
                .tracks
                .iter()
                .position(|id| id == &target_id)
                .unwrap_or(scene.tracks.len());
            let insert_at = if from < to {
                (target_pos + 1).min(scene.tracks.len())
            } else {
                target_pos
            };
            scene.tracks.insert(insert_at, item);
            self.save_scenes(next_scenes, None);
        } else {
            let mut order: Vec<String> = self
                .ordered_library()
                .into_iter()
                .map(|t| t.id)
                .collect();
            if from >= order.len() || to >= order.len() {
                return;
            }
            let item = order.remove(from);
            order.insert(to, item);
            self.track_config.order = order.clone();
            self.net.put_track_order(order);
        }
    }

    fn duplicate_scene(&mut self, scene: &Scene) {
        if self.deny_if_locked() {
            return;
        }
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
                hotkey: None,
                note: scene.note.clone(),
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
        if self.deny_if_locked() {
            return;
        }
        let editor = match scene {
            Some(scene) => SceneEditor {
                scene_id: Some(scene.id.clone()),
                name: scene.name.clone(),
                hotkey: scene.hotkey.clone().unwrap_or_default(),
                note: scene.note.clone(),
                listening_hotkey: false,
                filter: String::new(),
                selected: scene.tracks.iter().cloned().collect(),
                ordered_tracks: scene.tracks.clone(),
                focus_name: true,
            },
            None => SceneEditor {
                scene_id: None,
                name: String::new(),
                hotkey: String::new(),
                note: String::new(),
                listening_hotkey: false,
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
        let cleaned_hotkey = clean_hotkey(&editor.hotkey);
        let cleaned_note: String = editor.note.trim().chars().take(400).collect();
        let is_edit = editor.scene_id.is_some();
        if let Some(scene_id) = editor.scene_id {
            let mut next = self.scenes.clone();
            if let Some(scene) = next.iter_mut().find(|scene| scene.id == scene_id) {
                scene.name = cleaned.clone();
                scene.tracks = tracks;
                scene.hotkey = cleaned_hotkey;
                scene.note = cleaned_note;
            }
            self.save_scenes(next, Some(Some(scene_id)));
        } else {
            let id = new_scene_id(&self.scenes);
            let mut next = self.scenes.clone();
            next.push(Scene {
                id: id.clone(),
                name: cleaned.clone(),
                tracks,
                hotkey: cleaned_hotkey,
                note: cleaned_note,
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
                hotkey: None,
                note: String::new(),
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
            let mut visible: Vec<String> = scene
                .tracks
                .iter()
                .filter(|id| self.track_index.contains_key(id.as_str()))
                .cloned()
                .collect();
            let Some(idx) = visible.iter().position(|id| id == track_id) else {
                return;
            };
            match extreme {
                Some(true) => {
                    let id = visible.remove(idx);
                    visible.insert(0, id);
                }
                Some(false) => {
                    let id = visible.remove(idx);
                    visible.push(id);
                }
                None => {
                    let target = idx as i32 + delta;
                    if target < 0 || target as usize >= visible.len() {
                        return;
                    }
                    visible.swap(idx, target as usize);
                }
            }
            scene.tracks = visible;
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
        if self.deny_if_locked() {
            return;
        }
        self.rename_scene = Some(RenameSceneModal {
            scene_id: scene.id.clone(),
            name: scene.name.clone(),
            focus: true,
        });
    }

    fn open_rename_sound(&mut self, track: &Track) {
        if self.deny_if_locked() {
            return;
        }
        self.rename_sound = Some(RenameSoundModal {
            track_id: track.id.clone(),
            name: track.name.clone(),
            focus: true,
        });
    }

    fn open_edit_sound(&mut self, track: &Track) {
        self.open_edit_sound_with_focus(track, false);
    }

    fn open_edit_sound_with_focus(&mut self, track: &Track, listen_hotkey: bool) {
        if self.deny_if_locked() {
            return;
        }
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
            fade_out: defaults.fade_out,
            delay_secs: defaults.delay_secs,
            duck_role: defaults.duck_role,
            duck_depth: defaults.duck_depth,
            hotkey: defaults.hotkey.unwrap_or_default(),
            listening_hotkey: listen_hotkey,
            category: defaults.category,
            color: defaults.color,
            eq: defaults.eq,
            normalize_db: defaults.normalize_db,
            note: defaults.note,
            bookmarks: defaults.bookmarks,
            new_bm_label: String::new(),
            new_bm_time: String::new(),
            scenes_checked,
            focus: !listen_hotkey,
        });
    }

    fn refresh_sound_check_scan(&mut self) {
        let mut entries = Vec::with_capacity(self.library.len());
        for track in self.ordered_library() {
            let current_norm_db = self
                .track_config
                .settings
                .get(&track.id)
                .and_then(|s| s.normalize_db);
            match self.decoded.get(&track.id) {
                Some(DecodedSlot::Ready { decoded, .. }) => {
                    let peak_dbfs = decoded.peak_dbfs;
                    let rms_dbfs = decoded.rms_dbfs;
                    let suggested = suggested_normalize_db(rms_dbfs, peak_dbfs);
                    let eff_peak = peak_dbfs + current_norm_db.unwrap_or(0.0);
                    let eff_rms = rms_dbfs + current_norm_db.unwrap_or(0.0);
                    let status = if eff_peak >= -0.3 {
                        "HOT"
                    } else if eff_rms < -26.0 {
                        "QUIET"
                    } else {
                        "OK"
                    };
                    entries.push(SoundCheckEntry {
                        track_id: track.id.clone(),
                        name: track.name.clone(),
                        peak_dbfs,
                        rms_dbfs,
                        suggested_db: suggested,
                        current_norm_db,
                        status,
                    });
                }
                Some(DecodedSlot::Error { .. }) => {
                    entries.push(SoundCheckEntry {
                        track_id: track.id.clone(),
                        name: track.name.clone(),
                        peak_dbfs: -72.0,
                        rms_dbfs: -72.0,
                        suggested_db: 0.0,
                        current_norm_db,
                        status: "ERR",
                    });
                }
                _ => {
                    entries.push(SoundCheckEntry {
                        track_id: track.id.clone(),
                        name: track.name.clone(),
                        peak_dbfs: -72.0,
                        rms_dbfs: -72.0,
                        suggested_db: 0.0,
                        current_norm_db,
                        status: "WAIT",
                    });
                }
            }
        }
        self.sound_check_entries = entries;
    }

    fn open_sound_check(&mut self) {
        self.refresh_sound_check_scan();
        self.integrity_issues = self.scan_library_integrity();
        self.sound_check_open = true;
    }

    fn switch_show_profile(&mut self, profile: &ShowProfile) {
        if self.persist_prefs {
            let mut changed = false;
            if profile.main_device.is_some() && profile.main_device != self.prefs.main_device {
                self.prefs.main_device = profile.main_device.clone();
                changed = true;
            }
            if profile.cue_device.is_some() && profile.cue_device != self.prefs.cue_device {
                self.prefs.cue_device = profile.cue_device.clone();
                changed = true;
            }
            if profile.theme_preset != self.prefs.theme_preset {
                self.prefs.theme_preset = profile.theme_preset;
                self.applied_theme = None;
            }
            if changed {
                self.engine
                    .set_output_devices(self.prefs.main_device.clone(), self.prefs.cue_device.clone());
            }
            self.prefs.save();
        }
        self.switch_show_folder(PathBuf::from(&profile.path));
    }

    fn open_access_modal(&mut self) {
        self.access_modal = Some(AccessModal {
            pin_input: self.prefs.pairing_pin.clone(),
            permission: self.prefs.mixer_permission,
        });
    }

    fn open_settings(&mut self, tab: SettingsTab) {
        if self.settings_devices.is_empty() || tab == SettingsTab::Audio {
            self.settings_devices = list_output_devices();
        }
        self.settings_tab = tab;
        self.settings_open = true;
    }

    fn export_show_pack(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Soundy Show Pack (.zip)", &["zip"])
            .set_file_name("soundy-show-pack.zip")
            .save_file()
        {
            self.net.export_show(path);
            self.show_toast("Building Show Pack .zip...", false);
        }
    }

    fn switch_show_folder(&mut self, dir: PathBuf) {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Show".to_string());
        let path_str = dir.to_string_lossy().to_string();
        if self.persist_prefs {
            self.prefs.register_show(name, path_str);
            self.prefs.save();
        }
        self.net.switch_library(dir);
    }

    fn pick_show_folder(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.switch_show_folder(dir);
        }
    }

    fn open_audio_settings(&mut self) {
        self.audio_settings = Some(AudioSettingsModal {
            devices: list_output_devices(),
            main_device: self.engine.main_device().map(str::to_string),
            cue_device: self.engine.cue_device().map(str::to_string),
            stop_all_fade: self.prefs.stop_all_fade,
            panic_fade: self.prefs.panic_fade,
            crossfade_secs: self.prefs.crossfade_secs,
        });
    }

    fn scan_library_integrity(&self) -> Vec<IntegrityIssue> {
        let mut issues = Vec::new();
        let mut missing_refs = 0usize;
        for scene in &self.scenes {
            for tid in &scene.tracks {
                if !self.track_index.contains_key(tid.as_str()) {
                    missing_refs += 1;
                }
            }
        }
        if missing_refs > 0 {
            issues.push(IntegrityIssue {
                severity: "WARN",
                title: format!("{missing_refs} missing sound reference(s) in scenes"),
                detail: "One or more scenes point to audio files that were moved or deleted.".into(),
                fix_clean_scene_refs: true,
            });
        }

        for (tid, slot) in &self.decoded {
            let name = self
                .track_index
                .get(tid)
                .map(|t| t.name.as_str())
                .unwrap_or(tid.as_str());
            match slot {
                DecodedSlot::Error { message, .. } => {
                    issues.push(IntegrityIssue {
                        severity: "ERR",
                        title: format!("Decode error: {name}"),
                        detail: message.clone(),
                        fix_clean_scene_refs: false,
                    });
                }
                DecodedSlot::Ready { decoded, .. } if decoded.max_peak >= 0.99 => {
                    issues.push(IntegrityIssue {
                        severity: "HOT",
                        title: format!("Hot peak ({:.2}) on {name}", decoded.max_peak),
                        detail: "Lower default pad gain slightly in Edit Sound to avoid clipping.".into(),
                        fix_clean_scene_refs: false,
                    });
                }
                _ => {}
            }
        }

        let mut hk_owners: HashMap<String, String> = HashMap::new();
        for scene in &self.scenes {
            if let Some(hk) = scene.hotkey.as_deref().and_then(clean_hotkey) {
                let key = hk.to_ascii_lowercase();
                if let Some(prev) = hk_owners.get(&key) {
                    issues.push(IntegrityIssue {
                        severity: "WARN",
                        title: format!("Duplicate hotkey [{hk}]"),
                        detail: format!("Assigned to both {prev} and scene \"{}\".", scene.name),
                        fix_clean_scene_refs: false,
                    });
                } else {
                    hk_owners.insert(key, format!("scene \"{}\"", scene.name));
                }
            }
        }
        for (tid, cfg) in &self.track_config.settings {
            if let Some(hk) = cfg.hotkey.as_deref().and_then(clean_hotkey) {
                let label = self
                    .track_index
                    .get(tid)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| tid.clone());
                let key = hk.to_ascii_lowercase();
                if let Some(prev) = hk_owners.get(&key) {
                    issues.push(IntegrityIssue {
                        severity: "WARN",
                        title: format!("Duplicate hotkey [{hk}]"),
                        detail: format!("Assigned to both {prev} and sound \"{label}\"."),
                        fix_clean_scene_refs: false,
                    });
                } else {
                    hk_owners.insert(key, format!("sound \"{label}\""));
                }
            }
        }
        issues
    }

    fn clean_missing_scene_refs(&mut self) {
        let mut next = self.scenes.clone();
        let mut removed = 0usize;
        for scene in &mut next {
            let before = scene.tracks.len();
            scene.tracks.retain(|id| self.track_index.contains_key(id.as_str()));
            removed += before - scene.tracks.len();
        }
        if removed > 0 {
            self.save_scenes(next, None);
            self.integrity_issues = self.scan_library_integrity();
            self.show_toast(format!("Removed {removed} missing scene link(s)"), false);
        }
    }

    fn open_diagnostics(&mut self) {
        self.integrity_issues = self.scan_library_integrity();
        self.diagnostics_open = true;
    }

    fn preview_cue_track(&mut self, track_id: &str) {
        let Some(DecodedSlot::Ready { decoded, .. }) = self.decoded.get(track_id) else {
            self.show_toast("Sound is still loading or failed to decode", true);
            return;
        };
        let decoded = decoded.clone();
        let defaults = self
            .track_config
            .settings
            .get(track_id)
            .cloned()
            .unwrap_or_default();
        if self.engine.preview_cue(&decoded, defaults.gain) {
            if let Some(track) = self.track_index.get(track_id) {
                self.show_toast(format!("Cueing \"{}\" on headphones (PFL)", track.name), false);
            }
        } else {
            self.open_audio_settings();
            self.show_toast("Select a Headphone Cue (PFL) output device first", true);
        }
    }

    // ---- Playback -----------------------------------------------------------

    fn play_track(&mut self, track_id: &str, force_loop: Option<bool>) {
        self.play_track_with_overrides(track_id, force_loop, None);
    }

    fn play_track_with_overrides(
        &mut self,
        track_id: &str,
        force_loop: Option<bool>,
        force_fade_in: Option<f32>,
    ) {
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
        if !self.prefs.allow_overlap && self.engine.active_count() > 0 {
            self.engine.stop_all(0.03);
        }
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
        self.engine.play_with_options(
            &decoded,
            track_id,
            &track.name,
            scene,
            PlayOptions {
                gain: defaults.gain,
                looping: force_loop.unwrap_or(defaults.looping),
                fade_in: force_fade_in.unwrap_or(defaults.fade_in),
                fade_out: defaults.fade_out,
                delay_secs: defaults.delay_secs,
                duck_role: defaults.duck_role,
                duck_depth: defaults.duck_depth,
                eq: defaults.eq,
                normalize_db: defaults.normalize_db,
            },
        );
        self.request_state();
    }

    fn toggle_pad(&mut self, track_id: &str) {
        if self.engine.count_for_track(track_id) > 0 {
            if self.prefs.double_tap_stop {
                let is_armed = self
                    .double_tap_armed
                    .get(track_id)
                    .map(|at| at.elapsed() <= Duration::from_secs(2))
                    .unwrap_or(false);
                if !is_armed {
                    self.double_tap_armed
                        .insert(track_id.to_string(), Instant::now());
                    let label = self
                        .track_index
                        .get(track_id)
                        .map(|t| t.name.clone())
                        .unwrap_or_else(|| "pad".to_string());
                    self.show_toast(format!("Tap \"{label}\" again within 2s to stop"), false);
                    return;
                }
            }
            self.double_tap_armed.remove(track_id);
            self.engine.stop_track(track_id, None);
            self.request_state();
            return;
        }
        self.double_tap_armed.remove(track_id);
        self.play_track(track_id, None);
    }

    fn toggle_live_lock(&mut self) {
        self.prefs.live_lock = !self.prefs.live_lock;
        if self.persist_prefs {
            self.prefs.save();
        }
        self.show_toast(
            if self.prefs.live_lock {
                "LIVE LOCK enabled â€” layout & edits protected"
            } else {
                "Live Lock disabled â€” editing unlocked"
            },
            false,
        );
    }

    fn deny_if_locked(&mut self) -> bool {
        if self.prefs.live_lock {
            self.show_toast("Live Lock is active - unlock before editing", true);
            true
        } else {
            false
        }
    }

    fn go_script_cue(&mut self, ctx: &egui::Context, idx: usize) {
        let Some(cue) = self.cues.get(idx).cloned() else {
            return;
        };
        if cue.crossfade {
            let fade = self.prefs.crossfade_secs;
            let track_ok = cue
                .track_id
                .as_deref()
                .map(|tid| self.track_is_ready(tid))
                .unwrap_or(true);
            if track_ok {
                self.engine.stop_all(fade);
            }
            if let Some(sid) = cue.scene_id.clone() {
                self.select_scene(Some(sid));
            }
            if let Some(tid) = cue.track_id.as_deref() {
                self.play_track_with_overrides(tid, None, Some(fade));
            } else {
                self.request_state();
            }
        } else {
            if let Some(sid) = cue.scene_id.clone() {
                self.select_scene(Some(sid));
            }
            if let Some(tid) = cue.track_id.as_deref() {
                self.play_track(tid, None);
            }
        }
        if let Some(page) = cue.pdf_page {
            self.pdf.goto_page(page, ctx);
            self.pdf_page_input = page.to_string();
        }
        self.go_flash = Some(Instant::now());
        self.cue_index = if idx + 1 < self.cues.len() {
            Some(idx + 1)
        } else {
            Some(idx)
        };
    }

    fn go_next_script_cue(&mut self, ctx: &egui::Context) {
        if self.cues.is_empty() {
            return;
        }
        let target = self.cue_index.unwrap_or(0).min(self.cues.len() - 1);
        self.go_script_cue(ctx, target);
    }

    fn open_cue_editor(&mut self, index: Option<usize>) {
        if self.deny_if_locked() {
            return;
        }
        let existing = index.and_then(|i| self.cues.get(i).cloned());
        let next_num = format!("Q{}", self.cues.len() + 1);
        self.cue_editor = Some(match existing {
            Some(cue) => CueEditorModal {
                edit_index: index,
                id: cue.id,
                cue_number: cue.cue_number,
                title: cue.title,
                note: cue.note,
                scene_id: cue.scene_id,
                track_id: cue.track_id,
                crossfade: cue.crossfade,
                pdf_page_str: cue.pdf_page.map(|p| p.to_string()).unwrap_or_default(),
                focus: true,
            },
            None => CueEditorModal {
                edit_index: None,
                id: format!("cue-{}", random_hex(4)),
                cue_number: next_num,
                title: String::new(),
                note: String::new(),
                scene_id: self.scene_id.clone(),
                track_id: None,
                crossfade: false,
                pdf_page_str: if self.pdf.path.is_some() {
                    self.pdf.page.to_string()
                } else {
                    String::new()
                },
                focus: true,
            },
        });
    }

    fn panic(&mut self) {
        let fade = self.prefs.panic_fade;
        let count = self.engine.stop_all(fade);
        self.request_state();
        if count > 0 {
            self.show_toast(
                format!("Faded out {} sound{} ({fade:.1}s)", count, if count == 1 { "" } else { "s" }),
                false,
            );
        }
    }

    fn stop_all_sounds(&mut self) {
        let fade = self.prefs.stop_all_fade;
        let count = self.engine.stop_all(fade);
        self.request_state();
        if count > 0 {
            self.show_toast(
                format!("Stopped {} sound{} ({fade:.1}s)", count, if count == 1 { "" } else { "s" }),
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
        if let Some(midi) = &self.midi {
            midi.scan();
        }
    }

    fn open_update_modal(&mut self) {
        self.update_open = true;
        if !self.update_checking && !self.update_downloading {
            self.update_checking = true;
            self.update_error = None;
            self.net.check_update();
        }
    }

    fn apply_self_update_and_relaunch(&mut self, staged_exe: &PathBuf) -> Result<(), String> {
        let cur_exe = std::env::current_exe()
            .map_err(|e| format!("Could not resolve current executable path: {e}"))?;
        let exe_dir = cur_exe
            .parent()
            .ok_or_else(|| "Missing executable directory".to_string())?;
        let old_exe = exe_dir.join("soundy-desktop.exe.old");
        let _ = std::fs::remove_file(&old_exe);
        std::fs::rename(&cur_exe, &old_exe).map_err(|e| {
            format!("Could not replace running binary (try moving Soundy out of Program Files): {e}")
        })?;
        if let Err(err) = std::fs::rename(staged_exe, &cur_exe) {
            let _ = std::fs::rename(&old_exe, &cur_exe);
            return Err(format!("Could not activate downloaded executable: {err}"));
        }

        // Release server sockets, tray icon, and audio/MIDI devices cleanly before relaunching.
        if self.persist_prefs {
            self.prefs.master = self.master;
            self.prefs.save();
            SessionSnapshot::mark_clean();
        }
        self.engine.stop_all(0.02);
        self.engine.stop_all_cues();
        if let Some(mut midi) = self.midi.take() {
            midi.shutdown();
        }
        if let Some(mut bt) = self.bt.take() {
            bt.shutdown();
        }
        if let Some(mut tray) = self.tray.take() {
            tray.shutdown();
        }
        self.net.shutdown();
        std::thread::sleep(Duration::from_millis(280));

        let args: Vec<_> = std::env::args_os().skip(1).collect();
        std::process::Command::new(&cur_exe)
            .args(args)
            .spawn()
            .map_err(|e| format!("Updated binary saved, but relaunch failed: {e}"))?;
        std::process::exit(0);
    }

    // ---- Update / keyboard / drops -----------------------------------------

    fn any_modal_open(&self) -> bool {
        self.editor.is_some()
            || self.rename_scene.is_some()
            || self.rename_sound.is_some()
            || self.edit_sound.is_some()
            || self.audio_settings.is_some()
            || self.access_modal.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_delete_track.is_some()
            || self.pair_open
            || self.usb_open
            || self.bt_open
            || self.update_open
            || self.diagnostics_open
            || self.shortcuts_open
            || self.cue_editor.is_some()
            || self.midi_modal_open
            || self.midi_guide_open
            || self.themes_open
            || self.settings_open
            || self.sound_check_open
            || self.restore_session.is_some()
    }

    fn hotkey_conflict(&self, candidate: &str, ignore_scene: Option<&str>, ignore_track: Option<&str>) -> Option<String> {
        let key = clean_hotkey(candidate)?;
        for scene in &self.scenes {
            if ignore_scene == Some(scene.id.as_str()) {
                continue;
            }
            if scene
                .hotkey
                .as_deref()
                .map(|hk| hk.eq_ignore_ascii_case(&key))
                .unwrap_or(false)
            {
                return Some(format!("scene \"{}\"", scene.name));
            }
        }
        for (tid, cfg) in &self.track_config.settings {
            if ignore_track == Some(tid.as_str()) {
                continue;
            }
            if cfg
                .hotkey
                .as_deref()
                .map(|hk| hk.eq_ignore_ascii_case(&key))
                .unwrap_or(false)
            {
                let label = self
                    .track_index
                    .get(tid)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| tid.clone());
                return Some(format!("sound \"{label}\""));
            }
        }
        None
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        if self.any_modal_open()
            || egui::Popup::is_any_open(ctx)
            || ctx.memory(|memory| memory.focused().is_some())
        {
            return;
        }
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Comma)) {
            self.open_settings(SettingsTab::General);
            return;
        }
        let pressed_combos = ctx.input(|input| {
            let mut out = Vec::new();
            for ev in &input.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = ev
                {
                    if let Some(formatted) = format_key_combo(*key, *modifiers) {
                        out.push(formatted);
                    }
                }
            }
            out
        });
        if pressed_combos.is_empty() {
            return;
        }
        let sc = self.prefs.shortcuts.clone();
        let matches = |bound: &str| {
            let b = bound.trim();
            !b.is_empty() && pressed_combos.iter().any(|c| c.eq_ignore_ascii_case(b))
        };

        if matches(&sc.panic) {
            self.panic();
            return;
        }
        if matches(&sc.toggle_live_lock) {
            self.toggle_live_lock();
            return;
        }
        if let Some(hovered_id) = self.hovered_pad_id.clone() {
            if matches(&sc.hover_fade) {
                self.perform_pad_hover_action(&hovered_id, HoverPadAction::Fade);
                return;
            }
            if matches(&sc.hover_crossfade) {
                self.perform_pad_hover_action(&hovered_id, HoverPadAction::Crossfade);
                return;
            }
            if matches(&sc.hover_cut) {
                self.perform_pad_hover_action(&hovered_id, HoverPadAction::Cut);
                return;
            }
            if matches(&sc.hover_stop_loop) {
                self.perform_pad_hover_action(&hovered_id, HoverPadAction::StopOrLoop);
                return;
            }
        }
        for hk in &pressed_combos {
            if let Some(scene) = self
                .scenes
                .iter()
                .find(|s| s.hotkey.as_deref().map(|k| k.eq_ignore_ascii_case(hk)).unwrap_or(false))
            {
                let sid = scene.id.clone();
                self.select_scene(Some(sid));
                return;
            }
            if self.hovered_pad_id.is_none() {
                if let Some(track_id) = self
                    .ordered_library()
                    .into_iter()
                    .find(|t| {
                        self.track_config
                            .settings
                            .get(&t.id)
                            .and_then(|c| c.hotkey.as_deref())
                            .map(|k| k.eq_ignore_ascii_case(hk))
                            .unwrap_or(false)
                    })
                    .map(|t| t.id)
                {
                    self.toggle_pad(&track_id);
                    return;
                }
            }
        }
        if matches(&sc.crossfade_next) {
            self.crossfade_next(None);
        } else if matches(&sc.cue_go) && self.script_open && !self.cues.is_empty() {
            self.go_next_script_cue(ctx);
        } else if matches(&sc.import_zip) {
            if !self.deny_if_locked() {
                self.pick_zip_files();
            }
        } else if matches(&sc.new_scene) {
            if !self.deny_if_locked() {
                self.open_scene_editor(None);
            }
        } else if matches(&sc.refresh_library) {
            self.net.refresh_library();
            self.show_toast("Refreshing library...", false);
        } else if matches(&sc.next_scene) {
            self.next_scene();
        } else if matches(&sc.prev_scene) {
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

    fn record_scroll_bounds<R>(&mut self, ui: &Ui, out: &egui::scroll_area::ScrollAreaOutput<R>) {
        if ui.rect_contains_pointer(out.inner_rect) {
            let off_y = out.state.clamped_offset().y;
            if off_y <= 2.0 {
                self.scroll_zone_at_top = true;
            }
            let max_y = (out.content_size.y - out.inner_rect.height()).max(0.0);
            if off_y >= max_y - 2.0 {
                self.scroll_zone_at_bottom = true;
            }
        }
    }

    fn execute_gesture_action(&mut self, action: GestureAction) {
        match action {
            GestureAction::None => {}
            GestureAction::NextScene => self.next_scene(),
            GestureAction::PrevScene => self.previous_scene(),
            GestureAction::CrossfadeNext => self.crossfade_next(None),
            GestureAction::Panic => self.panic(),
            GestureAction::StopAll => self.stop_all_sounds(),
            GestureAction::ToggleLiveLock => self.toggle_live_lock(),
            GestureAction::ZoomInGrid => {
                self.prefs.pad_grid.card_scale = (self.prefs.pad_grid.card_scale + 0.1).clamp(0.75, 1.5);
                if self.persist_prefs {
                    self.prefs.save();
                }
            }
            GestureAction::ZoomOutGrid => {
                self.prefs.pad_grid.card_scale = (self.prefs.pad_grid.card_scale - 0.1).clamp(0.75, 1.5);
                if self.persist_prefs {
                    self.prefs.save();
                }
            }
        }
    }

    fn handle_scene_scroll_gesture(&mut self, ctx: &egui::Context) {
        if self.any_modal_open() {
            self.scene_swipe_pull = 0.0;
            self.horiz_swipe_pull = 0.0;
            return;
        }
        // Trackpad pinch-to-zoom over Pad Grid
        if self.prefs.gestures.pinch_zoom_grid && self.pads_area_hovered {
            let z = ctx.input(|i| i.zoom_delta());
            if (z - 1.0).abs() > 0.015 {
                self.prefs.pad_grid.card_scale = (self.prefs.pad_grid.card_scale * z).clamp(0.75, 1.5);
                self.prefs_dirty = true;
            }
        }

        let cooldown_ms = u64::from(self.prefs.scroll_swipe_cooldown_ms.clamp(150, 1500));
        let reset_ms = u64::from(self.prefs.scroll_swipe_reset_ms.clamp(100, 800));
        if let Some(until) = self.scene_swipe_cooldown {
            if Instant::now() < until {
                self.scene_swipe_pull = 0.0;
                self.horiz_swipe_pull = 0.0;
                return;
            }
            self.scene_swipe_cooldown = None;
        }

        let delta = ctx.input(|i| i.smooth_scroll_delta);
        // Horizontal 2-finger trackpad swipe (only when pointer is not dragging a horizontal slider)
        let using_pointer = ctx.input(|i| i.pointer.any_down());
        if !using_pointer && delta.x.abs() > 0.5 && delta.x.abs() > delta.y.abs() * 0.9 {
            let thresh_x = self.prefs.gestures.horiz_swipe_threshold.clamp(60.0, 400.0);
            if (delta.x < 0.0 && self.prefs.gestures.swipe_left != GestureAction::None)
                || (delta.x > 0.0 && self.prefs.gestures.swipe_right != GestureAction::None)
            {
                if (delta.x < 0.0 && self.horiz_swipe_pull > 0.0)
                    || (delta.x > 0.0 && self.horiz_swipe_pull < 0.0)
                {
                    self.horiz_swipe_pull = 0.0;
                }
                // delta.x < 0 = swipe left (negative), delta.x > 0 = swipe right (positive)
                self.horiz_swipe_pull += delta.x;
                self.scene_swipe_last_scroll = Some(Instant::now());
                if self.horiz_swipe_pull <= -thresh_x {
                    let act = self.prefs.gestures.swipe_left;
                    self.horiz_swipe_pull = 0.0;
                    self.scene_swipe_last_scroll = None;
                    self.scene_swipe_cooldown = Some(Instant::now() + Duration::from_millis(cooldown_ms));
                    self.execute_gesture_action(act);
                    return;
                } else if self.horiz_swipe_pull >= thresh_x {
                    let act = self.prefs.gestures.swipe_right;
                    self.horiz_swipe_pull = 0.0;
                    self.scene_swipe_last_scroll = None;
                    self.scene_swipe_cooldown = Some(Instant::now() + Duration::from_millis(cooldown_ms));
                    self.execute_gesture_action(act);
                    return;
                }
            }
        }

        let over_down_act = if self.prefs.scroll_swipe_invert {
            self.prefs.gestures.overscroll_up
        } else {
            self.prefs.gestures.overscroll_down
        };
        let over_up_act = if self.prefs.scroll_swipe_invert {
            self.prefs.gestures.overscroll_down
        } else {
            self.prefs.gestures.overscroll_up
        };
        let can_down = over_down_act != GestureAction::None
            && (!self.scenes.is_empty()
                || !matches!(
                    over_down_act,
                    GestureAction::NextScene | GestureAction::PrevScene | GestureAction::CrossfadeNext
                ));
        let can_up = over_up_act != GestureAction::None
            && (!self.scenes.is_empty()
                || !matches!(
                    over_up_act,
                    GestureAction::NextScene | GestureAction::PrevScene | GestureAction::CrossfadeNext
                ));
        if !self.prefs.scroll_scene_swipe || (!can_down && !can_up) {
            self.scene_swipe_pull = 0.0;
            return;
        }
        let threshold = self.prefs.scroll_swipe_threshold.clamp(40.0, 600.0);
        let delta_y = delta.y;
        if delta_y.abs() > 0.25 {
            // In egui smooth_scroll_delta.y < 0 means scrolling down; > 0 means scrolling up.
            if delta_y < 0.0 && self.scroll_zone_at_bottom && can_down {
                if self.scene_swipe_pull < 0.0 {
                    self.scene_swipe_pull = 0.0;
                }
                self.scene_swipe_pull += -delta_y;
                self.scene_swipe_last_scroll = Some(Instant::now());
            } else if delta_y > 0.0 && self.scroll_zone_at_top && can_up {
                if self.scene_swipe_pull > 0.0 {
                    self.scene_swipe_pull = 0.0;
                }
                self.scene_swipe_pull -= delta_y;
                self.scene_swipe_last_scroll = Some(Instant::now());
            } else if self.scroll_zone_at_top || self.scroll_zone_at_bottom {
                self.scene_swipe_pull = 0.0;
            }
        } else if let Some(last) = self.scene_swipe_last_scroll {
            if last.elapsed() > Duration::from_millis(reset_ms) {
                self.scene_swipe_pull *= 0.65;
                self.horiz_swipe_pull *= 0.65;
                if self.scene_swipe_pull.abs() < 4.0 {
                    self.scene_swipe_pull = 0.0;
                }
                if self.horiz_swipe_pull.abs() < 4.0 {
                    self.horiz_swipe_pull = 0.0;
                }
                if self.scene_swipe_pull == 0.0 && self.horiz_swipe_pull == 0.0 {
                    self.scene_swipe_last_scroll = None;
                }
            }
        }

        if self.scene_swipe_pull >= threshold {
            self.scene_swipe_pull = 0.0;
            self.scene_swipe_last_scroll = None;
            self.scene_swipe_cooldown = Some(Instant::now() + Duration::from_millis(cooldown_ms));
            let act = if self.prefs.scroll_swipe_invert {
                self.prefs.gestures.overscroll_up
            } else {
                self.prefs.gestures.overscroll_down
            };
            self.execute_gesture_action(act);
        } else if self.scene_swipe_pull <= -threshold {
            self.scene_swipe_pull = 0.0;
            self.scene_swipe_last_scroll = None;
            self.scene_swipe_cooldown = Some(Instant::now() + Duration::from_millis(cooldown_ms));
            let act = if self.prefs.scroll_swipe_invert {
                self.prefs.gestures.overscroll_down
            } else {
                self.prefs.gestures.overscroll_up
            };
            self.execute_gesture_action(act);
        }
    }

    fn draw_scene_swipe_overlay(&self, ctx: &egui::Context) {
        let horiz_thresh = self.prefs.gestures.horiz_swipe_threshold.clamp(60.0, 400.0);
        let vert_thresh = self.prefs.scroll_swipe_threshold.clamp(40.0, 600.0);
        let use_horiz =
            self.horiz_swipe_pull.abs() >= 14.0 && self.horiz_swipe_pull.abs() > self.scene_swipe_pull.abs();
        let active = if use_horiz {
            true
        } else {
            self.prefs.scroll_scene_swipe && self.scene_swipe_pull.abs() >= 14.0 && !self.scenes.is_empty()
        };
        let alpha = anim_t_ch(ctx, egui::Id::unique("scene_swipe_vis"), AnimChannel::Overlay, active, 0.14);
        if alpha <= 0.01 {
            return;
        }
        let raw_progress = if !active {
            0.0
        } else if use_horiz {
            (self.horiz_swipe_pull.abs() / horiz_thresh).clamp(0.0, 1.0)
        } else {
            (self.scene_swipe_pull.abs() / vert_thresh).clamp(0.0, 1.0)
        };
        let progress = anim_f_ch(ctx, egui::Id::unique("scene_swipe_prog"), AnimChannel::Overlay, raw_progress, 0.08);

        #[derive(Clone)]
        struct EdgeSwipeMem {
            horiz: bool,
            negative: bool,
            label: String,
            available: bool,
        }
        let mem_id = egui::Id::unique("edge_swipe_mem");
        let snapshot = if active {
            let mem = if use_horiz {
                let negative = self.horiz_swipe_pull < 0.0;
                let act = if negative {
                    self.prefs.gestures.swipe_left
                } else {
                    self.prefs.gestures.swipe_right
                };
                let (label, available) = match act {
                    GestureAction::NextScene => match self.next_scene_target() {
                        Some(idx) => (format!("Next: {}", self.scenes[idx].name), true),
                        None => ("End of scenes".to_string(), false),
                    },
                    GestureAction::PrevScene => match self.previous_scene_target() {
                        Some(idx) => (format!("Prev: {}", self.scenes[idx].name), true),
                        None => ("First scene".to_string(), false),
                    },
                    other => (other.label().to_string(), true),
                };
                EdgeSwipeMem {
                    horiz: true,
                    negative,
                    label,
                    available,
                }
            } else {
                let pulling_down = self.scene_swipe_pull >= 0.0;
                let act = if pulling_down {
                    if self.prefs.scroll_swipe_invert {
                        self.prefs.gestures.overscroll_up
                    } else {
                        self.prefs.gestures.overscroll_down
                    }
                } else if self.prefs.scroll_swipe_invert {
                    self.prefs.gestures.overscroll_down
                } else {
                    self.prefs.gestures.overscroll_up
                };
                let (label, available) = match act {
                    GestureAction::NextScene => match self.next_scene_target() {
                        Some(idx) => (format!("Next: {}", self.scenes[idx].name), true),
                        None => ("End of scenes".to_string(), false),
                    },
                    GestureAction::PrevScene => match self.previous_scene_target() {
                        Some(idx) => (format!("Prev: {}", self.scenes[idx].name), true),
                        None => ("First scene".to_string(), false),
                    },
                    other => (other.label().to_string(), other != GestureAction::None),
                };
                EdgeSwipeMem {
                    horiz: false,
                    negative: !pulling_down,
                    label,
                    available,
                }
            };
            ctx.memory_mut(|m| m.data.insert_temp(mem_id, mem.clone()));
            mem
        } else if let Some(prev) = ctx.memory(|m| m.data.get_temp::<EdgeSwipeMem>(mem_id)) {
            prev
        } else {
            return;
        };

        let screen = ctx.content_rect();
        let eased = 1.0 - (1.0 - progress).powi(2);
        let intensity = anim_intensity(AnimChannel::Overlay).clamp(0.5, 1.5);
        let ready_t = if snapshot.available {
            ((progress - 0.80) / 0.20).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let r = 24.0 + ready_t * 3.5 * intensity.min(1.2);
        let slide = (0.35 + 0.65 * eased) * alpha;

        let (center, dir, pill_anchor, pill_pos) = if snapshot.horiz {
            if snapshot.negative {
                // Swiping left pulls Edge's Forward bubble out of the right edge
                let x = screen.right() + r - slide * (r + 36.0);
                let c = egui::pos2(x, screen.center().y);
                (c, Vec2::X, Align2::RIGHT_CENTER, egui::pos2(c.x - r - 10.0, c.y))
            } else {
                // Swiping right pulls Edge's Back bubble out of the left edge
                let x = screen.left() - r + slide * (r + 36.0);
                let c = egui::pos2(x, screen.center().y);
                (c, Vec2::new(-1.0, 0.0), Align2::LEFT_CENTER, egui::pos2(c.x + r + 10.0, c.y))
            }
        } else if !snapshot.negative {
            // Pulling down at bottom emerges from bottom edge
            let y = screen.bottom() + r - slide * (r + 44.0);
            let c = egui::pos2(screen.center().x, y);
            (c, Vec2::Y, Align2::CENTER_BOTTOM, egui::pos2(c.x, c.y - r - 10.0))
        } else {
            // Pulling up at top emerges below header
            let top_base = (screen.top() + 108.0).min(screen.center().y);
            let y = top_base - r + slide * (r + 28.0);
            let c = egui::pos2(screen.center().x, y);
            (c, Vec2::new(0.0, -1.0), Align2::CENTER_TOP, egui::pos2(c.x, c.y + r + 10.0))
        };

        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("edge_swipe_arrow_layer"),
        ));

        // Subtle Edge elevation shadow
        painter.circle_filled(
            center + Vec2::new(0.0, 3.0),
            r + 2.5,
            Color32::from_black_alpha((88.0 * alpha).round().clamp(0.0, 255.0) as u8),
        );
        if ready_t > 0.02 {
            painter.circle_stroke(
                center,
                r + 4.5 * ready_t,
                Stroke::new(2.0, pal().amber.gamma_multiply(alpha * ready_t * 0.45)),
            );
        }

        let circle_fill = lerp_color(pal().panel2, pal().amber, ready_t).gamma_multiply(alpha);
        painter.circle_filled(center, r, circle_fill);
        painter.circle_stroke(
            center,
            r,
            Stroke::new(1.5, lerp_color(pal().line2, pal().amber, ready_t).gamma_multiply(alpha)),
        );

        // Radial progress arc around perimeter (Microsoft Edge pull ring)
        if progress > 0.02 && ready_t < 0.99 {
            let steps = 36usize;
            let max_step = ((steps as f32) * progress).ceil().max(1.0) as usize;
            let start_ang = -std::f32::consts::FRAC_PI_2;
            let pts: Vec<egui::Pos2> = (0..=max_step)
                .map(|i| {
                    let t = (i as f32 / steps as f32).min(progress);
                    let ang = start_ang + t * std::f32::consts::TAU;
                    egui::pos2(center.x + (r - 1.5) * ang.cos(), center.y + (r - 1.5) * ang.sin())
                })
                .collect();
            if pts.len() >= 2 {
                let arc_col = if snapshot.available { pal().amber } else { pal().dim2 };
                painter.add(egui::Shape::line(pts, Stroke::new(3.0, arc_col.gamma_multiply(alpha))));
            }
        }

        // Crisp directional vector arrow inside the Edge bubble with subtle pull travel
        let arrow_shift = dir * ((progress - 0.5) * 4.5 * intensity);
        let ac = center + arrow_shift;
        let perp = Vec2::new(-dir.y, dir.x);
        let arrow_col = if snapshot.available {
            lerp_color(pal().text, pal().amber_dark, ready_t).gamma_multiply(alpha)
        } else {
            pal().dim2.gamma_multiply(alpha)
        };
        let shaft_len = 8.0 + ready_t * 1.5;
        let head_len = 6.5 + ready_t * 1.0;
        let tip = ac + dir * shaft_len;
        let tail = ac - dir * shaft_len;
        let stroke = Stroke::new(2.7, arrow_col);
        painter.line_segment([tail, tip], stroke);
        painter.line_segment([tip, tip - dir * head_len + perp * head_len], stroke);
        painter.line_segment([tip, tip - dir * head_len - perp * head_len], stroke);

        // Compact Material You target cue pill beside the Edge bubble
        let galley = painter.layout_no_wrap(
            snapshot.label,
            FontId::proportional(11.5),
            pal().text.gamma_multiply(alpha),
        );
        let pill_rect = pill_anchor.anchor_size(pill_pos, galley.size() + Vec2::new(20.0, 12.0));
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(theme::RADIUS_PILL),
            pal().panel2.gamma_multiply(alpha * 0.96),
        );
        painter.rect_stroke(
            pill_rect,
            CornerRadius::same(theme::RADIUS_PILL),
            Stroke::new(
                1.2,
                lerp_color(pal().line2, pal().amber, ready_t).gamma_multiply(alpha),
            ),
            StrokeKind::Inside,
        );
        painter.galley(pill_rect.min + Vec2::new(10.0, 6.0), galley, Color32::TRANSPARENT);
    }

    fn unified_toolbar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let active_scene = self.active_scene().cloned();
        let has_active_scene = active_scene.is_some();
        let has_custom_order = !self.track_config.order.is_empty();
        let usb_active = self.usb_snapshot.active_count();
        let usb_devices = self.usb_snapshot.devices.len();
        let active_playing = self.engine.active_count();

        ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
        ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Import .zip...   Ctrl+O").clicked() {
                    self.pick_zip_files();
                    ui.close();
                }
                if ui.button("Export Show Pack (.zip)...").clicked() {
                    self.export_show_pack();
                    ui.close();
                }
                ui.separator();
                if ui.button("Switch Show Folder...").clicked() {
                    self.pick_show_folder();
                    ui.close();
                }
                if !self.prefs.shows.is_empty() {
                    let recent = self.prefs.shows.clone();
                    let cur_dir = self
                        .info
                        .as_ref()
                        .map(|i| i.library_dir.clone())
                        .unwrap_or_default();
                    ui.menu_button("Recent Shows & Profiles", |ui| {
                        for show in &recent {
                            let is_cur = !cur_dir.is_empty()
                                && cur_dir.eq_ignore_ascii_case(&show.path);
                            let label = if is_cur {
                                format!("* {}", show.name)
                            } else {
                                show.name.clone()
                            };
                            if ui
                                .button(label)
                                .on_hover_text(format!(
                                    "{}\nTheme: {}",
                                    show.path,
                                    show.theme_preset.label()
                                ))
                                .clicked()
                            {
                                if !is_cur {
                                    self.switch_show_profile(show);
                                }
                                ui.close();
                            }
                        }
                        if !cur_dir.is_empty() {
                            ui.separator();
                            if ui.button("Save current audio & theme to Venue Profile").clicked() {
                                let name = PathBuf::from(&cur_dir)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| "Venue".to_string());
                                if self.persist_prefs {
                                    self.prefs.save_current_venue_profile(name, cur_dir.clone());
                                    self.prefs.save();
                                }
                                self.show_toast("Saved library, audio devices & theme to Venue Profile", false);
                                ui.close();
                            }
                        }
                    });
                }
                ui.menu_button("Stage Theme", |ui| {
                    for preset in ThemePreset::ALL {
                        let active = self.prefs.theme_preset == preset;
                        if ui.selectable_label(active, preset.label()).clicked() {
                            self.prefs.theme_preset = preset;
                            self.applied_theme = None;
                            if self.persist_prefs {
                                self.prefs.save();
                            }
                            self.request_state();
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Themes & Custom Colors...").clicked() {
                        self.themes_open = true;
                        ui.close();
                    }
                });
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
                if ui
                    .checkbox(&mut self.prefs.minimize_to_tray, "Minimize to tray on close")
                    .changed()
                {
                    if self.persist_prefs {
                        self.prefs.save();
                    }
                }
                if ui.button("Check for Updates...").clicked() {
                    self.open_update_modal();
                    ui.close();
                }
                ui.separator();
                if ui.button("Quit completely").clicked() {
                    self.quitting_from_tray = true;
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
                    .checkbox(&mut self.prefs.allow_overlap, "Allow sounds to overlap")
                    .on_hover_text("When unchecked, playing a sound stops any currently playing sounds")
                    .changed()
                {
                    if self.persist_prefs {
                        self.prefs.save();
                    }
                }
                if ui
                    .checkbox(&mut self.prefs.double_tap_stop, "Double-tap playing pad to stop")
                    .changed()
                {
                    if self.persist_prefs {
                        self.prefs.save();
                    }
                }
                if ui
                    .checkbox(&mut self.prefs.live_lock, "Live Lock (prevent edits)")
                    .changed()
                {
                    if self.persist_prefs {
                        self.prefs.save();
                    }
                }
                ui.separator();
                if ui
                    .add_enabled(
                        has_custom_order && !self.prefs.live_lock,
                        Button::new("Reset All-Sounds order"),
                    )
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
                if ui.button("Output devices & fades...").clicked() {
                    self.open_audio_settings();
                    ui.close();
                }
                if ui.button("Keyboard shortcuts...").clicked() {
                    self.shortcuts_open = true;
                    ui.close();
                }
                if ui.button(if self.script_open { "Hide Script & PDF pane" } else { "Show Script & PDF pane" }).clicked() {
                    self.script_open = !self.script_open;
                    ui.close();
                }
                if ui.button(format!("Crossfade next scene ({:.1}s)", self.prefs.crossfade_secs)).clicked() {
                    self.crossfade_next(None);
                    ui.close();
                }
                if ui.button("Stop headphone cue (PFL)").clicked() {
                    self.engine.stop_all_cues();
                    self.show_toast("Headphone cue stopped", false);
                    ui.close();
                }
                if ui.button("Diagnostics & integrity...").clicked() {
                    self.open_diagnostics();
                    ui.close();
                }
                if ui.button("MIDI Learn & Mappings...").clicked() {
                    self.midi_modal_open = true;
                    ui.close();
                }
                ui.separator();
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
                if ui.button("Connect via Bluetooth...").clicked() {
                    self.bt_open = true;
                    if let Some(bt) = &self.bt {
                        bt.rescan();
                    }
                    self.net.fetch_addresses();
                    ui.close();
                }
                if ui.button("Connect over USB...").clicked() {
                    self.open_usb();
                    ui.close();
                }
                if ui.button("How to use USB MIDI on Phone...").clicked() {
                    self.midi_guide_open = true;
                    ui.close();
                }
                if ui.button("Pair Wi-Fi / WebUI / QR...").clicked() {
                    self.open_pair();
                    ui.close();
                }
                ui.separator();
                if ui.button("Access Control & Pairing PIN...").clicked() {
                    self.open_access_modal();
                    ui.close();
                }
            });

            ui.menu_button("Settings", |ui| {
                if ui.button("All Settings...   Ctrl+,").clicked() {
                    self.open_settings(SettingsTab::General);
                    ui.close();
                }
                ui.separator();
                if ui.button("General & Live Safety...").clicked() {
                    self.open_settings(SettingsTab::General);
                    ui.close();
                }
                if ui.button("Audio Devices & Fades...").clicked() {
                    self.open_settings(SettingsTab::Audio);
                    ui.close();
                }
                if ui.button("Themes, Colors & Animations...").clicked() {
                    self.open_settings(SettingsTab::Appearance);
                    ui.close();
                }
                if ui.button("Keyboard Shortcuts...").clicked() {
                    self.open_settings(SettingsTab::Shortcuts);
                    ui.close();
                }
                if ui.button("Phone Access & Connections...").clicked() {
                    self.open_settings(SettingsTab::Access);
                    ui.close();
                }
                if ui.button("MIDI Control...").clicked() {
                    self.open_settings(SettingsTab::Midi);
                    ui.close();
                }
                ui.separator();
                if ui
                    .checkbox(&mut self.prefs.smooth_animations, "Smooth Animations")
                    .changed()
                {
                    if self.persist_prefs {
                        self.prefs.save();
                    }
                }
            });

            ui.separator();

            if ui.add(small_primary_button(&format!("{} Scene", icons::ADD))).clicked() {
                self.open_scene_editor(None);
            }
            let zip_lbl = if self.importing {
                "Importing...".to_string()
            } else {
                format!("{} Import .zip", icons::FOLDER_ZIP)
            };
            if ui
                .add_enabled(!self.importing, small_button(&zip_lbl))
                .clicked()
            {
                self.pick_zip_files();
            }
            if ui.add(small_button(&format!("{} Refresh", icons::REFRESH))).clicked() {
                self.net.refresh_library();
                self.show_toast("Refreshing library...", false);
            }
            if ui.add(small_button(&format!("{} Folder", icons::FOLDER_OPEN))).clicked() {
                self.net.reveal();
            }

            let usb_text = if usb_active > 0 {
                format!("{} USB: {usb_active}", icons::USB)
            } else if usb_devices > 0 {
                format!("{} USB ({usb_devices})", icons::USB)
            } else {
                format!("{} USB", icons::USB)
            };
            let usb_btn = Button::new(
                RichText::new(usb_text).size(11.0).color(if usb_active > 0 {
                    GREEN
                } else if usb_devices > 0 {
                    pal().amber
                } else {
                    pal().text
                }),
            )
            .fill(if usb_active > 0 { GREEN_BG } else { pal().btn_bg })
            .stroke(Stroke::new(
                1.0,
                if usb_active > 0 { GREEN_BORDER } else { pal().line2 },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui.add(usb_btn).clicked() {
                self.open_usb();
            }

            let bt_connected = self.bt_summary.connected_clients;
            let bt_text = if bt_connected > 0 {
                format!("{} BT: {bt_connected}", icons::BLUETOOTH)
            } else {
                format!("{} Bluetooth", icons::BLUETOOTH)
            };
            let bt_btn = Button::new(
                RichText::new(bt_text).size(11.0).color(if bt_connected > 0 {
                    GREEN
                } else {
                    pal().text
                }),
            )
            .fill(if bt_connected > 0 { GREEN_BG } else { pal().btn_bg })
            .stroke(Stroke::new(
                1.0,
                if bt_connected > 0 { GREEN_BORDER } else { pal().line2 },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui.add(bt_btn).clicked() {
                self.bt_open = true;
                if let Some(bt) = &self.bt {
                    bt.rescan();
                }
                self.net.fetch_addresses();
            }

            let pair_btn = Button::new(
                RichText::new(format!("{} Phone / WebUI", icons::QR_CODE))
                    .size(11.0)
                    .strong()
                    .color(pal().amber),
            )
            .fill(pal().amber_chip_bg)
            .stroke(Stroke::new(1.0, pal().amber_chip_border))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui.add(pair_btn).clicked() {
                self.open_pair();
            }

            let audio_label = if self.engine.cue_available {
                format!("{} Audio & PFL", icons::HEADPHONES)
            } else {
                format!("{} Audio", icons::HEADPHONES)
            };
            if ui.add(small_button(&audio_label)).clicked() {
                self.open_audio_settings();
            }
            if ui.add(small_button(&format!("{} Diagnostics", icons::FACT_CHECK))).clicked() {
                self.open_diagnostics();
            }
            if ui.add(small_button(&format!("{} Sound Check", icons::GRAPHIC_EQ))).clicked() {
                self.open_sound_check();
            }
            if ui.add(small_button(&format!("{} Themes", icons::PALETTE))).clicked() {
                self.themes_open = true;
            }
            if ui.add(small_button(&format!("{} Settings", icons::SETTINGS))).clicked() {
                self.open_settings(SettingsTab::General);
            }

            let lock_btn = Button::new(
                RichText::new(if self.prefs.live_lock {
                    format!("{} LOCKED", icons::LOCK)
                } else {
                    format!("{} Live Lock", icons::LOCK_OPEN)
                })
                .size(11.0)
                .strong()
                .color(if self.prefs.live_lock { pal().amber_dark } else { pal().dim }),
            )
            .fill(if self.prefs.live_lock { pal().amber } else { pal().btn_bg })
            .stroke(Stroke::new(
                1.0,
                if self.prefs.live_lock { pal().amber } else { pal().line2 },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui
                .add(lock_btn)
                .on_hover_text("Protect scenes & sounds from accidental edits or dragging (Ctrl+L)")
                .clicked()
            {
                self.toggle_live_lock();
            }

            let overlap_btn = Button::new(
                RichText::new(if self.prefs.allow_overlap {
                    format!("{} Overlap: ON", icons::LAYERS)
                } else {
                    format!("{} Overlap: OFF", icons::MUSIC_NOTE)
                })
                .size(11.0)
                .strong()
                .color(if self.prefs.allow_overlap { GREEN } else { pal().amber }),
            )
            .fill(if self.prefs.allow_overlap { GREEN_BG } else { pal().amber_chip_bg })
            .stroke(Stroke::new(
                1.0,
                if self.prefs.allow_overlap {
                    GREEN_BORDER
                } else {
                    pal().amber_chip_border
                },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui
                .add(overlap_btn)
                .on_hover_text("Toggle whether multiple sounds can overlap simultaneously (OFF = single sound at a time)")
                .clicked()
            {
                self.prefs.allow_overlap = !self.prefs.allow_overlap;
                if self.persist_prefs {
                    self.prefs.save();
                }
                self.show_toast(
                    if self.prefs.allow_overlap {
                        "Overlap enabled (multiple sounds can layer)"
                    } else {
                        "Overlap disabled (single sound at a time)"
                    },
                    false,
                );
            }

            let script_btn = Button::new(
                RichText::new(if self.script_open {
                    format!("{} Script: ON", icons::PICTURE_AS_PDF)
                } else {
                    format!("{} Script", icons::PICTURE_AS_PDF)
                })
                .size(11.0)
                .strong()
                .color(if self.script_open { pal().amber } else { pal().text }),
            )
            .fill(if self.script_open { pal().amber_chip_bg } else { pal().btn_bg })
            .stroke(Stroke::new(
                1.0,
                if self.script_open { pal().amber_chip_border } else { pal().line2 },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui.add(script_btn).clicked() {
                self.script_open = !self.script_open;
            }

            let detach_btn = Button::new(
                RichText::new(if self.detached_pads_open {
                    "Dock Pads"
                } else {
                    "2nd Window"
                })
                .size(11.0)
                .color(if self.detached_pads_open { pal().amber } else { pal().text }),
            )
            .fill(if self.detached_pads_open { pal().amber_chip_bg } else { pal().btn_bg })
            .stroke(Stroke::new(
                1.0,
                if self.detached_pads_open { pal().amber_chip_border } else { pal().line2 },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 27.0));
            if ui
                .add(detach_btn)
                .on_hover_text("Pop out the Sound Library / Pads grid into a second window")
                .clicked()
            {
                self.detached_pads_open = !self.detached_pads_open;
            }

            if let Some(check) = &self.update_info {
                if check.update_available {
                    let upd_btn = Button::new(
                        RichText::new(format!("Update v{}", check.latest_version))
                            .size(11.0)
                            .strong()
                            .color(GREEN),
                    )
                    .fill(GREEN_BG)
                    .stroke(Stroke::new(1.0, GREEN_BORDER))
                    .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                    .min_size(Vec2::new(0.0, 27.0));
                    if ui.add(upd_btn).clicked() {
                        self.update_open = true;
                    }
                }
            }

            if active_playing > 0 {
                let stop_btn = Button::new(
                    RichText::new(format!("{} Stop all ({active_playing})", icons::STOP))
                        .size(11.0)
                        .color(RED_SOFT),
                )
                .fill(RED_BG_DEEP)
                .stroke(Stroke::new(1.0, RED_BORDER_STRONG))
                .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                .min_size(Vec2::new(0.0, 27.0));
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
        let total_mixers = self.mixers + self.bt_summary.connected_clients;
        let mixer_label = if !self.connected && self.bt_summary.connected_clients == 0 {
            "remote offline".to_string()
        } else if total_mixers == 0 {
            "no mixers".to_string()
        } else if total_mixers == 1 {
            if self.bt_summary.connected_clients == 1 && self.mixers == 0 {
                "1 mixer (BT)".to_string()
            } else {
                "1 mixer".to_string()
            }
        } else {
            format!("{total_mixers} mixers")
        };
        let dot_color = if self.connected { GREEN } else { pal().amber };
        if self
            .go_flash
            .map(|at| at.elapsed() > Duration::from_millis(500))
            .unwrap_or(false)
        {
            self.go_flash = None;
        }
        let flash = self
            .go_flash
            .map(|at| (at.elapsed().as_secs_f32() / 0.50).clamp(0.0, 1.0));

        ui.horizontal_wrapped(|ui| {
            brand_logo(ui);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.add(Label::new(
                    RichText::new("SOUNDY").strong().size(15.5).color(pal().text),
                ));
                ui.add(Label::new(
                    RichText::new("SHOW CONTROL").size(8.5).color(pal().dim2),
                ));
            });
            ui.add_space(6.0);

            let (go_rect, go_resp) = ui.allocate_exact_size(Vec2::new(144.0, 46.0), Sense::click());
            let go_hover_t = anim_t(ui.ctx(), egui::Id::unique("go_btn_hover"), go_resp.hovered(), 0.11);
            let go_down_t = anim_t(
                ui.ctx(),
                egui::Id::unique("go_btn_down"),
                go_resp.is_pointer_button_down_on(),
                0.06,
            );
            let go_fill = lerp_color(
                lerp_color(pal().amber, pal().amber_hover, go_hover_t),
                pal().amber_down,
                go_down_t,
            );
            let painter = ui.painter();
            painter.rect_filled(go_rect, CornerRadius::same(theme::RADIUS_CARD), go_fill);
            if let Some(progress) = flash {
                let eased = 1.0 - (1.0 - progress).powi(3);
                let spread = 2.0 + eased * 12.0;
                let alpha = (1.0 - eased).clamp(0.0, 1.0);
                painter.rect_stroke(
                    go_rect.expand(spread),
                    CornerRadius::same(theme::RADIUS_PANEL),
                    Stroke::new(1.5, pal().amber.gamma_multiply(alpha * 0.75)),
                    StrokeKind::Inside,
                );
            }
            let text_painter = painter.with_clip_rect(go_rect.shrink(6.0));
            text_painter.text(
                egui::pos2(go_rect.center().x, go_rect.top() + 6.0),
                Align2::CENTER_TOP,
                format!("{}  NEXT", icons::SKIP_NEXT),
                FontId::proportional(17.0),
                pal().amber_dark,
            );
            text_painter.text(
                egui::pos2(go_rect.center().x, go_rect.top() + 28.0),
                Align2::CENTER_TOP,
                shorten(&next_name, 18),
                FontId::proportional(10.0),
                pal().amber_sub,
            );
            if go_resp.clicked() {
                self.next_scene();
            }

            if secondary_button(ui, &format!("{} Prev", icons::SKIP_PREV)).clicked() {
                self.previous_scene();
            }
            let xfade_btn = Button::new(
                RichText::new(format!("{} X-Fade", icons::SWAP_HORIZ))
                    .size(11.5)
                    .strong()
                    .color(pal().amber),
            )
            .fill(pal().amber_chip_bg)
            .stroke(Stroke::new(1.0, pal().amber_chip_border))
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
            .min_size(Vec2::new(0.0, 36.0));
            if ui
                .add_enabled(!self.scenes.is_empty(), xfade_btn)
                .on_hover_text(format!(
                    "Fade out playing audio & crossfade to next scene ({:.1}s)",
                    self.prefs.crossfade_secs
                ))
                .clicked()
            {
                self.crossfade_next(None);
            }
            let panic_button = Button::new(
                RichText::new(format!("{} PANIC  Esc", icons::FLASH_ON))
                    .size(11.5)
                    .strong()
                    .color(RED_SOFT),
            )
            .fill(RED_BG)
            .stroke(Stroke::new(1.0, RED_BORDER))
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
            .min_size(Vec2::new(0.0, 36.0));
            if ui.add(panic_button).clicked() {
                self.panic();
            }

            ui.add_space(4.0);
            ui.add(Label::new(
                RichText::new(format!("{} MASTER", icons::VOLUME_UP))
                    .size(10.0)
                    .strong()
                    .color(pal().dim),
            ));
            let mut master = self.master.clamp(0.0, 1.0);
            let fader_w = if ui.available_width() > 430.0 {
                122.0
            } else {
                96.0
            };
            let accent = if self.engine.master_muted {
                pal().amber_chip_border
            } else {
                pal().amber
            };
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                if studio_fader(ui, &mut master, 0.0..=1.0, None, accent, fader_w, 22.0).changed() {
                    self.set_master(master);
                }
                vu_meter_bar(ui, "master_vu", fader_w, 5.0, self.engine.master_peak, self.engine.master_clipping);
            });
            ui.add(Label::new(
                RichText::new(if self.engine.master_muted {
                    "MUTED".to_string()
                } else {
                    format!("{}%", (self.master * 100.0).round() as i32)
                })
                .size(11.0)
                .strong()
                .color(pal().amber),
            ));
            let m_mute_btn = Button::new(
                RichText::new(if self.engine.master_muted {
                    format!("{} UNMUTE", icons::VOLUME_UP)
                } else {
                    format!("{} MUTE", icons::VOLUME_OFF)
                })
                .size(10.0)
                .strong()
                .color(if self.engine.master_muted { pal().amber_dark } else { pal().text }),
            )
            .fill(if self.engine.master_muted { pal().amber } else { pal().btn_bg })
            .stroke(Stroke::new(1.0, if self.engine.master_muted { pal().amber } else { pal().line2 }))
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .min_size(Vec2::new(0.0, 26.0));
            if ui.add(m_mute_btn).clicked() {
                self.set_master_muted(!self.engine.master_muted);
            }
            if self.engine.master_clipping {
                let clip_btn = Button::new(
                    RichText::new("CLIP")
                        .size(10.0)
                        .strong()
                        .color(RED_SOFT),
                )
                .fill(RED_BG_DEEP)
                .stroke(Stroke::new(1.0, RED))
                .min_size(Vec2::new(0.0, 24.0));
                if ui.add(clip_btn).on_hover_text("Click to clear clip indicator").clicked() {
                    self.engine.clear_clip_warning();
                    self.request_state();
                }
            }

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
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
            .corner_radius(CornerRadius::same(theme::RADIUS_PANEL))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);
                let mut new_scene = false;
                let mut import = false;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let sc_zip_lbl = if self.importing {
                            "Importing...".to_string()
                        } else {
                            format!("{} .zip", icons::FOLDER_ZIP)
                        };
                        if ui
                            .add_enabled(!self.importing, small_button(&sc_zip_lbl))
                            .clicked()
                        {
                            import = true;
                        }
                        if ui.add(small_primary_button(&format!("{} Scene", icons::ADD))).clicked() {
                            new_scene = true;
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(format!("{} SCENES", icons::QUEUE_MUSIC))
                                        .size(10.5)
                                        .strong()
                                        .color(pal().dim),
                                )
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
                                .color(pal().dim2),
                            )
                            .truncate(),
                        );
                    } else if !self.scenes.is_empty() {
                        ui.add(Label::new(RichText::new("NEXT: END").size(9.5).color(pal().dim2)));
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
                let scenes_scroll_out = ScrollArea::vertical()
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
                                    .color(pal().dim2),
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
                                let hk_sub = scene
                                    .hotkey
                                    .as_deref()
                                    .map(|hk| format!("  [{hk}]"))
                                    .unwrap_or_default();
                                let row = scene_row(
                                    ui,
                                    &(index + 1).to_string(),
                                    &scene.name,
                                    &format!(
                                        "{} sound{}{}{}",
                                        count,
                                        if count == 1 { "" } else { "s" },
                                        if playing { " - playing" } else { "" },
                                        hk_sub
                                    ),
                                    active,
                                    playing,
                                    if self.prefs.live_lock {
                                        None
                                    } else {
                                        Some((is_first, is_last))
                                    },
                                    if self.prefs.live_lock {
                                        None
                                    } else {
                                        Some(index)
                                    },
                                );
                                if let Some(moved) = row.reordered_to {
                                    ctx_action = Some(SceneContextAction::ReorderTo(moved.0, moved.1));
                                }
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
                                    if ui
                                        .button(format!(
                                            "Crossfade to scene ({:.1}s)",
                                            self.prefs.crossfade_secs
                                        ))
                                        .clicked()
                                    {
                                        ctx_action = Some(SceneContextAction::Crossfade(scene.clone()));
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
                self.record_scroll_bounds(ui, &scenes_scroll_out);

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
                        SceneContextAction::Crossfade(scene) => {
                            self.crossfade_to_scene(Some(scene.id), self.prefs.crossfade_secs);
                        }
                        SceneContextAction::Rename(scene) => self.open_rename_scene(&scene),
                        SceneContextAction::Edit(scene) => self.open_scene_editor(Some(&scene)),
                        SceneContextAction::Move(id, delta, None) => self.move_scene(&id, delta),
                        SceneContextAction::Move(id, _, Some(top)) => {
                            self.move_scene_extreme(&id, top)
                        }
                        SceneContextAction::ReorderTo(from, to) => self.reorder_scene_to(from, to),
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
                                .color(pal().dim2),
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
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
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
                            .color(pal().dim2),
                        ));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(
                                RichText::new("PADS").size(10.5).strong().color(pal().dim),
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
                        let cols_txt = if self.prefs.pad_grid.columns == 0 {
                            "Auto".to_string()
                        } else {
                            self.prefs.pad_grid.columns.to_string()
                        };
                        let grid_lbl = format!(
                            "{} {}·{}",
                            icons::GRID_VIEW,
                            self.prefs.pad_grid.density.label(),
                            cols_txt
                        );
                        ui.menu_button(grid_lbl, |ui| {
                            ui.label(RichText::new("Pad Density").size(10.5).strong().color(pal().dim));
                            for d in PadDensity::ALL {
                                if ui.selectable_label(self.prefs.pad_grid.density == d, d.label()).clicked() {
                                    self.prefs.pad_grid.density = d;
                                    self.prefs_dirty = true;
                                }
                            }
                            ui.separator();
                            ui.label(RichText::new("Columns").size(10.5).strong().color(pal().dim));
                            ui.horizontal_wrapped(|ui| {
                                if ui.selectable_label(self.prefs.pad_grid.columns == 0, "Auto").clicked() {
                                    self.prefs.pad_grid.columns = 0;
                                    self.prefs_dirty = true;
                                }
                                for c in 2u8..=8 {
                                    if ui.selectable_label(self.prefs.pad_grid.columns == c, c.to_string()).clicked() {
                                        self.prefs.pad_grid.columns = c;
                                        self.prefs_dirty = true;
                                    }
                                }
                            });
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Card width").size(10.5).color(pal().dim));
                                if ui
                                    .add(Slider::new(&mut self.prefs.pad_grid.card_scale, 0.75..=1.5).suffix("x").fixed_decimals(2))
                                    .changed()
                                {
                                    self.prefs_dirty = true;
                                }
                            });
                            if ui.checkbox(&mut self.prefs.pad_grid.show_tags, "Show badges & notes").changed() {
                                self.prefs_dirty = true;
                            }
                        });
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
                if let Some(scene) = &active_scene {
                    if !scene.note.trim().is_empty() {
                        ui.add_space(4.0);
                        Frame::new()
                            .fill(pal().amber_chip_bg)
                            .stroke(Stroke::new(1.0, pal().amber_chip_border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(
                                    Label::new(
                                        RichText::new(format!("Note: {}", scene.note.trim()))
                                            .size(10.5)
                                            .color(pal().amber),
                                    )
                                    .wrap(),
                                );
                            });
                    }
                }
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
                                RichText::new("No sounds yet.").strong().size(15.0).color(pal().text),
                            ));
                            ui.add_space(4.0);
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "Drop a .zip here, import one, or copy audio files into the library folder.",
                                    )
                                    .size(12.0)
                                    .color(pal().dim),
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
                                        RichText::new(&info.library_dir).size(10.0).color(pal().dim2),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    }
                } else {
                    if self.scenes_loaded && self.scenes.is_empty() {
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(Label::new(
                                    RichText::new("No scenes yet.").strong().size(12.5).color(pal().text),
                                ));
                                ui.add(Label::new(
                                    RichText::new(
                                        "Scenes are your ordered cue list. Create one and pick its sounds, or import a .zip - each subfolder becomes a scene.",
                                    )
                                    .size(11.0)
                                    .color(pal().dim),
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
                            let is_playing = live_ids.contains(&track.id);
                            PadView {
                                track: track.clone(),
                                status,
                                playing: is_playing,
                                armed_stop: is_playing
                                    && self
                                        .double_tap_armed
                                        .get(&track.id)
                                        .map(|at| at.elapsed() <= Duration::from_secs(2))
                                        .unwrap_or(false),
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
                        let mut hover_act: Option<(String, HoverPadAction)> = None;
                        let mut pad_action: Option<PadContextAction> = None;
                        let hover_keys = HoverKeyLabels {
                            fade: self.prefs.shortcuts.hover_fade.as_str(),
                            crossfade: self.prefs.shortcuts.hover_crossfade.as_str(),
                            cut: self.prefs.shortcuts.hover_cut.as_str(),
                            stop_loop: self.prefs.shortcuts.hover_stop_loop.as_str(),
                        };
                        let scenes_list = self.scenes.clone();
                        let active_scene_id = active_scene.as_ref().map(|s| s.id.clone());
                        let active_scene_name = active_scene.as_ref().map(|s| s.name.clone());
                        let can_reorder = query.is_empty() && !self.prefs.live_lock;
                        let has_custom_order = !self.track_config.order.is_empty();
                        let total_pads = pads.len();
                        let scroll_h = ui.available_height().max(60.0);
                        let mut pad_reorder: Option<(usize, usize)> = None;
                        let mut frame_hover: Option<String> = None;
                        let grid_density = self.prefs.pad_grid.density;
                        let fixed_cols = self.prefs.pad_grid.columns;
                        let card_scale = self.prefs.pad_grid.card_scale.clamp(0.75, 1.5);
                        let show_pad_tags = self.prefs.pad_grid.show_tags;
                        let pad_h = grid_density.pad_height();
                        let pads_scroll_out = ScrollArea::vertical()
                            .id_salt("pads_scroll")
                            .max_height(scroll_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let available = (ui.available_width() - 8.0).max(110.0);
                                let min_pad = (162.0 * card_scale).clamp(112.0, 260.0);
                                let cols = if fixed_cols > 0 {
                                    usize::from(fixed_cols).clamp(1, 8)
                                } else {
                                    (((available + gap) / (min_pad + gap)).floor() as usize).max(1)
                                };
                                let pad_w = ((available - gap * (cols as f32 - 1.0)) / cols as f32).max(96.0);
                                Grid::new("pads_grid")
                                    .num_columns(cols)
                                    .spacing(Vec2::new(gap, gap))
                                    .show(ui, |ui| {
                                        for (index, pad) in pads.iter().enumerate() {
                                            let cell = pad_cell(
                                                ui,
                                                pad,
                                                pad_w,
                                                pad_h,
                                                show_pad_tags,
                                                if can_reorder { Some(index) } else { None },
                                                &hover_keys,
                                            );
                                            if cell.hovered {
                                                frame_hover = Some(pad.track.id.clone());
                                            }
                                            if let Some(from) = cell.dropped_from {
                                                pad_reorder = Some((from, index));
                                            }
                                            if let Some(act) = cell.hover_action {
                                                hover_act = Some((pad.track.id.clone(), act));
                                            } else if cell.response.clicked() {
                                                clicked_pad = Some(index);
                                            }
                                            let resp = cell.response;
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
                                                    if ui.button("Fade out sound (2s)").clicked() {
                                                        pad_action = Some(PadContextAction::FadeOut(
                                                            track.id.clone(),
                                                            2.0,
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
                                                if ui.button("Fade in sound (2s)").clicked() {
                                                    pad_action = Some(PadContextAction::FadeIn(
                                                        track.id.clone(),
                                                        None,
                                                        2.0,
                                                    ));
                                                    ui.close();
                                                }
                                                if ui
                                                    .button(format!(
                                                        "Crossfade into sound ({:.1}s)",
                                                        self.prefs.crossfade_secs
                                                    ))
                                                    .clicked()
                                                {
                                                    pad_action = Some(PadContextAction::CrossfadeInto(
                                                        track.id.clone(),
                                                        self.prefs.crossfade_secs,
                                                    ));
                                                    ui.close();
                                                }
                                                if ui.button("Cut into sound (stop others)").clicked() {
                                                    pad_action = Some(PadContextAction::CutInto(
                                                        track.id.clone(),
                                                    ));
                                                    ui.close();
                                                }
                                                ui.menu_button("Fade in...", |ui| {
                                                    for secs in [1.0f32, 2.0, 3.0, 5.0] {
                                                        if ui.button(format!("Play with {secs:.0}s fade in")).clicked() {
                                                            pad_action = Some(PadContextAction::FadeIn(
                                                                track.id.clone(),
                                                                None,
                                                                secs,
                                                            ));
                                                            ui.close();
                                                        }
                                                    }
                                                    ui.separator();
                                                    if ui.button("Loop with 2s fade in").clicked() {
                                                        pad_action = Some(PadContextAction::FadeIn(
                                                            track.id.clone(),
                                                            Some(true),
                                                            2.0,
                                                        ));
                                                        ui.close();
                                                    }
                                                });
                                                if ui.button("Preview in headphones (PFL)").clicked() {
                                                    pad_action = Some(PadContextAction::PreviewCue(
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
                                                if ui.button("Assign hotkey...").clicked() {
                                                    pad_action = Some(PadContextAction::AssignHotkey(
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
                        self.record_scroll_bounds(ui, &pads_scroll_out);
                        if ui.rect_contains_pointer(pads_scroll_out.inner_rect) {
                            self.pads_area_hovered = true;
                        }
                        if frame_hover.is_some() {
                            self.frame_hovered_pad = frame_hover;
                        }
                        if let Some((tid, act)) = hover_act {
                            self.perform_pad_hover_action(&tid, act);
                        }
                        if let Some((from, to)) = pad_reorder {
                            self.reorder_pad_to(from, to);
                        }
                        if let Some(index) = clicked_pad {
                            let track_id = pads[index].track.id.clone();
                            self.toggle_pad(&track_id);
                        }
                        if let Some(act) = pad_action {
                            match act {
                                PadContextAction::Play(id) => self.play_track(&id, None),
                                PadContextAction::PlayLoop(id) => self.play_track(&id, Some(true)),
                                PadContextAction::FadeIn(id, force_loop, secs) => {
                                    self.play_track_with_overrides(&id, force_loop, Some(secs));
                                }
                                PadContextAction::CrossfadeInto(id, secs) => {
                                    self.crossfade_to_track(&id, None, secs);
                                }
                                PadContextAction::CutInto(id) => {
                                    self.cut_to_track(&id);
                                }
                                PadContextAction::FadeOut(id, secs) => {
                                    self.engine.stop_track(&id, Some(secs));
                                    self.request_state();
                                }
                                PadContextAction::PreviewCue(id) => self.preview_cue_track(&id),
                                PadContextAction::Stop(id) => {
                                    self.engine.stop_track(&id, None);
                                    self.request_state();
                                }
                                PadContextAction::Rename(track) => self.open_rename_sound(&track),
                                PadContextAction::Edit(track) => self.open_edit_sound(&track),
                                PadContextAction::AssignHotkey(track) => {
                                    self.open_edit_sound_with_focus(&track, true);
                                }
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
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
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
                                    .color(pal().amber),
                            ));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(
                                RichText::new(format!("{} NOW PLAYING", icons::EQUALIZER))
                                    .size(10.5)
                                    .strong()
                                    .color(pal().dim),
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
                        peak: inst.peak,
                        pending_delay: inst.pending_delay,
                        peaks: match self.decoded.get(&inst.track_id) {
                            Some(DecodedSlot::Ready { decoded, .. }) => Some(decoded.peaks.clone()),
                            _ => None,
                        },
                    })
                    .collect();

                if rows.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.add(Label::new(
                            RichText::new("Nothing playing.").size(12.5).color(pal().dim),
                        ));
                        ui.add(
                            Label::new(
                                RichText::new("Sounds you trigger show up here.")
                                    .size(10.5)
                                    .color(pal().dim2),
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
                                    .fill(pal().panel2)
                                    .stroke(Stroke::new(
                                        1.0,
                                        if row.muted { pal().amber_chip_border } else { pal().line },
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
                                                                        .color(pal().text),
                                                                )
                                                                .truncate(),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        if row.pending_delay > 0.0 {
                                            ui.add(Label::new(
                                                RichText::new(format!(
                                                    "Starts in {:.1}s...",
                                                    row.pending_delay
                                                ))
                                                .size(11.0)
                                                .strong()
                                                .color(pal().amber),
                                            ));
                                        } else {
                                            let ratio = if row.duration > 0.0 {
                                                (row.pos / row.duration).clamp(0.0, 1.0)
                                            } else {
                                                0.0
                                            };
                                            let (bar_hit, bar_resp) = ui.allocate_exact_size(
                                                Vec2::new(ui.available_width(), 16.0),
                                                Sense::click_and_drag(),
                                            );
                                            if (bar_resp.clicked() || bar_resp.dragged()) && row.duration > 0.0 {
                                                if let Some(p) = bar_resp.interact_pointer_pos() {
                                                    let norm = ((p.x - bar_hit.left()) / bar_hit.width().max(1.0)).clamp(0.0, 1.0);
                                                    actions.push(LiveAction::Seek(row.iid, norm * row.duration));
                                                }
                                            }
                                            let bar_rect = egui::Rect::from_center_size(
                                                bar_hit.center(),
                                                Vec2::new(bar_hit.width(), 12.0),
                                            );
                                            let painter = ui.painter();
                                            painter.rect_filled(
                                                bar_rect,
                                                CornerRadius::same(3),
                                                pal().input_bg,
                                            );
                                            if let Some(peaks) = &row.peaks {
                                                let n = peaks.len().max(1);
                                                let step = bar_rect.width() / n as f32;
                                                let bar_w = (step - 1.0).max(1.0);
                                                let play_x = bar_rect.left() + bar_rect.width() * ratio;
                                                for (idx, &amp) in peaks.iter().enumerate() {
                                                    let x = bar_rect.left() + idx as f32 * step;
                                                    let h = (bar_rect.height() * amp.clamp(0.14, 1.0)).max(2.0);
                                                    let r = egui::Rect::from_center_size(
                                                        egui::pos2(x + bar_w * 0.5, bar_rect.center().y),
                                                        Vec2::new(bar_w, h),
                                                    );
                                                    let col = if x <= play_x { pal().amber } else { pal().line_hover };
                                                    painter.rect_filled(r, CornerRadius::same(1), col);
                                                }
                                            } else if ratio > 0.0 {
                                                let width = bar_rect.width() * ratio;
                                                let fill = egui::Rect::from_min_size(
                                                    bar_rect.min,
                                                    Vec2::new(width.max(3.0), bar_rect.height()),
                                                );
                                                painter.rect_filled(
                                                    fill,
                                                    CornerRadius::same(3),
                                                    pal().amber,
                                                );
                                            }
                                            if row.duration > 0.0 {
                                                if let Some(cfg) = self.track_config.settings.get(&row.track_id) {
                                                    for bm in &cfg.bookmarks {
                                                        let bm_x = bar_rect.left()
                                                            + bar_rect.width() * (bm.time_secs / row.duration).clamp(0.0, 1.0);
                                                        painter.line_segment(
                                                            [
                                                                egui::pos2(bm_x, bar_rect.top()),
                                                                egui::pos2(bm_x, bar_rect.bottom()),
                                                            ],
                                                            Stroke::new(1.5, GREEN),
                                                        );
                                                    }
                                                }
                                                let knob_x = bar_rect.left() + bar_rect.width() * ratio;
                                                painter.line_segment(
                                                    [
                                                        egui::pos2(knob_x, bar_rect.top()),
                                                        egui::pos2(knob_x, bar_rect.bottom()),
                                                    ],
                                                    Stroke::new(1.5, pal().text),
                                                );
                                            }
                                            ui.add_space(2.0);
                                            vu_meter_bar(ui, ("live_vu", row.iid), ui.available_width(), 4.0, row.peak, row.peak >= 0.99);
                                        }
                                        ui.add_space(3.0);
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let track_eq_on = self
                                                        .track_config
                                                        .settings
                                                        .get(&row.track_id)
                                                        .map(|c| !c.eq.is_flat())
                                                        .unwrap_or(false);
                                                    let eq_open = self.quick_eq_iid == Some(row.iid);
                                                    let eq_btn = Button::new(
                                                        RichText::new(format!("{} EQ", icons::EQUALIZER))
                                                            .size(9.0)
                                                            .strong()
                                                            .color(if track_eq_on || eq_open {
                                                                pal().amber
                                                            } else {
                                                                pal().dim
                                                            }),
                                                    )
                                                    .fill(if track_eq_on || eq_open {
                                                        pal().amber_chip_bg
                                                    } else {
                                                        pal().btn_bg
                                                    })
                                                    .stroke(Stroke::new(1.0, pal().line2))
                                                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                                    .min_size(Vec2::new(34.0, 20.0));
                                                    if ui.add(eq_btn).on_hover_text("Toggle live 3-Band EQ").clicked() {
                                                        actions.push(LiveAction::ToggleQuickEq(row.iid));
                                                    }
                                                    if row.duration > 0.0 {
                                                        let bm_btn = Button::new(
                                                            RichText::new(format!("{} BM", icons::BOOKMARK_ADD))
                                                                .size(9.0)
                                                                .color(pal().dim),
                                                        )
                                                        .fill(pal().btn_bg)
                                                        .stroke(Stroke::new(1.0, pal().line2))
                                                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                                        .min_size(Vec2::new(36.0, 20.0));
                                                        if ui
                                                            .add(bm_btn)
                                                            .on_hover_text("Drop timestamp bookmark here")
                                                            .clicked()
                                                        {
                                                            actions.push(LiveAction::AddBookmark(
                                                                row.track_id.clone(),
                                                                row.pos,
                                                            ));
                                                        }
                                                    }
                                                    ui.add(Label::new(
                                                        RichText::new(if row.looping {
                                                            "LOOP"
                                                        } else {
                                                            "ONE-SHOT"
                                                        })
                                                        .size(9.5)
                                                        .strong()
                                                        .color(if row.looping { pal().amber } else { pal().dim2 }),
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
                                                                .color(pal().dim),
                                                            ));
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        if let Some(cfg) = self.track_config.settings.get(&row.track_id) {
                                            if !cfg.note.trim().is_empty() {
                                                ui.label(
                                                    RichText::new(format!("Note: {}", cfg.note.trim()))
                                                        .size(9.5)
                                                        .color(pal().dim),
                                                );
                                            }
                                            if !cfg.bookmarks.is_empty() && row.duration > 0.0 {
                                                ui.horizontal_wrapped(|ui| {
                                                    for bm in &cfg.bookmarks {
                                                        let lbl = format!("{} {}", fmt_time(bm.time_secs), bm.label);
                                                        if ui
                                                            .add(
                                                                Button::new(RichText::new(lbl).size(9.0).color(GREEN))
                                                                    .fill(GREEN_BG)
                                                                    .stroke(Stroke::new(1.0, GREEN_BORDER))
                                                                    .min_size(Vec2::new(0.0, 18.0)),
                                                            )
                                                            .clicked()
                                                        {
                                                            actions.push(LiveAction::Seek(row.iid, bm.time_secs));
                                                        }
                                                    }
                                                });
                                            }
                                        }
                                        if self.quick_eq_iid == Some(row.iid) {
                                            let prev_eq = self
                                                .track_config
                                                .settings
                                                .get(&row.track_id)
                                                .map(|c| c.eq)
                                                .unwrap_or_default();
                                            let prev_norm = self
                                                .track_config
                                                .settings
                                                .get(&row.track_id)
                                                .and_then(|c| c.normalize_db);
                                            let mut eq = prev_eq;
                                            Frame::new()
                                                .fill(pal().input_bg)
                                                .stroke(Stroke::new(1.0, pal().line))
                                                .corner_radius(CornerRadius::same(6))
                                                .inner_margin(Margin::same(6))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.checkbox(&mut eq.enabled, "3-Band EQ");
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if ui.add(small_button("Flat")).clicked() {
                                                                eq = EqSettings {
                                                                    enabled: eq.enabled,
                                                                    low_db: 0.0,
                                                                    mid_db: 0.0,
                                                                    high_db: 0.0,
                                                                };
                                                            }
                                                        });
                                                    });
                                                    ui.add(Slider::new(&mut eq.low_db, -12.0..=12.0).text("Low").suffix(" dB").fixed_decimals(1));
                                                    ui.add(Slider::new(&mut eq.mid_db, -12.0..=12.0).text("Mid").suffix(" dB").fixed_decimals(1));
                                                    ui.add(Slider::new(&mut eq.high_db, -12.0..=12.0).text("High").suffix(" dB").fixed_decimals(1));
                                                });
                                            if eq != prev_eq {
                                                self.engine.set_track_dsp(&row.track_id, eq, prev_norm);
                                                let entry = self.track_config.settings.entry(row.track_id.clone()).or_default();
                                                entry.eq = eq;
                                                self.quick_eq_dirty = Some((row.track_id.clone(), eq, Instant::now()));
                                            }
                                        }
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
                                                            .color(if row.muted { pal().amber } else { pal().text }),
                                                    ));
                                                    ui.with_layout(
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| {
                                                            ui.add(Label::new(
                                                                RichText::new("VOLUME")
                                                                    .size(9.5)
                                                                    .strong()
                                                                    .color(pal().dim2),
                                                            ));
                                                        },
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(3.0);
                                        let fader_w = ui.available_width();
                                        let fader_color =
                                            if row.muted { pal().amber_chip_border } else { pal().amber };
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
                                        let gap = 5.0;
                                        let btn_w = ((ui.available_width() - gap * 3.0) / 4.0).max(46.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = gap;
                                            let mute_btn = if row.muted {
                                                Button::new(
                                                    RichText::new("UNMUTE")
                                                        .size(9.5)
                                                        .strong()
                                                        .color(pal().amber_dark),
                                                )
                                                .fill(pal().amber)
                                                .stroke(Stroke::NONE)
                                            } else {
                                                Button::new(
                                                    RichText::new("MUTE").size(9.5).color(pal().text),
                                                )
                                                .fill(pal().btn_bg)
                                                .stroke(Stroke::new(1.0, pal().line2))
                                            }
                                            .min_size(Vec2::new(btn_w, 26.0));
                                            if ui.add(mute_btn).clicked() {
                                                actions.push(LiveAction::Mute(row.iid, !row.muted));
                                            }

                                            let loop_btn = Button::new(
                                                RichText::new(if row.looping {
                                                    "LOOP"
                                                } else {
                                                    "1-SHOT"
                                                })
                                                .size(9.5)
                                                .color(if row.looping { pal().amber } else { pal().text }),
                                            )
                                            .fill(if row.looping { pal().amber_chip_bg } else { pal().btn_bg })
                                            .stroke(Stroke::new(
                                                1.0,
                                                if row.looping { pal().amber_chip_border } else { pal().line2 },
                                            ))
                                            .min_size(Vec2::new(btn_w, 26.0));
                                            if ui.add(loop_btn).clicked() {
                                                actions.push(LiveAction::Loop(row.iid, !row.looping));
                                            }

                                            let fade_btn = Button::new(
                                                RichText::new("FADE")
                                                    .size(9.5)
                                                    .strong()
                                                    .color(pal().amber),
                                            )
                                            .fill(pal().amber_chip_bg)
                                            .stroke(Stroke::new(1.0, pal().amber_chip_border))
                                            .min_size(Vec2::new(btn_w, 26.0));
                                            if ui
                                                .add(fade_btn)
                                                .on_hover_text("Fade out only this track (2.0s)")
                                                .clicked()
                                            {
                                                actions.push(LiveAction::FadeOut(row.iid, 2.0));
                                            }

                                            let stop_btn = Button::new(
                                                RichText::new("STOP")
                                                    .size(9.5)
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
                                    if ui.button("Fade out (2s)").clicked() {
                                        actions.push(LiveAction::FadeOut(row.iid, 2.0));
                                        ui.close();
                                    }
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
                                LiveAction::Seek(iid, pos) => {
                                    if self.engine.seek(iid, pos) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::FadeOut(iid, fade) => {
                                    if self.engine.stop(iid, fade) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::Stop(iid) => {
                                    if self.engine.stop_with_default_fade(iid) {
                                        self.request_state();
                                    }
                                }
                                LiveAction::EditTrack(track_id) => {
                                    if let Some(track) = self.track_index.get(&track_id).cloned() {
                                        self.open_edit_sound(&track);
                                    }
                                }
                                LiveAction::ToggleQuickEq(iid) => {
                                    self.quick_eq_iid = if self.quick_eq_iid == Some(iid) {
                                        None
                                    } else {
                                        Some(iid)
                                    };
                                }
                                LiveAction::AddBookmark(track_id, at_secs) => {
                                    let entry = self.track_config.settings.entry(track_id.clone()).or_default();
                                    let label = format!("Cue {}", entry.bookmarks.len() + 1);
                                    entry.bookmarks.push(TrackBookmark { time_secs: at_secs, label });
                                    entry.bookmarks.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
                                    let next_bm = entry.bookmarks.clone();
                                    self.net.edit_track(
                                        track_id,
                                        TrackEditRequest {
                                            bookmarks: Some(next_bm),
                                            ..Default::default()
                                        },
                                    );
                                    self.show_toast(format!("Bookmarked @ {}", fmt_time(at_secs)), false);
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
                    .color(pal().text),
            ));
            ui.add_space(8.0);
            ui.add(Label::new(
                RichText::new("Scene name").size(10.5).color(pal().dim),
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
            ui.add_space(6.0);
            let scene_hk_conflict =
                self.hotkey_conflict(&editor.hotkey, editor.scene_id.as_deref(), None);
            hotkey_picker_row(
                ui,
                ctx,
                "Scene hotkey",
                &mut editor.hotkey,
                &mut editor.listening_hotkey,
                scene_hk_conflict.as_deref(),
            );
            ui.add_space(6.0);
            ui.add(Label::new(
                RichText::new("Rehearsal / Director note").size(10.5).color(pal().dim),
            ));
            ui.add(
                TextEdit::singleline(&mut editor.note)
                    .hint_text("e.g. Cue lights on blackout, fade after line...")
                    .char_limit(400)
                    .desired_width(f32::INFINITY),
            );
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
                            .color(pal().dim2),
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
                                                .color(pal().dim2),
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
                                                RichText::new(&track.name).size(12.0).color(pal().text),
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
                    RichText::new("Order in scene (drag or use ^ / v)").size(10.5).color(pal().dim),
                ));
                let mut swap_req: Option<(usize, usize)> = None;
                let mut move_req: Option<(usize, usize)> = None;
                let order_h = (body_h * 0.36).clamp(80.0, 130.0);
                ScrollArea::vertical()
                    .id_salt("order_scroll")
                    .max_height(order_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (idx, id) in active_order.iter().enumerate() {
                            if let Some(track) = self.track_index.get(id) {
                                ui.push_id(("ord", id), |ui| {
                                    let row_frame = Frame::new()
                                        .fill(pal().panel2)
                                        .stroke(Stroke::new(1.0, pal().line))
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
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
                                                                    .color(pal().text),
                                                                )
                                                                .truncate(),
                                                            );
                                                        },
                                                    );
                                                });
                                            });
                                        });
                                    let drag_resp = ui.interact(
                                        row_frame.response.rect,
                                        ui.scope_id().with(("ord_dnd", id)),
                                        Sense::drag(),
                                    );
                                    drag_resp.dnd_set_drag_payload(EditorOrderDrag(idx));
                                    if drag_resp.dnd_hover_payload::<EditorOrderDrag>().is_some() {
                                        ui.painter().rect_stroke(
                                            row_frame.response.rect,
                                            CornerRadius::same(4),
                                            Stroke::new(1.5, pal().amber),
                                            StrokeKind::Inside,
                                        );
                                    }
                                    if let Some(payload) = drag_resp.dnd_release_payload::<EditorOrderDrag>() {
                                        if payload.0 != idx {
                                            move_req = Some((payload.0, idx));
                                        }
                                    }
                                });
                            }
                        }
                    });
                if let Some((from, to)) = move_req {
                    let mut next = active_order;
                    if from < next.len() && to < next.len() {
                        let moved = next.remove(from);
                        next.insert(to, moved);
                        editor.ordered_tracks = next;
                    }
                } else if let Some((a, b)) = swap_req {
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
                                .color(pal().dim),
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
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.shortcut_escape_consumed {
                self.editor = Some(editor);
                return;
            }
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
                RichText::new("Delete scene?").size(15.0).strong().color(pal().text),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "Delete \"{}\"?\n\nThe sound files stay in the library.",
                        scene.name
                    ))
                    .size(12.0)
                    .color(pal().dim),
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
                RichText::new("Rename scene").size(15.0).strong().color(pal().text),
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
                RichText::new("Rename sound").size(15.0).strong().color(pal().text),
            ));
            ui.add_space(4.0);
            ui.add(
                Label::new(
                    RichText::new("Renames the audio file on disk and updates all scenes.")
                        .size(11.0)
                        .color(pal().dim),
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
                RichText::new("Edit sound").size(16.0).strong().color(pal().text),
            ));
            ui.add_space(8.0);
            ScrollArea::vertical()
                .id_salt("edit_sound_body")
                .max_height((modal_h - 90.0).max(180.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(Label::new(RichText::new("Name").size(10.5).color(pal().dim)));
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
                        RichText::new("Library folder (empty = root)").size(10.5).color(pal().dim),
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
                                    .color(pal().amber),
                            );
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(Label::new(
                                    RichText::new("Default volume").size(11.0).color(pal().dim),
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
                        pal().amber,
                        vol_w,
                        28.0,
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut state.looping, "Loop by default");
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(Label::new(RichText::new("Fade in").size(11.0).color(pal().dim)));
                        ui.add(Slider::new(&mut state.fade_in, 0.0..=5.0).suffix("s").fixed_decimals(2));
                    });
                    ui.horizontal(|ui| {
                        ui.add(Label::new(RichText::new("Fade out").size(11.0).color(pal().dim)));
                        ui.add(Slider::new(&mut state.fade_out, 0.0..=8.0).suffix("s").fixed_decimals(2));
                    });
                    ui.horizontal(|ui| {
                        ui.add(Label::new(RichText::new("Start delay").size(11.0).color(pal().dim)));
                        ui.add(Slider::new(&mut state.delay_secs, 0.0..=15.0).suffix("s").fixed_decimals(1));
                    });
                    ui.add_space(6.0);
                    ui.add(Label::new(
                        RichText::new("Auto-ducking").size(10.5).color(pal().dim),
                    ));
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut state.duck_role, DuckRole::Normal, "Normal");
                        ui.selectable_value(
                            &mut state.duck_role,
                            DuckRole::MusicBed,
                            "Music bed (ducks under voice)",
                        );
                        ui.selectable_value(
                            &mut state.duck_role,
                            DuckRole::DuckOthers,
                            "Foreground (ducks beds)",
                        );
                    });
                    if state.duck_role == DuckRole::DuckOthers {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(Label::new(
                                RichText::new("Duck music beds to").size(11.0).color(pal().dim),
                            ));
                            let mut pct = (state.duck_depth * 100.0).round();
                            if ui
                                .add(Slider::new(&mut pct, 5.0..=100.0).suffix("%").fixed_decimals(0))
                                .changed()
                            {
                                state.duck_depth = (pct / 100.0).clamp(0.05, 1.0);
                            }
                        });
                    }
                    ui.add_space(6.0);
                    let hk_conflict =
                        self.hotkey_conflict(&state.hotkey, None, Some(state.track_id.as_str()));
                    hotkey_picker_row(
                        ui,
                        ctx,
                        "Pad hotkey",
                        &mut state.hotkey,
                        &mut state.listening_hotkey,
                        hk_conflict.as_deref(),
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Category:").size(10.5).color(pal().dim));
                        for (cat, lbl) in [
                            (PadCategory::Default, "None"),
                            (PadCategory::Music, "Music"),
                            (PadCategory::Sfx, "SFX"),
                            (PadCategory::Ambience, "Ambience"),
                            (PadCategory::Voice, "Voice"),
                        ] {
                            ui.selectable_value(&mut state.category, cat, lbl);
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Pad color:").size(10.5).color(pal().dim));
                        if ui.selectable_label(state.color.is_none(), "Default").clicked() {
                            state.color = None;
                        }
                        for (rgb, name) in [
                            ([0x3b, 0x82, 0xf6], "Blue"),
                            ([0xe8, 0x9b, 0x3c], "Amber"),
                            ([0x22, 0xc5, 0x5e], "Green"),
                            ([0xa8, 0x55, 0xf7], "Violet"),
                            ([0xef, 0x44, 0x44], "Red"),
                        ] {
                            let is_sel = state.color == Some(rgb);
                            let swatch = Button::new(RichText::new(name).size(10.5).color(pal().text))
                                .fill(Color32::from_rgb(rgb[0] / 3, rgb[1] / 3, rgb[2] / 3))
                                .stroke(Stroke::new(
                                    if is_sel { 2.0 } else { 1.0 },
                                    Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                ))
                                .small();
                            if ui.add(swatch).clicked() {
                                state.color = Some(rgb);
                            }
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut state.eq.enabled, "Enable 3-Band EQ");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(small_button("Reset EQ")).clicked() {
                                state.eq = EqSettings {
                                    enabled: state.eq.enabled,
                                    low_db: 0.0,
                                    mid_db: 0.0,
                                    high_db: 0.0,
                                };
                            }
                        });
                    });
                    ui.add_enabled_ui(state.eq.enabled, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Low (120Hz)").size(10.5).color(pal().dim));
                            ui.add(Slider::new(&mut state.eq.low_db, -12.0..=12.0).suffix(" dB").fixed_decimals(1));
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Mid (1kHz)").size(10.5).color(pal().dim));
                            ui.add(Slider::new(&mut state.eq.mid_db, -12.0..=12.0).suffix(" dB").fixed_decimals(1));
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("High (6.5k)").size(10.5).color(pal().dim));
                            ui.add(Slider::new(&mut state.eq.high_db, -12.0..=12.0).suffix(" dB").fixed_decimals(1));
                        });
                    });

                    if let Some(DecodedSlot::Ready { decoded, .. }) = self.decoded.get(&state.track_id) {
                        let suggested = suggested_normalize_db(decoded.rms_dbfs, decoded.peak_dbfs);
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Peak: {:.1} dBFS  |  RMS: {:.1} dBFS",
                                    decoded.peak_dbfs, decoded.rms_dbfs
                                ))
                                .size(10.5)
                                .color(pal().dim),
                            );
                            if ui.add(small_button(&format!("Auto-Normalize ({:+.1} dB)", suggested))).clicked() {
                                state.normalize_db = Some(suggested);
                            }
                            if state.normalize_db.is_some() && ui.add(small_button("Clear Normalize")).clicked() {
                                state.normalize_db = None;
                            }
                        });
                    }
                    if let Some(mut norm) = state.normalize_db {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Normalize trim").size(10.5).color(pal().dim));
                            if ui.add(Slider::new(&mut norm, -18.0..=12.0).suffix(" dB").fixed_decimals(1)).changed() {
                                state.normalize_db = Some(norm);
                            }
                        });
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(RichText::new("Rehearsal Note").size(10.5).color(pal().dim));
                    ui.add(
                        TextEdit::singleline(&mut state.note)
                            .hint_text("Cues, director notes, stage timings...")
                            .char_limit(400)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("Timestamp Bookmarks").size(10.5).color(pal().dim));
                    let mut remove_bm: Option<usize> = None;
                    for (idx, bm) in state.bookmarks.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(fmt_time(bm.time_secs)).monospace().size(10.5).color(GREEN));
                            ui.label(RichText::new(&bm.label).size(11.0).color(pal().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_button("Remove")).clicked() {
                                    remove_bm = Some(idx);
                                }
                            });
                        });
                    }
                    if let Some(idx) = remove_bm {
                        state.bookmarks.remove(idx);
                    }
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut state.new_bm_time)
                                .hint_text("sec (e.g. 42.5)")
                                .desired_width(92.0),
                        );
                        ui.add(
                            TextEdit::singleline(&mut state.new_bm_label)
                                .hint_text("Label (e.g. Verse 2)")
                                .desired_width((ui.available_width() - 70.0).max(90.0)),
                        );
                        if ui.add(small_button("+ Add")).clicked() {
                            if let Ok(sec) = state.new_bm_time.trim().parse::<f32>() {
                                if sec.is_finite() && sec >= 0.0 {
                                    let lbl = state.new_bm_label.trim().to_string();
                                    state.bookmarks.push(TrackBookmark {
                                        time_secs: sec,
                                        label: if lbl.is_empty() { "Cue".to_string() } else { lbl },
                                    });
                                    state.bookmarks.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
                                    state.new_bm_time.clear();
                                    state.new_bm_label.clear();
                                }
                            }
                        }
                    });

                    if !scenes_snapshot.is_empty() {
                        ui.add_space(8.0);
                        ui.add(Label::new(
                            RichText::new("Included in scenes").size(10.5).color(pal().dim),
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
            self.engine.set_track_dsp(&state.track_id, state.eq, state.normalize_db);
            self.net.edit_track(
                state.track_id,
                TrackEditRequest {
                    name: Some(state.name.trim().to_string()),
                    folder: Some(state.folder.trim().to_string()),
                    gain: Some(state.gain),
                    looping: Some(state.looping),
                    fade_in: Some(state.fade_in),
                    fade_out: Some(state.fade_out),
                    delay_secs: Some(state.delay_secs),
                    duck_role: Some(state.duck_role),
                    duck_depth: Some(state.duck_depth),
                    hotkey: Some(state.hotkey.clone()),
                    category: Some(state.category),
                    color: state.color,
                    clear_color: state.color.is_none(),
                    eq: Some(state.eq),
                    normalize_db: state.normalize_db,
                    clear_normalize: state.normalize_db.is_none(),
                    note: Some(state.note.trim().to_string()),
                    bookmarks: Some(state.bookmarks),
                },
            );
            return;
        }
        if cancel || modal.should_close() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.shortcut_escape_consumed {
                self.edit_sound = Some(state);
                return;
            }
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
                RichText::new("Delete sound file?").size(15.0).strong().color(pal().text),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "Permanently delete \"{}\" ({}) from disk and remove it from all scenes?",
                        track.name, track.rel
                    ))
                    .size(12.0)
                    .color(pal().dim),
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

    fn bt_modal(&mut self, ctx: &egui::Context) {
        if !self.bt_open {
            return;
        }
        let mut close = false;
        let mut rescan = false;
        let summary = self.bt_summary.clone();
        let pan_addrs: Vec<&AddressInfo> = self
            .addresses
            .iter()
            .filter(|a| a.kind == "bt_pan")
            .collect();
        let (modal_w, modal_h) = modal_bounds(ctx, 520.0);

        let modal = egui::Modal::new(egui::Id::unique("bt_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.add(Label::new(
                    RichText::new("Connect Phone via Bluetooth")
                        .size(16.0)
                        .strong()
                        .color(pal().text),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Rescan")).clicked() {
                        rescan = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "Connect your Android phone directly over Classic Bluetooth (RFCOMM) â€” no Wi-Fi router, no hotspot, and no USB cable required.",
                    )
                    .size(11.5)
                    .color(pal().dim),
                )
                .wrap(),
            );
            ui.add_space(8.0);

            ScrollArea::vertical()
                .id_salt("bt_modal_scroll")
                .max_height((modal_h - 110.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(
                            1.0,
                            if summary.connected_clients > 0 || summary.radio_ready {
                                GREEN_BORDER
                            } else {
                                RED_BORDER
                            },
                        ))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            let radio_lbl = summary
                                .radio_name
                                .as_deref()
                                .unwrap_or("Bluetooth Radio");
                            let status_lbl = if summary.radio_ready {
                                format!(
                                    "{radio_lbl}: Ready (RFCOMM ch {})  |  {} phone(s) connected",
                                    summary.channel.unwrap_or(0),
                                    summary.connected_clients
                                )
                            } else {
                                "Windows Bluetooth Radio Off / Unavailable".to_string()
                            };
                            ui.label(
                                RichText::new(status_lbl)
                                    .size(11.5)
                                    .strong()
                                    .color(if summary.radio_ready { GREEN } else { RED_SOFT }),
                            );
                            if let Some(note) = &summary.note {
                                ui.add_space(4.0);
                                ui.add(Label::new(RichText::new(note).size(10.5).color(pal().dim)).wrap());
                            }
                        });

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("PAIRED PHONES ({})", summary.paired_devices.len()))
                            .size(10.5)
                            .strong()
                            .color(pal().dim),
                    );
                    ui.add_space(4.0);
                    if summary.paired_devices.is_empty() {
                        ui.label(
                            RichText::new(
                                "No paired Bluetooth devices found. Pair your phone once in Windows Settings -> Bluetooth & devices, then open Soundy Mixer on Android and tap Bluetooth.",
                            )
                            .size(11.0)
                            .color(pal().dim2),
                        );
                    } else {
                        for dev in &summary.paired_devices {
                            Frame::new()
                                .fill(pal().panel2)
                                .stroke(Stroke::new(1.0, pal().line))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&dev.name)
                                                .size(11.5)
                                                .strong()
                                                .color(pal().text),
                                        );
                                        ui.label(
                                            RichText::new(&dev.address)
                                                .monospace()
                                                .size(10.5)
                                                .color(pal().dim2),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if dev.connected {
                                                ui.label(
                                                    RichText::new("LINKED")
                                                        .size(10.0)
                                                        .strong()
                                                        .color(GREEN),
                                                );
                                            }
                                        });
                                    });
                                });
                            ui.add_space(4.0);
                        }
                    }

                    if !pan_addrs.is_empty() {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("BLUETOOTH TETHERING (PAN) NETWORK")
                                .size(10.5)
                                .strong()
                                .color(pal().amber),
                        );
                        ui.add_space(4.0);
                        for addr in pan_addrs {
                            ui.label(
                                RichText::new(format!("{}  ({})", addr.url, addr.name))
                                    .monospace()
                                    .size(11.0)
                                    .color(pal().text),
                            );
                        }
                    }
                });

            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Close")).clicked() {
                        close = true;
                    }
                });
            });
        });

        if rescan {
            if let Some(bt) = &self.bt {
                bt.rescan();
            }
            self.net.fetch_addresses();
        }
        if close || modal.should_close() {
            self.bt_open = false;
        }
    }

    fn usb_modal(&mut self, ctx: &egui::Context) {
        if !self.usb_open {
            return;
        }
        let port = self.info.as_ref().map(|i| i.port).unwrap_or(4400);
        let snap = self.usb_snapshot.clone();
        let midi_summary = self.midi_summary.clone();
        let addrs = self.addresses.clone();
        let tether_addrs: Vec<&AddressInfo> = addrs.iter().filter(|a| a.kind == "usb_tether").collect();
        let busy = self.usb_busy;
        let mut refresh = false;
        let mut connect_serial: Option<String> = None;
        let mut disconnect_serial: Option<String> = None;
        let mut install_serial: Option<String> = None;
        let mut copy_url: Option<String> = None;
        let mut close = false;

        let (modal_w, modal_h) = modal_bounds(ctx, 540.0);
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
                                    .color(pal().text),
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
                        "Works either with USB Tethering / USB MIDI (no Developer Options required) or ADB Reverse Tunnel.",
                    )
                    .size(11.5)
                    .color(pal().dim),
                )
                .wrap(),
            );
            ui.add_space(10.0);

            ScrollArea::vertical()
                .id_salt("usb_modal_body")
                .max_height((modal_h - 140.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(Label::new(
                        RichText::new("Option 1: USB Tethering & USB MIDI (No Developer Options)")
                            .size(11.5)
                            .strong()
                            .color(pal().amber),
                    ));
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(
                            1.0,
                            if !tether_addrs.is_empty() { GREEN } else { pal().line },
                        ))
                        .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if !tether_addrs.is_empty() {
                                for addr in &tether_addrs {
                                    ui.horizontal(|ui| {
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui.add(small_button("Copy WebUI")).clicked() {
                                                copy_url = Some(format!("{}/mixer", addr.url));
                                            }
                                            ui.label(
                                                RichText::new("USB TETHER ACTIVE")
                                                    .size(10.0)
                                                    .strong()
                                                    .color(GREEN),
                                            );
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(format!("{}  ({})", addr.url, addr.name))
                                                            .monospace()
                                                            .size(11.0)
                                                            .color(pal().text),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                        });
                                    });
                                }
                                ui.add_space(4.0);
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            "In the Android app tap \"Find on Wi-Fi\", or open the WebUI URL in any phone browser.",
                                        )
                                        .size(10.5)
                                        .color(pal().dim),
                                    )
                                    .wrap(),
                                );
                            } else {
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            "No USB Tethering adapter detected yet. Plug in your cable, then enable Settings -> Hotspot & tethering -> USB tethering on your phone.",
                                        )
                                        .size(11.0)
                                        .color(pal().dim),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);
                            let midi_col = if midi_summary.active_device.is_some() {
                                GREEN
                            } else {
                                pal().dim2
                            };
                            let midi_title = midi_summary
                                .active_device
                                .as_deref()
                                .unwrap_or("No USB MIDI port active");
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(small_button("MIDI Learn...")).clicked() {
                                        self.usb_open = false;
                                        self.midi_modal_open = true;
                                    }
                                    if ui.add(small_button("Phone MIDI Guide")).clicked() {
                                        self.usb_open = false;
                                        self.midi_guide_open = true;
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(
                                            Label::new(
                                                RichText::new(format!(
                                                    "USB MIDI Bridge: {}  (Rx {}, Tx {})",
                                                    midi_title, midi_summary.rx_count, midi_summary.tx_count
                                                ))
                                                .size(11.0)
                                                .strong()
                                                .color(midi_col),
                                            )
                                            .wrap(),
                                        );
                                    });
                                });
                            });
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "Supports MIDI controllers & Android USB MIDI apps (CC 7 Master, CC 16-23 Live Faders, Notes 0-63 Pads, 126 Next Scene, 127 Panic) + Soundy SysEx.",
                                    )
                                    .size(10.0)
                                    .color(pal().dim2),
                                )
                                .wrap(),
                            );
                        });

                    ui.add_space(10.0);
                    ui.add(Label::new(
                        RichText::new("Option 2: ADB USB Tunnel (Developer Options -> USB Debugging)")
                            .size(11.5)
                            .strong()
                            .color(pal().dim),
                    ));
                    ui.add_space(4.0);

                    if let Some(err) = &snap.error {
                        ui.add(Label::new(RichText::new(err).size(11.5).color(RED_SOFT)).wrap());
                        ui.add_space(8.0);
                    }

                    if snap.adb_path.is_none() {
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(
                                    Label::new(
                                        RichText::new("ADB (adb.exe) was not found automatically.")
                                            .size(12.0)
                                            .strong()
                                            .color(pal().amber),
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
                                        .color(pal().dim),
                                    )
                                    .wrap(),
                                );
                            });
                    } else if snap.devices.is_empty() {
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(Label::new(
                                    RichText::new("No USB Android devices detected yet.")
                                        .size(12.0)
                                        .color(pal().text),
                                ));
                                ui.add(
                                    Label::new(
                                        RichText::new(
                                            "Plug in the phone via USB, enable Developer Options -> USB Debugging, and click Refresh.",
                                        )
                                        .size(11.0)
                                        .color(pal().dim),
                                    )
                                    .wrap(),
                                );
                            });
                    } else {
                        for dev in &snap.devices {
                            Frame::new()
                                .fill(pal().panel2)
                                .stroke(Stroke::new(
                                    1.0,
                                    if dev.reversed { GREEN } else { pal().line },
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
                                                (dev.state.as_str(), pal().amber)
                                            } else if dev.reversed {
                                                ("USB TUNNEL ACTIVE", GREEN)
                                            } else {
                                                ("READY", pal().dim)
                                            };
                                            ui.add(Label::new(RichText::new(tag).size(10.0).strong().color(col)));
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(label).size(12.5).strong().color(pal().text),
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
                                                    .color(pal().amber),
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
                                .color(pal().dim),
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
                                                    .color(pal().text),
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
                                    .color(pal().dim2),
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
            if let Some(midi) = &self.midi {
                midi.scan();
            }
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
        let mut open_access_clicked = false;
        let mut close = false;

        let (modal_w, modal_h) = modal_bounds(ctx, 500.0);
        let modal = egui::Modal::new(egui::Id::unique("pairing")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.add(Label::new(
                RichText::new("Connect a phone (WebUI or App)")
                    .size(16.0)
                    .strong()
                    .color(pal().text),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "Scan the Mixer WebUI QR to control Soundy in any phone browser (iOS/Android, no install needed), or connect using the native Android app over Wi-Fi or USB.",
                    )
                    .size(11.5)
                    .color(pal().dim),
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
                                    RichText::new("Browser WebUI (/mixer)").size(10.5).strong().color(pal().amber),
                                ));
                            });
                            if let Some(app_url) = &pairing.app_url {
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    draw_qr(ui, app_url, 172.0);
                                    ui.add_space(3.0);
                                    ui.add(Label::new(
                                        RichText::new("Android app (.apk)").size(10.5).color(pal().dim),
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
                                    .color(pal().text),
                            )
                            .wrap(),
                        );
                        ui.add(
                            Label::new(
                                RichText::new(format!("Server: {server_url}"))
                                    .monospace()
                                    .size(10.5)
                                    .color(pal().dim),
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
                            .color(pal().dim),
                        ));
                        let pin_status = if self.prefs.pairing_pin.trim().is_empty() {
                            "PIN: None (open)"
                        } else {
                            "PIN: Required (embedded in QR)"
                        };
                        let perm_label = match self.prefs.mixer_permission {
                            MixerPermission::Full => "Full Control",
                            MixerPermission::MixerOnly => "Mixer Only",
                            MixerPermission::ReadOnly => "Read-Only",
                        };
                        ui.add(Label::new(
                            RichText::new(format!("Security: {pin_status}  â€¢  Role: {perm_label}"))
                                .size(10.5)
                                .color(pal().amber),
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
                    if ui.add(small_button("PIN & Permissions...")).clicked() {
                        open_access_clicked = true;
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
                    RichText::new("Loading pairing code...").size(12.0).color(pal().dim),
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
        if open_access_clicked {
            self.pair_open = false;
            self.open_access_modal();
            return;
        }
        if close || modal.should_close() {
            self.pair_open = false;
        }
    }

    fn access_control_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.access_modal.take() else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let (modal_w, _) = modal_bounds(ctx, 430.0);
        let modal = egui::Modal::new(egui::Id::unique("access_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.add(Label::new(
                RichText::new("Phone Access & Pairing PIN")
                    .size(16.0)
                    .strong()
                    .color(pal().text),
            ));
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "Optionally protect WebUI/phone connections with a PIN (automatically included in pairing QR codes) and restrict what connected phones can do.",
                    )
                    .size(11.5)
                    .color(pal().dim),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.add(Label::new(
                RichText::new("Pairing PIN (leave empty to allow open LAN/USB pairing)")
                    .size(10.5)
                    .color(pal().dim),
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 148.0).max(110.0);
                ui.add(
                    TextEdit::singleline(&mut state.pin_input)
                        .hint_text("e.g. 4829")
                        .char_limit(24)
                        .desired_width(w),
                );
                if ui.add(small_button("Generate 4-digit")).clicked() {
                    let num = (now_ms() % 9000) + 1000;
                    state.pin_input = num.to_string();
                }
                if ui.add(small_button("Clear")).clicked() {
                    state.pin_input.clear();
                }
            });
            ui.add_space(10.0);
            ui.add(Label::new(
                RichText::new("Remote mixer permissions").size(10.5).color(pal().dim),
            ));
            ui.add_space(4.0);
            ui.selectable_value(
                &mut state.permission,
                MixerPermission::Full,
                "Full Control (mix volume, seek, switch scenes & launch pads)",
            );
            ui.selectable_value(
                &mut state.permission,
                MixerPermission::MixerOnly,
                "Mixer Only (adjust faders, mute, stop/seek â€” cannot trigger pads or scenes)",
            );
            ui.selectable_value(
                &mut state.permission,
                MixerPermission::ReadOnly,
                "Read-Only Monitor (live status & meters only)",
            );
            ui.add_space(10.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Apply")).clicked() {
                        apply = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });

        if apply {
            let trimmed = state.pin_input.trim().to_string();
            let pin_opt = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.clone())
            };
            self.prefs.pairing_pin = trimmed;
            self.prefs.mixer_permission = state.permission;
            if self.persist_prefs {
                self.prefs.save();
            }
            self.net.set_access(pin_opt, state.permission);
            return;
        }
        if cancel || modal.should_close() {
            return;
        }
        self.access_modal = Some(state);
    }

    fn update_modal(&mut self, ctx: &egui::Context) {
        if !self.update_open {
            return;
        }
        let checking = self.update_checking;
        let downloading = self.update_downloading;
        let check = self.update_info.clone();
        let error = self.update_error.clone();
        let progress = self.update_progress.clone();
        let mut recheck = false;
        let mut start_install: Option<(String, Option<String>)> = None;
        let mut open_web: Option<String> = None;
        let mut close = false;

        let (modal_w, modal_h) = modal_bounds(ctx, 480.0);
        let modal = egui::Modal::new(egui::Id::unique("update_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !checking && !downloading,
                            small_button(if checking { "Checking..." } else { "Check again" }),
                        )
                        .clicked()
                    {
                        recheck = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(
                            RichText::new("Soundy Updates")
                                .size(16.0)
                                .strong()
                                .color(pal().text),
                        ));
                    });
                });
            });
            ui.add_space(6.0);
            ui.add(Label::new(
                RichText::new(format!("Installed version: v{}", env!("CARGO_PKG_VERSION")))
                    .size(11.5)
                    .color(pal().dim),
            ));
            ui.add_space(8.0);

            if let Some(err) = &error {
                ui.add(Label::new(RichText::new(err).size(11.5).color(RED_SOFT)).wrap());
                ui.add_space(8.0);
            }

            if downloading {
                let (stage, downloaded, total) = progress.clone().unwrap_or_else(|| {
                    ("Downloading update...".to_string(), 0, 0)
                });
                let frac = if total > 0 {
                    (downloaded as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ui.add(Label::new(RichText::new(stage).size(12.0).color(pal().amber)));
                ui.add_space(6.0);
                let label = if total > 0 {
                    format!(
                        "{:.1} / {:.1} MB ({:.0}%)",
                        downloaded as f64 / (1024.0 * 1024.0),
                        total as f64 / (1024.0 * 1024.0),
                        frac * 100.0
                    )
                } else {
                    format!("{:.1} MB downloaded", downloaded as f64 / (1024.0 * 1024.0))
                };
                ui.add(egui::ProgressBar::new(frac).text(label));
                ui.add_space(10.0);
            } else if checking && check.is_none() {
                ui.add(Label::new(
                    RichText::new("Checking GitHub Releases for the latest version...")
                        .size(12.0)
                        .color(pal().dim),
                ));
                ui.add_space(10.0);
            } else if let Some(info) = &check {
                if info.update_available {
                    ui.add(Label::new(
                        RichText::new(format!("New version available: v{}", info.latest_version))
                            .size(13.5)
                            .strong()
                            .color(GREEN),
                    ));
                } else {
                    ui.add(Label::new(
                        RichText::new(format!(
                            "You're up to date (latest: v{}).",
                            info.latest_version
                        ))
                        .size(12.5)
                        .color(GREEN),
                    ));
                }
                if !info.notes.trim().is_empty() {
                    ui.add_space(6.0);
                    ScrollArea::vertical()
                        .id_salt("update_notes")
                        .max_height((modal_h - 210.0).clamp(80.0, 220.0))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(Label::new(RichText::new(info.notes.trim()).size(11.0).color(pal().dim)).wrap());
                        });
                }
                if info.android_url.is_some() && info.update_available {
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut self.update_sync_apk,
                        "Also cache latest soundy-mixer.apk for LAN/USB devices",
                    );
                }
                ui.add_space(10.0);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if let Some(desktop_url) = &info.desktop_url {
                        let btn_text = if info.update_available {
                            format!("Install v{} & Restart", info.latest_version)
                        } else {
                            format!("Reinstall v{}", info.latest_version)
                        };
                        if ui.add(primary_button(&btn_text)).clicked() {
                            start_install = Some((
                                desktop_url.clone(),
                                if self.update_sync_apk {
                                    info.android_url.clone()
                                } else {
                                    None
                                },
                            ));
                        }
                    }
                    if ui.add(small_button("Release page")).clicked() {
                        open_web = Some(info.html_url.clone());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(small_button("Close")).clicked() {
                            close = true;
                        }
                    });
                });
            } else {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(small_button("Close")).clicked() {
                        close = true;
                    }
                });
            }
        });

        if recheck {
            self.update_checking = true;
            self.update_error = None;
            self.net.check_update();
        }
        if let Some((desktop_url, android_url)) = start_install {
            self.update_downloading = true;
            self.update_error = None;
            self.update_progress = Some(("Starting download...".into(), 0, 0));
            self.net.install_update(desktop_url, android_url);
        }
        if let Some(url) = open_web {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if close || (!downloading && modal.should_close()) {
            self.update_open = false;
        }
    }

    fn audio_settings_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.audio_settings.take() else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let mut refresh = false;
        let mut stop_cue = false;
        let mut test_main = false;
        let mut test_cue = false;
        let main_rate = self.engine.telemetry.main_sample_rate;
        let main_ch = self.engine.telemetry.main_channels;
        let cue_rate = self.engine.telemetry.cue_sample_rate;
        let cue_ch = self.engine.telemetry.cue_channels;
        let (modal_w, modal_h) = modal_bounds(ctx, 500.0);
        let modal = egui::Modal::new(egui::Id::unique("audio_settings")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Refresh devices")).clicked() {
                        refresh = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(
                            RichText::new("Audio routing & fades")
                                .size(16.0)
                                .strong()
                                .color(pal().text),
                        ));
                    });
                });
            });
            ui.add_space(6.0);
            ScrollArea::vertical()
                .id_salt("audio_settings_scroll")
                .max_height((modal_h - 90.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(Label::new(
                            RichText::new("Main Show Output").size(11.0).strong().color(pal().dim),
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(small_button("Test Main")).clicked() {
                                test_main = true;
                            }
                            if main_rate > 0 {
                                ui.add(Label::new(
                                    RichText::new(format!("{main_rate} Hz Â· {main_ch} ch"))
                                        .size(10.0)
                                        .color(pal().dim2),
                                ));
                            }
                        });
                    });
                    let main_label = state
                        .main_device
                        .as_deref()
                        .unwrap_or("System Default Output");
                    egui::ComboBox::from_id_salt("main_output_combo")
                        .selected_text(main_label)
                        .width(ui.available_width().max(180.0))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut state.main_device, None, "System Default Output");
                            for dev in &state.devices {
                                ui.selectable_value(&mut state.main_device, Some(dev.clone()), dev);
                            }
                        });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add(Label::new(
                            RichText::new("Headphone Preview Cue (PFL)").size(11.0).strong().color(pal().dim),
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(small_button("Test PFL")).clicked() {
                                test_cue = true;
                            }
                            if cue_rate > 0 {
                                ui.add(Label::new(
                                    RichText::new(format!("{cue_rate} Hz Â· {cue_ch} ch"))
                                        .size(10.0)
                                        .color(pal().dim2),
                                ));
                            }
                        });
                    });
                    let cue_label = state
                        .cue_device
                        .as_deref()
                        .unwrap_or("Disabled (none)");
                    egui::ComboBox::from_id_salt("cue_output_combo")
                        .selected_text(cue_label)
                        .width(ui.available_width().max(180.0))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut state.cue_device, None, "Disabled (none)");
                            for dev in &state.devices {
                                ui.selectable_value(&mut state.cue_device, Some(dev.clone()), dev);
                            }
                        });
                    ui.add_space(4.0);
                    ui.add(
                        Label::new(
                            RichText::new("Right-click any pad -> Preview in headphones (PFL) to audition sounds privately without affecting the live mix.")
                                .size(11.0)
                                .color(pal().dim2),
                        )
                        .wrap(),
                    );
                    if ui.add(small_button("Stop active headphone cue")).clicked() {
                        stop_cue = true;
                    }
                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.add(Label::new(
                        RichText::new("Global Fade Durations").size(11.0).strong().color(pal().dim),
                    ));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add(Label::new(RichText::new("Stop All fade").size(11.0).color(pal().dim)));
                        ui.add(
                            Slider::new(&mut state.stop_all_fade, 0.0..=5.0)
                                .suffix("s")
                                .fixed_decimals(2),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.add(Label::new(RichText::new("Panic (Esc) fade").size(11.0).color(pal().dim)));
                        ui.add(
                            Slider::new(&mut state.panic_fade, 0.0..=8.0)
                                .suffix("s")
                                .fixed_decimals(2),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.add(Label::new(RichText::new("Crossfade duration").size(11.0).color(pal().dim)));
                        ui.add(
                            Slider::new(&mut state.crossfade_secs, 0.1..=10.0)
                                .suffix("s")
                                .fixed_decimals(2),
                        );
                    });
                });
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Apply & Save")).clicked() {
                        apply = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });

        if refresh {
            state.devices = list_output_devices();
        }
        if stop_cue {
            self.engine.stop_all_cues();
            self.show_toast("Headphone cue stopped", false);
        }
        if test_main || test_cue {
            let devices_changed = state.main_device != self.engine.main_device().map(str::to_string)
                || state.cue_device != self.engine.cue_device().map(str::to_string);
            if devices_changed {
                self.engine
                    .set_output_devices(state.main_device.clone(), state.cue_device.clone());
            }
            if test_main {
                if self.engine.play_test_chime(false) {
                    self.show_toast("Played test chime on Main Out", false);
                } else {
                    self.show_toast("Main audio device unavailable", true);
                }
            } else if self.engine.play_test_chime(true) {
                self.show_toast("Played test chime on PFL Headphone Out", false);
            } else {
                self.show_toast("Select a Headphone Cue (PFL) device first", true);
            }
        }
        if apply {
            let devices_changed = state.main_device != self.engine.main_device().map(str::to_string)
                || state.cue_device != self.engine.cue_device().map(str::to_string);
            self.prefs.main_device = state.main_device.clone();
            self.prefs.cue_device = state.cue_device.clone();
            self.prefs.stop_all_fade = state.stop_all_fade.clamp(0.0, 10.0);
            self.prefs.panic_fade = state.panic_fade.clamp(0.0, 10.0);
            self.prefs.crossfade_secs = state.crossfade_secs.clamp(0.1, 10.0);
            if self.persist_prefs {
                self.prefs.save();
            }
            self.prefs_dirty = false;
            if devices_changed {
                self.engine
                    .set_output_devices(state.main_device, state.cue_device);
            }
            self.show_toast("Saved audio routing & fades", false);
            return;
        }
        if cancel || modal.should_close() {
            let restore_needed = self.prefs.main_device != self.engine.main_device().map(str::to_string)
                || self.prefs.cue_device != self.engine.cue_device().map(str::to_string);
            if restore_needed {
                self.engine
                    .set_output_devices(self.prefs.main_device.clone(), self.prefs.cue_device.clone());
            }
            return;
        }
        self.audio_settings = Some(state);
    }

    fn diagnostics_modal(&mut self, ctx: &egui::Context) {
        if !self.diagnostics_open {
            return;
        }
        let mut close = false;
        let mut rescan = false;
        let mut clean_refs = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 560.0);
        let telem = self.engine.telemetry.clone();
        let issues = self.integrity_issues.clone();
        let main_dev = self
            .engine
            .main_device()
            .unwrap_or("System Default")
            .to_string();
        let cue_dev = self.engine.cue_device().unwrap_or("Disabled").to_string();
        let mixer_clients = self.mixers;
        let midi_status = self
            .midi_summary
            .active_device
            .as_deref()
            .unwrap_or("None")
            .to_string();

        let modal = egui::Modal::new(egui::Id::unique("diagnostics_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Re-scan Integrity")).clicked() {
                        rescan = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(
                            RichText::new("Audio Diagnostics & Library Integrity")
                                .size(15.5)
                                .strong()
                                .color(pal().text),
                        ));
                    });
                });
            });
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_salt("diagnostics_scroll")
                .max_height((modal_h - 86.0).max(180.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(1.0, pal().line))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.add(Label::new(
                                RichText::new("LIVE ENGINE HEALTH").size(10.5).strong().color(pal().dim),
                            ));
                            ui.add_space(4.0);
                            Grid::new("diag_grid")
                                .num_columns(2)
                                .spacing([16.0, 4.0])
                                .show(ui, |ui| {
                                    ui.label(RichText::new("Main Output:").size(11.0).color(pal().dim));
                                    ui.label(
                                        RichText::new(format!(
                                            "{main_dev} ({} Hz, {} ch)",
                                            telem.main_sample_rate, telem.main_channels
                                        ))
                                        .size(11.0)
                                        .color(pal().text),
                                    );
                                    ui.end_row();
                                    ui.label(RichText::new("PFL Cue Out:").size(11.0).color(pal().dim));
                                    ui.label(
                                        RichText::new(if telem.cue_sample_rate > 0 {
                                            format!(
                                                "{cue_dev} ({} Hz, {} ch)",
                                                telem.cue_sample_rate, telem.cue_channels
                                            )
                                        } else {
                                            cue_dev
                                        })
                                        .size(11.0)
                                        .color(pal().text),
                                    );
                                    ui.end_row();
                                    ui.label(RichText::new("Voices / Clips:").size(11.0).color(pal().dim));
                                    ui.label(
                                        RichText::new(format!(
                                            "{} active, {} fading  |  {} clip event(s)",
                                            telem.active_voices, telem.dying_voices, telem.clip_count
                                        ))
                                        .size(11.0)
                                        .color(if telem.clip_count > 0 { pal().amber } else { pal().text }),
                                    );
                                    ui.end_row();
                                    ui.label(RichText::new("Mix Tick Latency:").size(11.0).color(pal().dim));
                                    ui.label(
                                        RichText::new(format!(
                                            "{:.2} ms avg  |  {:.2} ms peak",
                                            telem.tick_ms_avg, telem.tick_ms_max
                                        ))
                                        .size(11.0)
                                        .color(pal().text),
                                    );
                                    ui.end_row();
                                    ui.label(RichText::new("Connections:").size(11.0).color(pal().dim));
                                    ui.label(
                                        RichText::new(format!(
                                            "{mixer_clients} remote mixer(s)  |  MIDI: {midi_status}"
                                        ))
                                        .size(11.0)
                                        .color(pal().text),
                                    );
                                    ui.end_row();
                                });
                        });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add(Label::new(
                            RichText::new(format!("LIBRARY INTEGRITY ({})", issues.len()))
                                .size(10.5)
                                .strong()
                                .color(pal().dim),
                        ));
                        if issues.iter().any(|i| i.fix_clean_scene_refs) {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_primary_button("Clean missing refs")).clicked() {
                                    clean_refs = true;
                                }
                            });
                        }
                    });
                    ui.add_space(4.0);
                    if issues.is_empty() {
                        ui.label(
                            RichText::new("No broken files, missing scene links, clipping tracks, or hotkey conflicts found.")
                                .size(11.0)
                                .color(GREEN),
                        );
                    } else {
                        for issue in &issues {
                            Frame::new()
                                .fill(pal().panel2)
                                .stroke(Stroke::new(1.0, pal().line))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    let sev_col = match issue.severity {
                                        "ERR" => RED_SOFT,
                                        "HOT" => pal().amber,
                                        _ => pal().amber_hover,
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("[{}]", issue.severity))
                                                .size(10.5)
                                                .strong()
                                                .color(sev_col),
                                        );
                                        ui.label(
                                            RichText::new(&issue.title).size(11.0).strong().color(pal().text),
                                        );
                                    });
                                    ui.add(
                                        Label::new(RichText::new(&issue.detail).size(10.5).color(pal().dim))
                                            .wrap(),
                                    );
                                });
                            ui.add_space(4.0);
                        }
                    }

                    ui.add_space(10.0);
                    ui.add(Label::new(
                        RichText::new("RECENT EVENT LOG").size(10.5).strong().color(pal().dim),
                    ));
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(pal().input_bg)
                        .stroke(Stroke::new(1.0, pal().line))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if self.logs.is_empty() {
                                ui.label(RichText::new("No events recorded yet.").size(10.5).color(pal().dim2));
                            } else {
                                for line in self.logs.iter().rev().take(40) {
                                    ui.add(Label::new(RichText::new(line).size(10.5).color(pal().dim)).wrap());
                                }
                            }
                        });
                });

            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Close")).clicked() {
                        close = true;
                    }
                });
            });
        });

        if rescan {
            self.integrity_issues = self.scan_library_integrity();
        }
        if clean_refs {
            self.clean_missing_scene_refs();
        }
        if close || modal.should_close() {
            self.diagnostics_open = false;
        }
    }

    fn script_pdf_panel(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let full = ui.available_size();
        let inner = Vec2::new((full.x - 20.0).max(260.0), (full.y - 20.0).max(160.0));
        Frame::new()
            .fill(pal().panel)
            .stroke(Stroke::new(1.0, pal().line))
            .corner_radius(CornerRadius::same(theme::RADIUS_PANEL))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);

                ui.horizontal(|ui| {
                    ui.add(Label::new(
                        RichText::new("SHOW SCRIPT & PDF").size(10.5).strong().color(pal().dim),
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(small_button("Close")).clicked() {
                            self.script_open = false;
                        }
                        if ui
                            .selectable_label(self.script_mode == ScriptPaneMode::PdfOnly, "PDF")
                            .clicked()
                        {
                            self.script_mode = ScriptPaneMode::PdfOnly;
                        }
                        if ui
                            .selectable_label(self.script_mode == ScriptPaneMode::CuesOnly, "Cues")
                            .clicked()
                        {
                            self.script_mode = ScriptPaneMode::CuesOnly;
                        }
                        if ui
                            .selectable_label(self.script_mode == ScriptPaneMode::Split, "Split")
                            .clicked()
                        {
                            self.script_mode = ScriptPaneMode::Split;
                        }
                    });
                });
                ui.add_space(6.0);

                let show_cues = matches!(self.script_mode, ScriptPaneMode::Split | ScriptPaneMode::CuesOnly);
                let show_pdf = matches!(self.script_mode, ScriptPaneMode::Split | ScriptPaneMode::PdfOnly);
                let total_h = ui.available_height().max(120.0);
                let cues_h = if show_pdf && show_cues {
                    (total_h * 0.44).max(140.0)
                } else {
                    total_h
                };

                if show_cues {
                    let mut go_idx: Option<usize> = None;
                    let mut edit_idx: Option<usize> = None;
                    let mut del_idx: Option<usize> = None;
                    let mut move_cue: Option<(usize, i32)> = None;
                    let active_cue = self.cue_index;

                    ui.horizontal(|ui| {
                        let next_lbl = active_cue
                            .and_then(|i| self.cues.get(i))
                            .or_else(|| self.cues.first())
                            .map(|c| format!("GO: {}", shorten(&c.title, 18)))
                            .unwrap_or_else(|| "GO CUE".to_string());
                        if ui
                            .add_enabled(!self.cues.is_empty(), small_primary_button(&next_lbl))
                            .clicked()
                        {
                            go_idx = Some(active_cue.unwrap_or(0).min(self.cues.len().saturating_sub(1)));
                        }
                        if ui
                            .add_enabled(!self.prefs.live_lock, small_button("+ Cue"))
                            .clicked()
                        {
                            self.open_cue_editor(None);
                        }
                    });
                    ui.add_space(4.0);
                    let list_h = (cues_h - 36.0).max(80.0);
                    ScrollArea::vertical()
                        .id_salt("script_cues_scroll")
                        .max_height(list_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.cues.is_empty() {
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new("No script cues yet. Click + Cue to build your numbered run-of-show cue list.")
                                        .size(11.0)
                                        .color(pal().dim2),
                                );
                            }
                            let total_cues = self.cues.len();
                            for (i, cue) in self.cues.iter().enumerate() {
                                let is_cur = active_cue == Some(i);
                                Frame::new()
                                    .fill(if is_cur { pal().amber_row_bg } else { pal().panel2 })
                                    .stroke(Stroke::new(1.0, if is_cur { pal().amber_row_border } else { pal().line }))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&cue.cue_number)
                                                    .size(10.5)
                                                    .strong()
                                                    .color(pal().amber),
                                            );
                                            ui.add(
                                                Label::new(
                                                    RichText::new(&cue.title)
                                                        .size(11.5)
                                                        .strong()
                                                        .color(pal().text),
                                                )
                                                .truncate(),
                                            );
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if ui.add(small_button("Go")).clicked() {
                                                    go_idx = Some(i);
                                                }
                                                if !self.prefs.live_lock {
                                                    if ui.add(small_button("Del")).clicked() {
                                                        del_idx = Some(i);
                                                    }
                                                    if ui.add(small_button("Edit")).clicked() {
                                                        edit_idx = Some(i);
                                                    }
                                                    if i + 1 < total_cues && ui.add(small_button("v")).clicked() {
                                                        move_cue = Some((i, 1));
                                                    }
                                                    if i > 0 && ui.add(small_button("^")).clicked() {
                                                        move_cue = Some((i, -1));
                                                    }
                                                }
                                            });
                                        });
                                        if !cue.note.is_empty() || cue.pdf_page.is_some() || cue.crossfade {
                                            ui.horizontal_wrapped(|ui| {
                                                if cue.crossfade {
                                                    ui.label(RichText::new("X-FADE").size(9.5).strong().color(pal().amber));
                                                }
                                                if let Some(p) = cue.pdf_page {
                                                    ui.label(RichText::new(format!("PDF p.{p}")).size(9.5).color(GREEN));
                                                }
                                                if !cue.note.is_empty() {
                                                    ui.label(RichText::new(&cue.note).size(10.5).color(pal().dim));
                                                }
                                            });
                                        }
                                    });
                                ui.add_space(4.0);
                            }
                        });

                    if let Some(idx) = go_idx {
                        self.go_script_cue(ctx, idx);
                    }
                    if let Some(idx) = edit_idx {
                        self.open_cue_editor(Some(idx));
                    }
                    if let Some(idx) = del_idx {
                        if !self.deny_if_locked() && idx < self.cues.len() {
                            self.cues.remove(idx);
                            if let Some(ci) = self.cue_index {
                                if self.cues.is_empty() {
                                    self.cue_index = None;
                                } else if idx < ci {
                                    self.cue_index = Some(ci - 1);
                                } else if ci >= self.cues.len() {
                                    self.cue_index = Some(self.cues.len() - 1);
                                }
                            }
                            let next = self.cues.clone();
                            self.net.put_cues(next);
                        }
                    }
                    if let Some((idx, delta)) = move_cue {
                        let target = idx as i32 + delta;
                        if !self.deny_if_locked() && target >= 0 && (target as usize) < self.cues.len() {
                            let target_u = target as usize;
                            self.cues.swap(idx, target_u);
                            if let Some(ci) = self.cue_index {
                                if ci == idx {
                                    self.cue_index = Some(target_u);
                                } else if ci == target_u {
                                    self.cue_index = Some(idx);
                                }
                            }
                            let next = self.cues.clone();
                            self.net.put_cues(next);
                        }
                    }
                    if show_pdf {
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                    }
                }

                if show_pdf {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(small_primary_button("Load .pdf")).clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Script PDF", &["pdf"])
                                .pick_file()
                            {
                                self.prefs.script_pdf_path = Some(path.to_string_lossy().to_string());
                                if self.persist_prefs {
                                    self.prefs.save();
                                }
                                self.pdf.open_file(path, ctx);
                                self.pdf_page_input = "1".to_string();
                            }
                        }
                        if self.pdf.path.is_some() {
                            if ui.add_enabled(self.pdf.page > 1, small_button("<")).clicked() {
                                let p = self.pdf.page.saturating_sub(1);
                                self.pdf.goto_page(p, ctx);
                                self.pdf_page_input = p.to_string();
                            }
                            let page_edit = ui.add(
                                TextEdit::singleline(&mut self.pdf_page_input).desired_width(34.0),
                            );
                            if page_edit.lost_focus() {
                                if let Ok(p) = self.pdf_page_input.trim().parse::<u32>() {
                                    self.pdf.goto_page(p, ctx);
                                    self.pdf_page_input = self.pdf.page.to_string();
                                }
                            }
                            ui.label(
                                RichText::new(format!("/ {}", self.pdf.total_pages.max(1)))
                                    .size(10.5)
                                    .color(pal().dim),
                            );
                            if ui
                                .add_enabled(
                                    self.pdf.total_pages == 0 || self.pdf.page < self.pdf.total_pages,
                                    small_button(">"),
                                )
                                .clicked()
                            {
                                let p = self.pdf.page + 1;
                                self.pdf.goto_page(p, ctx);
                                self.pdf_page_input = p.to_string();
                            }
                            if ui.add(small_button("-")).clicked() {
                                self.pdf.set_zoom(self.pdf.zoom_pct.saturating_sub(15), ctx);
                            }
                            ui.label(RichText::new(format!("{}%", self.pdf.zoom_pct)).size(10.0).color(pal().dim2));
                            if ui.add(small_button("+")).clicked() {
                                self.pdf.set_zoom(self.pdf.zoom_pct.saturating_add(15), ctx);
                            }
                        }
                    });
                    ui.add_space(6.0);
                    let pdf_h = ui.available_height().max(100.0);
                    ScrollArea::both()
                        .id_salt("pdf_viewer_scroll")
                        .max_height(pdf_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if let Some(err) = &self.pdf.error {
                                ui.label(RichText::new(err).size(11.0).color(RED_SOFT));
                            } else if self.pdf.loading && self.pdf.texture.is_none() {
                                ui.label(RichText::new("Rendering PDF page...").size(11.0).color(pal().amber));
                            } else if let Some(tex) = &self.pdf.texture {
                                let avail_w = (ui.available_width() - 6.0).max(160.0);
                                let tex_size = tex.resolution_vec2();
                                let aspect = if tex_size.x > 0.0 { tex_size.y / tex_size.x } else { 1.4 };
                                let draw_w = avail_w * (self.pdf.zoom_pct as f32 / 100.0);
                                let draw_size = Vec2::new(draw_w, draw_w * aspect);
                                ui.image(egui::load::SizedTexture::new(tex.id(), draw_size));
                            } else {
                                ui.add_space(16.0);
                                ui.label(
                                    RichText::new("Load a show script or cue sheet PDF to read alongside your pads.")
                                        .size(11.0)
                                        .color(pal().dim2),
                                );
                            }
                        });
                }
            });
    }

    fn cue_editor_modal(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.cue_editor.take() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 480.0);
        let modal = egui::Modal::new(egui::Id::unique("cue_editor")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.add(Label::new(
                RichText::new(if state.edit_index.is_some() { "Edit Script Cue" } else { "New Script Cue" })
                    .size(15.5)
                    .strong()
                    .color(pal().text),
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Cue #").size(11.0).color(pal().dim));
                ui.add(TextEdit::singleline(&mut state.cue_number).desired_width(64.0));
                ui.label(RichText::new("Title").size(11.0).color(pal().dim));
                let title_resp = ui.add(
                    TextEdit::singleline(&mut state.title)
                        .hint_text("e.g. Opening Blackout")
                        .desired_width((ui.available_width() - 8.0).max(120.0)),
                );
                if state.focus {
                    title_resp.request_focus();
                    state.focus = false;
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Script / Operator Note").size(11.0).color(pal().dim));
            ui.add(
                TextEdit::multiline(&mut state.note)
                    .desired_rows(2)
                    .desired_width(ui.available_width()),
            );
            ui.add_space(6.0);
            ui.label(RichText::new("Target Scene (optional)").size(11.0).color(pal().dim));
            let scene_lbl = state
                .scene_id
                .as_ref()
                .and_then(|sid| self.scenes.iter().find(|s| &s.id == sid).map(|s| s.name.as_str()))
                .unwrap_or("None (keep current)");
            egui::ComboBox::from_id_salt("cue_scene_pick")
                .selected_text(scene_lbl)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.scene_id, None, "None (keep current)");
                    for sc in &self.scenes {
                        ui.selectable_value(&mut state.scene_id, Some(sc.id.clone()), &sc.name);
                    }
                });
            ui.add_space(6.0);
            ui.label(RichText::new("Trigger Sound (optional)").size(11.0).color(pal().dim));
            let track_lbl = state
                .track_id
                .as_ref()
                .and_then(|tid| self.track_index.get(tid).map(|t| t.name.as_str()))
                .unwrap_or("None (scene switch only)");
            egui::ComboBox::from_id_salt("cue_track_pick")
                .selected_text(track_lbl)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.track_id, None, "None (scene switch only)");
                    for tr in &self.library {
                        ui.selectable_value(&mut state.track_id, Some(tr.id.clone()), &tr.name);
                    }
                });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.crossfade, "Crossfade active audio");
                ui.add_space(12.0);
                ui.label(RichText::new("Jump PDF to page:").size(11.0).color(pal().dim));
                ui.add(TextEdit::singleline(&mut state.pdf_page_str).desired_width(48.0));
            });
            ui.add_space(10.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Save Cue")).clicked() {
                        save = true;
                    }
                    if ui.add(small_button("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        });

        if save {
            let cue = ScriptCue {
                id: state.id,
                cue_number: state.cue_number,
                title: state.title,
                note: state.note,
                scene_id: state.scene_id,
                track_id: state.track_id,
                crossfade: state.crossfade,
                pdf_page: state.pdf_page_str.trim().parse::<u32>().ok().filter(|&p| p > 0),
            };
            if let Some(idx) = state.edit_index {
                if idx < self.cues.len() {
                    self.cues[idx] = cue;
                }
            } else {
                self.cues.push(cue);
            }
            let next = self.cues.clone();
            self.net.put_cues(next);
            return;
        }
        if cancel || modal.should_close() {
            return;
        }
        self.cue_editor = Some(state);
    }

    fn render_shortcuts_controls(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if let Some(slot_idx) = self.shortcut_listening {
            let captured = ctx.input(|input| {
                if input.key_pressed(egui::Key::Escape) {
                    return Some(None);
                }
                for ev in &input.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } = ev
                    {
                        if let Some(combo) = format_key_combo(*key, *modifiers) {
                            return Some(Some(combo));
                        }
                    }
                }
                None
            });
            if let Some(res) = captured {
                self.shortcut_listening = None;
                match res {
                    None => {
                        self.shortcut_escape_consumed = true;
                    }
                    Some(combo) => {
                        match slot_idx {
                            0 => self.prefs.shortcuts.next_scene = combo,
                            1 => self.prefs.shortcuts.prev_scene = combo,
                            2 => self.prefs.shortcuts.crossfade_next = combo,
                            3 => self.prefs.shortcuts.panic = combo,
                            4 => self.prefs.shortcuts.cue_go = combo,
                            5 => self.prefs.shortcuts.toggle_live_lock = combo,
                            6 => self.prefs.shortcuts.new_scene = combo,
                            7 => self.prefs.shortcuts.import_zip = combo,
                            8 => self.prefs.shortcuts.refresh_library = combo,
                            9 => self.prefs.shortcuts.hover_fade = combo,
                            10 => self.prefs.shortcuts.hover_crossfade = combo,
                            11 => self.prefs.shortcuts.hover_cut = combo,
                            12 => self.prefs.shortcuts.hover_stop_loop = combo,
                            _ => {}
                        }
                        if self.persist_prefs {
                            self.prefs.save();
                        }
                    }
                }
            }
        }

        let entries: [(&str, String); 13] = [
            ("Next Scene", self.prefs.shortcuts.next_scene.clone()),
            ("Previous Scene", self.prefs.shortcuts.prev_scene.clone()),
            ("Crossfade Next Scene", self.prefs.shortcuts.crossfade_next.clone()),
            ("Panic (Fade Out All)", self.prefs.shortcuts.panic.clone()),
            ("Go Next Script Cue (when open)", self.prefs.shortcuts.cue_go.clone()),
            ("Toggle Live Lock", self.prefs.shortcuts.toggle_live_lock.clone()),
            ("New Scene", self.prefs.shortcuts.new_scene.clone()),
            ("Import .zip", self.prefs.shortcuts.import_zip.clone()),
            ("Refresh Library", self.prefs.shortcuts.refresh_library.clone()),
            ("Hover Pad: Fade In / Out", self.prefs.shortcuts.hover_fade.clone()),
            ("Hover Pad: Crossfade Into", self.prefs.shortcuts.hover_crossfade.clone()),
            ("Hover Pad: Cut Into", self.prefs.shortcuts.hover_cut.clone()),
            ("Hover Pad: Stop / Loop", self.prefs.shortcuts.hover_stop_loop.clone()),
        ];
        ui.label(
            RichText::new(
                "Hover Pad keys trigger only while hovering a pad. Per-sound hotkeys trigger only when not hovering a pad.",
            )
            .size(10.5)
            .color(pal().dim),
        );
        ui.add_space(6.0);

        for (idx, (label, binding)) in entries.into_iter().enumerate() {
            let is_listening = self.shortcut_listening == Some(idx);
            Frame::new()
                .fill(pal().panel2)
                .stroke(Stroke::new(1.0, if is_listening { pal().amber } else { pal().line }))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).size(11.5).color(pal().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(small_button("Clear")).clicked() {
                                match idx {
                                    0 => self.prefs.shortcuts.next_scene.clear(),
                                    1 => self.prefs.shortcuts.prev_scene.clear(),
                                    2 => self.prefs.shortcuts.crossfade_next.clear(),
                                    3 => self.prefs.shortcuts.panic.clear(),
                                    4 => self.prefs.shortcuts.cue_go.clear(),
                                    5 => self.prefs.shortcuts.toggle_live_lock.clear(),
                                    6 => self.prefs.shortcuts.new_scene.clear(),
                                    7 => self.prefs.shortcuts.import_zip.clear(),
                                    8 => self.prefs.shortcuts.refresh_library.clear(),
                                    9 => self.prefs.shortcuts.hover_fade.clear(),
                                    10 => self.prefs.shortcuts.hover_crossfade.clear(),
                                    11 => self.prefs.shortcuts.hover_cut.clear(),
                                    12 => self.prefs.shortcuts.hover_stop_loop.clear(),
                                    _ => {}
                                }
                                self.shortcut_listening = None;
                                if self.persist_prefs {
                                    self.prefs.save();
                                }
                            }
                            let btn_lbl = if is_listening {
                                "Press keys...".to_string()
                            } else if binding.is_empty() {
                                "Unbound".to_string()
                            } else {
                                binding
                            };
                            if ui.add(small_button(&btn_lbl)).clicked() {
                                self.shortcut_listening = if is_listening { None } else { Some(idx) };
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
    }

    fn shortcuts_modal(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        let mut close = false;
        let mut reset_defaults = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 500.0);
        let modal = egui::Modal::new(egui::Id::unique("shortcuts_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.add(Label::new(
                    RichText::new("Keyboard Shortcuts").size(15.5).strong().color(pal().text),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Reset defaults")).clicked() {
                        reset_defaults = true;
                    }
                });
            });
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_salt("shortcuts_scroll")
                .max_height((modal_h - 90.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    self.render_shortcuts_controls(ui, ctx);
                });

            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Done")).clicked() {
                        close = true;
                    }
                });
            });
        });

        if reset_defaults {
            self.prefs.shortcuts = ShortcutMap::default();
            self.shortcut_listening = None;
            if self.persist_prefs {
                self.prefs.save();
            }
        }
        if close || (modal.should_close() && !self.shortcut_escape_consumed) {
            self.shortcuts_open = false;
            self.shortcut_listening = None;
        }
    }

    fn drain_midi(&mut self) {
        let mut packets = Vec::new();
        if let Some(rx) = &self.midi_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    MidiEvent::Status(summary) => self.midi_summary = summary,
                    MidiEvent::Packet(pkt) => packets.push(pkt),
                }
            }
        }
        for pkt in packets {
            match pkt {
                MidiPacket::Command(cmd) => self.handle_command(cmd),
                MidiPacket::ControlChange {
                    channel,
                    controller,
                    value,
                } => {
                    self.last_midi_seen = Some(format!("Ch {} CC {} = {}", channel + 1, controller, value));
                    if let Some(target) = self.midi_learn_target.take() {
                        self.save_midi_binding(channel, MidiSourceKind::Cc, controller, target);
                        continue;
                    }
                    if let Some(target) = self.lookup_midi_binding(channel, MidiSourceKind::Cc, controller) {
                        self.execute_midi_target(&target, value);
                        continue;
                    }
                    if controller == 7 {
                        self.set_master((value as f32 / 127.0).clamp(0.0, 1.0));
                    } else if (16..=23).contains(&controller) {
                        let slot = (controller - 16) as usize;
                        if let Some(iid) = self.engine.list().get(slot).map(|inst| inst.iid) {
                            let gain = (value as f32 / 127.0) * theme::TRACK_GAIN_MAX;
                            self.engine.set_gain(iid, gain);
                            self.request_state();
                        }
                    }
                }
                MidiPacket::NoteOn {
                    channel,
                    note,
                    velocity,
                } => {
                    self.last_midi_seen = Some(format!("Ch {} Note {} (vel {})", channel + 1, note, velocity));
                    if let Some(target) = self.midi_learn_target.take() {
                        self.save_midi_binding(channel, MidiSourceKind::Note, note, target);
                        continue;
                    }
                    if let Some(target) = self.lookup_midi_binding(channel, MidiSourceKind::Note, note) {
                        self.execute_midi_target(&target, velocity);
                        continue;
                    }
                    match note {
                        127 => self.panic(),
                        126 => self.next_scene(),
                        125 => self.previous_scene(),
                        n if n < 64 => {
                            if let Some(track) = self.pads_for_active_scene().get(n as usize).cloned() {
                                self.toggle_pad(&track.id);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn lookup_midi_binding(
        &self,
        channel: u8,
        kind: MidiSourceKind,
        code: u8,
    ) -> Option<MidiTarget> {
        self.prefs
            .midi_bindings
            .iter()
            .find(|b| b.channel == channel && b.source_kind == kind && b.code == code)
            .map(|b| b.target.clone())
    }

    fn save_midi_binding(
        &mut self,
        channel: u8,
        source_kind: MidiSourceKind,
        code: u8,
        target: MidiTarget,
    ) {
        self.prefs.midi_bindings.retain(|b| {
            !(b.channel == channel && b.source_kind == source_kind && b.code == code)
                && b.target != target
        });
        let desc = self.midi_target_label(&target);
        self.prefs.midi_bindings.push(MidiBinding {
            channel,
            source_kind,
            code,
            target,
        });
        if self.persist_prefs {
            self.prefs.save();
        }
        let src_lbl = match source_kind {
            MidiSourceKind::Cc => format!("Ch {} CC {}", channel + 1, code),
            MidiSourceKind::Note => format!("Ch {} Note {}", channel + 1, code),
        };
        self.show_toast(format!("Bound {src_lbl} -> {desc}"), false);
    }

    fn midi_target_label(&self, target: &MidiTarget) -> String {
        match target {
            MidiTarget::MasterGain => "Master Volume (fader/CC)".to_string(),
            MidiTarget::NextScene => "Next Scene".to_string(),
            MidiTarget::PrevScene => "Previous Scene".to_string(),
            MidiTarget::CrossfadeNext => "Crossfade Next Scene".to_string(),
            MidiTarget::Panic => "Panic (Fade All)".to_string(),
            MidiTarget::StopAll => "Stop All".to_string(),
            MidiTarget::Scene { id } => {
                let name = self
                    .scenes
                    .iter()
                    .find(|s| &s.id == id)
                    .map(|s| s.name.as_str())
                    .unwrap_or(id.as_str());
                format!("Select Scene: {name}")
            }
            MidiTarget::TrackToggle { id } => {
                let name = self
                    .track_index
                    .get(id)
                    .map(|t| t.name.as_str())
                    .unwrap_or(id.as_str());
                format!("Play / Stop Sound: {name}")
            }
            MidiTarget::TrackFadeOut { id } => {
                let name = self
                    .track_index
                    .get(id)
                    .map(|t| t.name.as_str())
                    .unwrap_or(id.as_str());
                format!("Fade Out Sound: {name}")
            }
        }
    }

    fn execute_midi_target(&mut self, target: &MidiTarget, value: u8) {
        match target {
            MidiTarget::MasterGain => self.set_master((value as f32 / 127.0).clamp(0.0, 1.0)),
            MidiTarget::NextScene => self.next_scene(),
            MidiTarget::PrevScene => self.previous_scene(),
            MidiTarget::CrossfadeNext => self.crossfade_next(None),
            MidiTarget::Panic => self.panic(),
            MidiTarget::StopAll => self.stop_all_sounds(),
            MidiTarget::Scene { id } => self.select_scene(Some(id.clone())),
            MidiTarget::TrackToggle { id } => self.toggle_pad(id),
            MidiTarget::TrackFadeOut { id } => {
                self.engine.stop_track(id, Some(2.0));
                self.request_state();
            }
        }
    }

    fn midi_learn_modal(&mut self, ctx: &egui::Context) {
        if !self.midi_modal_open {
            return;
        }
        let mut close = false;
        let mut delete_idx: Option<usize> = None;
        let mut clear_all = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 560.0);
        let summary = self.midi_summary.clone();
        let last_seen = self.last_midi_seen.clone();

        let modal = egui::Modal::new(egui::Id::unique("midi_learn_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.add(Label::new(
                    RichText::new("Interactive MIDI Learn & Bindings")
                        .size(15.5)
                        .strong()
                        .color(pal().text),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Phone MIDI Guide")).clicked() {
                        self.midi_modal_open = false;
                        self.midi_guide_open = true;
                    }
                    if ui.add(small_button("Scan Ports")).clicked() {
                        if let Some(midi) = &self.midi {
                            midi.scan();
                        }
                    }
                });
            });
            ui.add_space(6.0);

            Frame::new()
                .fill(pal().panel2)
                .stroke(Stroke::new(1.0, pal().line))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let dev = summary.active_device.as_deref().unwrap_or("No MIDI device detected");
                    ui.label(
                        RichText::new(format!("Device: {dev}  |  Rx {}  Tx {}", summary.rx_count, summary.tx_count))
                            .size(11.0)
                            .color(if summary.active_device.is_some() { GREEN } else { pal().dim }),
                    );
                    if let Some(seen) = &last_seen {
                        ui.label(RichText::new(format!("Last incoming: {seen}")).size(10.5).color(pal().amber));
                    }
                    if let Some(learn) = &self.midi_learn_target {
                        ui.label(
                            RichText::new(format!(
                                "Listening: turn a knob or tap a pad for \"{}\"...",
                                self.midi_target_label(learn)
                            ))
                            .size(11.0)
                            .strong()
                            .color(pal().amber),
                        );
                    }
                });
            ui.add_space(8.0);

            ScrollArea::vertical()
                .id_salt("midi_learn_scroll")
                .max_height((modal_h - 140.0).max(160.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(RichText::new("GLOBAL CONTROLS").size(10.5).strong().color(pal().dim));
                    ui.add_space(4.0);
                    let globals = [
                        MidiTarget::MasterGain,
                        MidiTarget::NextScene,
                        MidiTarget::PrevScene,
                        MidiTarget::CrossfadeNext,
                        MidiTarget::Panic,
                        MidiTarget::StopAll,
                    ];
                    ui.horizontal_wrapped(|ui| {
                        for t in globals {
                            let learning = self.midi_learn_target.as_ref() == Some(&t);
                            let lbl = if learning {
                                format!("Waiting: {}...", self.midi_target_label(&t))
                            } else {
                                format!("Learn {}", self.midi_target_label(&t))
                            };
                            if ui.add(small_button(&lbl)).clicked() {
                                self.midi_learn_target = if learning { None } else { Some(t) };
                            }
                        }
                    });

                    if !self.scenes.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new("SCENES").size(10.5).strong().color(pal().dim));
                        ui.horizontal_wrapped(|ui| {
                            for sc in &self.scenes {
                                let tgt = MidiTarget::Scene { id: sc.id.clone() };
                                let learning = self.midi_learn_target.as_ref() == Some(&tgt);
                                let lbl = if learning {
                                    format!("Waiting: {}", sc.name)
                                } else {
                                    format!("Learn: {}", shorten(&sc.name, 16))
                                };
                                if ui.add(small_button(&lbl)).clicked() {
                                    self.midi_learn_target = if learning { None } else { Some(tgt) };
                                }
                            }
                        });
                    }

                    if !self.library.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new("SOUNDS (PLAY / STOP)").size(10.5).strong().color(pal().dim));
                        ui.horizontal_wrapped(|ui| {
                            for tr in self.library.iter().take(36) {
                                let tgt = MidiTarget::TrackToggle { id: tr.id.clone() };
                                let learning = self.midi_learn_target.as_ref() == Some(&tgt);
                                let lbl = if learning {
                                    format!("Waiting: {}", tr.name)
                                } else {
                                    shorten(&tr.name, 16)
                                };
                                if ui.add(small_button(&lbl)).clicked() {
                                    self.midi_learn_target = if learning { None } else { Some(tgt) };
                                }
                            }
                        });
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("ACTIVE BINDINGS ({})", self.prefs.midi_bindings.len()))
                                .size(10.5)
                                .strong()
                                .color(pal().dim),
                        );
                        if !self.prefs.midi_bindings.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_button("Clear all")).clicked() {
                                    clear_all = true;
                                }
                            });
                        }
                    });
                    ui.add_space(4.0);
                    if self.prefs.midi_bindings.is_empty() {
                        ui.label(
                            RichText::new("Default MIDI layout active (CC 7 Master, CC 16-23 Faders, Notes 0-63 Pads, 126 Next, 127 Panic).")
                                .size(10.5)
                                .color(pal().dim2),
                        );
                    } else {
                        for (i, b) in self.prefs.midi_bindings.iter().enumerate() {
                            let src = match b.source_kind {
                                MidiSourceKind::Cc => format!("Ch {} CC {}", b.channel + 1, b.code),
                                MidiSourceKind::Note => format!("Ch {} Note {}", b.channel + 1, b.code),
                            };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(src).monospace().size(11.0).color(pal().amber));
                                ui.label(RichText::new("->").size(11.0).color(pal().dim2));
                                ui.label(
                                    RichText::new(self.midi_target_label(&b.target))
                                        .size(11.0)
                                        .color(pal().text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(small_button("Remove")).clicked() {
                                        delete_idx = Some(i);
                                    }
                                });
                            });
                        }
                    }
                });

            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Done")).clicked() {
                        close = true;
                    }
                });
            });
        });

        if clear_all {
            self.prefs.midi_bindings.clear();
            if self.persist_prefs {
                self.prefs.save();
            }
        } else if let Some(idx) = delete_idx {
            if idx < self.prefs.midi_bindings.len() {
                self.prefs.midi_bindings.remove(idx);
                if self.persist_prefs {
                    self.prefs.save();
                }
            }
        }
        if close || modal.should_close() {
            self.midi_modal_open = false;
            self.midi_learn_target = None;
        }
    }

    fn midi_guide_modal(&mut self, ctx: &egui::Context) {
        if !self.midi_guide_open {
            return;
        }
        let mut close = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 520.0);
        let modal = egui::Modal::new(egui::Id::unique("midi_guide_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.add(Label::new(
                RichText::new("How to Use MIDI-Only Control on Phone (No Wi-Fi)")
                    .size(15.5)
                    .strong()
                    .color(pal().text),
            ));
            ui.add_space(8.0);
            ScrollArea::vertical()
                .id_salt("midi_guide_scroll")
                .max_height((modal_h - 86.0).max(150.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let steps = [
                        (
                            "1. Plug in USB Cable",
                            "Connect your phone to the laptop with a data-capable USB-C / USB cable (disable Wi-Fi on the phone if the venue network is unstable).",
                        ),
                        (
                            "2. Switch Android USB Mode to MIDI",
                            "Swipe down the Android notification shade -> tap 'Charging this device via USB' -> select 'MIDI'. Windows automatically creates a class-compliant USB MIDI device.",
                        ),
                        (
                            "3. Confirm Detection in Soundy Desktop",
                            "Open Audio -> MIDI Learn & Mappings... (or Phone -> Connect over USB) and click Scan Ports. You will see Android USB MIDI listed as active.",
                        ),
                        (
                            "4. Trigger Pads or Map Any Control",
                            "Send MIDI CC or Notes from any Android MIDI controller / fader app. Soundy accepts CC 7 (Master), CC 16-23 (Live Faders), Notes 0-63 (Active Pads), Note 126 (Next Scene), Note 127 (Panic), or bind custom notes in MIDI Learn.",
                        ),
                        (
                            "Tip: Want Full Screen Mirroring Without Wi-Fi?",
                            "If your phone supports USB Tethering (Settings -> Hotspot -> USB tethering), turning it on gives Soundy Mixer full live VU meters, waveforms, and scene sync with zero Developer Options needed.",
                        ),
                    ];
                    for (heading, body) in steps {
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(RichText::new(heading).size(12.0).strong().color(pal().amber));
                                ui.add_space(2.0);
                                ui.add(Label::new(RichText::new(body).size(11.0).color(pal().text)).wrap());
                            });
                        ui.add_space(6.0);
                    }
                });
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Got it")).clicked() {
                        close = true;
                    }
                });
            });
        });
        if close || modal.should_close() {
            self.midi_guide_open = false;
        }
    }

    fn render_theme_studio_controls(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        ui.label(RichText::new("Stage Presets").size(12.0).strong().color(pal().text));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for preset in ThemePreset::ALL {
                let active = self.prefs.theme_preset == preset;
                let [ar, ag, ab] = preset.default_accent();
                let swatch = Color32::from_rgb(ar, ag, ab);
                let [br, bg_c, bb] = preset.default_bg();
                let btn_fill = if active { pal().amber_chip_bg } else { pal().btn_bg };
                let btn_stroke = if active {
                    Stroke::new(1.5, pal().amber)
                } else {
                    Stroke::new(1.0, pal().line2)
                };
                let resp = ui.add(
                    Button::new(RichText::new(preset.label()).size(11.5).color(pal().text))
                        .fill(btn_fill)
                        .stroke(btn_stroke)
                        .min_size(Vec2::new(148.0, 30.0)),
                );
                let rect = resp.rect;
                let dot_center = egui::pos2(rect.left() + 10.0, rect.center().y);
                ui.painter().circle_filled(dot_center, 4.5, swatch);
                ui.painter().circle_stroke(
                    dot_center,
                    5.5,
                    Stroke::new(1.0, Color32::from_rgb(br, bg_c, bb)),
                );
                if resp.clicked() {
                    self.prefs.theme_preset = preset;
                    changed = true;
                }
            }
        });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(
            RichText::new("Custom Color Overrides")
                .size(12.0)
                .strong()
                .color(pal().text),
        );
        ui.add_space(6.0);

        let preset = self.prefs.theme_preset;
        let mut use_accent = self.prefs.custom_accent.is_some();
        ui.horizontal(|ui| {
            if ui.checkbox(&mut use_accent, "Custom Accent").changed() {
                self.prefs.custom_accent = if use_accent {
                    Some(preset.default_accent())
                } else {
                    None
                };
                changed = true;
            }
            let mut rgb = self.prefs.custom_accent.unwrap_or_else(|| preset.default_accent());
            ui.add_enabled_ui(use_accent, |ui| {
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    self.prefs.custom_accent = Some(rgb);
                    changed = true;
                }
                ui.label(
                    RichText::new(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]))
                        .monospace()
                        .size(11.0)
                        .color(pal().dim),
                );
            });
        });

        let mut use_bg = self.prefs.custom_bg.is_some();
        ui.horizontal(|ui| {
            if ui.checkbox(&mut use_bg, "Custom Background").changed() {
                self.prefs.custom_bg = if use_bg {
                    Some(preset.default_bg())
                } else {
                    None
                };
                changed = true;
            }
            let mut rgb = self.prefs.custom_bg.unwrap_or_else(|| preset.default_bg());
            ui.add_enabled_ui(use_bg, |ui| {
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    self.prefs.custom_bg = Some(rgb);
                    changed = true;
                }
                ui.label(
                    RichText::new(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]))
                        .monospace()
                        .size(11.0)
                        .color(pal().dim),
                );
            });
        });

        let mut use_panel = self.prefs.custom_panel.is_some();
        ui.horizontal(|ui| {
            if ui.checkbox(&mut use_panel, "Custom Panel Surface").changed() {
                self.prefs.custom_panel = if use_panel {
                    Some(preset.default_panel())
                } else {
                    None
                };
                changed = true;
            }
            let mut rgb = self.prefs.custom_panel.unwrap_or_else(|| preset.default_panel());
            ui.add_enabled_ui(use_panel, |ui| {
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    self.prefs.custom_panel = Some(rgb);
                    changed = true;
                }
                ui.label(
                    RichText::new(format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]))
                        .monospace()
                        .size(11.0)
                        .color(pal().dim),
                );
            });
        });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Motion & UI Animations")
                    .size(12.0)
                    .strong()
                    .color(pal().text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(small_button("Reset Motion Defaults")).clicked() {
                    self.prefs.smooth_animations = true;
                    self.prefs.animation_style = AnimationStyle::Smooth;
                    self.prefs.animation_speed = 1.0;
                    self.prefs.animation_intensity = 1.0;
                    self.prefs.anim_hover_cards = true;
                    self.prefs.anim_meters = true;
                    self.prefs.anim_toasts_overlays = true;
                    changed = true;
                }
            });
        });
        ui.add_space(4.0);
        if ui
            .checkbox(
                &mut self.prefs.smooth_animations,
                "Enable smooth UI animations (non-blocking visual transitions)",
            )
            .changed()
        {
            changed = true;
        }
        ui.add_enabled_ui(self.prefs.smooth_animations, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Style:").size(11.0).color(pal().dim));
                for style in AnimationStyle::ALL {
                    let active = self.prefs.animation_style == style;
                    if ui.selectable_label(active, style.label()).clicked() {
                        self.prefs.animation_style = style;
                        changed = true;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Speed").size(11.0).color(pal().dim));
                if ui
                    .add(
                        Slider::new(&mut self.prefs.animation_speed, 0.35..=3.0)
                            .suffix("x")
                            .fixed_decimals(2),
                    )
                    .changed()
                {
                    changed = true;
                }
                for (spd, lbl) in [(0.75f32, "0.75x"), (1.0, "1x"), (1.5, "1.5x"), (2.0, "2x")] {
                    if ui.add(small_button(lbl)).clicked() {
                        self.prefs.animation_speed = spd;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Intensity / glow").size(11.0).color(pal().dim));
                if ui
                    .add(
                        Slider::new(&mut self.prefs.animation_intensity, 0.2..=2.0)
                            .suffix("x")
                            .fixed_decimals(2),
                    )
                    .changed()
                {
                    changed = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut self.prefs.anim_hover_cards, "Pad & scene cards").changed() {
                    changed = true;
                }
                if ui.checkbox(&mut self.prefs.anim_meters, "VU meters").changed() {
                    changed = true;
                }
                if ui.checkbox(&mut self.prefs.anim_toasts_overlays, "Toasts, flash & overlays").changed() {
                    changed = true;
                }
            });
        });

        ui.add_space(10.0);
        Frame::new()
            .fill(pal().panel2)
            .stroke(Stroke::new(1.0, pal().amber_row_border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Live Preview Card")
                            .size(12.0)
                            .strong()
                            .color(pal().text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let _ = ui.add(
                            Button::new(
                                RichText::new("Playing")
                                    .size(10.5)
                                    .strong()
                                    .color(pal().amber_dark),
                            )
                            .fill(pal().amber),
                        );
                        let _ = ui.add(small_button("Standby"));
                    });
                });
                ui.label(
                    RichText::new(if pal().is_light {
                        "Light / Daylight readability mode active"
                    } else {
                        "Dark stage mode active"
                    })
                    .size(10.5)
                    .color(pal().dim),
                );
            });
        changed
    }

    fn themes_modal(&mut self, ctx: &egui::Context) {
        if !self.themes_open {
            return;
        }
        let mut close = false;
        let mut changed = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 540.0);
        let modal = egui::Modal::new(egui::Id::unique("themes_studio_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Themes & Custom Colors Studio")
                        .size(16.0)
                        .strong()
                        .color(pal().amber),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(small_button("Close")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(4.0);
            ui.add(
                Label::new(
                    RichText::new(
                        "Pick a stage preset or override accent, background, and panel colors. Changes preview live and sync automatically to connected Android & Web mixers.",
                    )
                    .size(11.0)
                    .color(pal().dim),
                )
                .wrap(),
            );
            ui.add_space(8.0);

            ScrollArea::vertical()
                .max_height((modal_h - 110.0).max(200.0))
                .show(ui, |ui| {
                    if self.render_theme_studio_controls(ui) {
                        changed = true;
                    }
                });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(small_button("Reset Custom Colors")).clicked() {
                    self.prefs.custom_accent = None;
                    self.prefs.custom_bg = None;
                    self.prefs.custom_panel = None;
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Done")).clicked() {
                        close = true;
                    }
                });
            });
        });

        if changed {
            self.applied_theme = None;
            if self.persist_prefs {
                self.prefs.save();
            }
            self.request_state();
        }
        if close || modal.should_close() {
            self.themes_open = false;
        }
    }

    fn sound_check_modal(&mut self, ctx: &egui::Context) {
        if !self.sound_check_open {
            return;
        }
        let mut close = false;
        let mut save_prefs = false;
        let mut rescan = false;
        let mut apply_batch: Vec<(String, Option<f32>)> = Vec::new();
        let mut open_edit_id: Option<String> = None;

        let hot_count = self.sound_check_entries.iter().filter(|e| e.status == "HOT").count();
        let quiet_count = self.sound_check_entries.iter().filter(|e| e.status == "QUIET").count();
        let ok_count = self.sound_check_entries.iter().filter(|e| e.status == "OK").count();
        let issue_count = self.integrity_issues.len();

        let (modal_w, modal_h) = modal_bounds(ctx, 740.0);
        let modal = egui::Modal::new(egui::Id::unique("pre_show_sound_check_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Pre-Show Sound Check")
                        .size(16.5)
                        .strong()
                        .color(pal().amber),
                );
                ui.label(
                    RichText::new(format!(
                        "{} tracks · {} OK · {} Hot · {} Quiet",
                        self.sound_check_entries.len(),
                        ok_count,
                        hot_count,
                        quiet_count
                    ))
                    .size(11.0)
                    .color(pal().dim),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Done")).clicked() {
                        close = true;
                    }
                    if ui.add(small_button("Re-scan")).clicked() {
                        rescan = true;
                    }
                });
            });
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_salt("sound_check_body_scroll")
                .max_height((modal_h - 90.0).max(220.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.label(RichText::new("1. Output & Monitoring Check").size(12.0).strong().color(pal().text));
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(1.0, pal().line))
                        .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            let main_name = self.engine.main_device().unwrap_or("System Default Main").to_string();
                            let cue_name = self.engine.cue_device().unwrap_or("Not Configured (same as Main)").to_string();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("Main: {main_name}")).size(11.0).color(pal().text));
                                if ui.add(small_button("Test Main Chime")).clicked() {
                                    if self.engine.play_test_chime(false) {
                                        self.show_toast("Played Main test chime", false);
                                    } else {
                                        self.show_toast("Main audio device unavailable", true);
                                    }
                                }
                                ui.add_space(10.0);
                                ui.label(RichText::new(format!("Cue (PFL): {cue_name}")).size(11.0).color(pal().dim));
                                if ui.add(small_button("Test Cue Chime")).clicked() {
                                    if self.engine.play_test_chime(true) {
                                        self.show_toast("Played Cue (PFL) test chime", false);
                                    } else {
                                        self.show_toast("Cue device not set or unavailable", true);
                                    }
                                }
                            });
                        });

                    if issue_count > 0 {
                        ui.add_space(8.0);
                        Frame::new()
                            .fill(RED_BG)
                            .stroke(Stroke::new(1.0, RED_BORDER))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("Integrity Warnings ({issue_count})"))
                                        .size(11.5)
                                        .strong()
                                        .color(RED_SOFT),
                                );
                                for issue in self.integrity_issues.iter().take(5) {
                                    ui.label(
                                        RichText::new(format!(
                                            "• [{}] {}: {}",
                                            issue.severity, issue.title, issue.detail
                                        ))
                                        .size(10.5)
                                        .color(pal().text),
                                    );
                                }
                            });
                    }

                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("2. Automated Loudness Scan (-14 dBFS / -1 dBFS Peak Target)").size(12.0).strong().color(pal().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(small_button("Clear All Normalize")).clicked() {
                                for entry in &self.sound_check_entries {
                                    if entry.current_norm_db.is_some() {
                                        apply_batch.push((entry.track_id.clone(), None));
                                    }
                                }
                            }
                            if ui.add(primary_button("Auto-Level Flagged")).clicked() {
                                for entry in &self.sound_check_entries {
                                    if (entry.status == "HOT" || entry.status == "QUIET")
                                        && entry.current_norm_db.is_none()
                                        && entry.suggested_db.abs() > 0.2
                                    {
                                        apply_batch.push((entry.track_id.clone(), Some(entry.suggested_db)));
                                    }
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(1.0, pal().line))
                        .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            if self.sound_check_entries.is_empty() {
                                ui.label(RichText::new("No tracks loaded yet.").size(11.0).color(pal().dim2));
                            } else {
                                for entry in &self.sound_check_entries {
                                    ui.horizontal(|ui| {
                                        let badge_col = match entry.status {
                                            "HOT" => RED_SOFT,
                                            "QUIET" => pal().amber,
                                            "OK" => GREEN,
                                            _ => pal().dim2,
                                        };
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui.add(small_button("Edit")).clicked() {
                                                open_edit_id = Some(entry.track_id.clone());
                                            }
                                            if let Some(norm) = entry.current_norm_db {
                                                if ui.add(small_button("Clear")).clicked() {
                                                    apply_batch.push((entry.track_id.clone(), None));
                                                }
                                                ui.label(
                                                    RichText::new(format!("Norm {:+.1} dB", norm))
                                                        .size(10.5)
                                                        .color(pal().amber),
                                                );
                                            } else if !matches!(entry.status, "WAIT" | "ERR") && entry.suggested_db.abs() > 0.2 {
                                                if ui
                                                    .add(small_button(&format!("Apply {:+.1} dB", entry.suggested_db)))
                                                    .clicked()
                                                {
                                                    apply_batch.push((entry.track_id.clone(), Some(entry.suggested_db)));
                                                }
                                            }
                                            let stats = match entry.status {
                                                "WAIT" => "decoding...".to_string(),
                                                "ERR" => "decode failed".to_string(),
                                                _ => format!("Peak {:.1}  RMS {:.1} dBFS", entry.peak_dbfs, entry.rms_dbfs),
                                            };
                                            ui.label(RichText::new(stats).size(10.0).color(pal().dim));
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                ui.label(RichText::new(format!("[{}]", entry.status)).size(10.0).strong().color(badge_col));
                                                ui.add(
                                                    Label::new(RichText::new(&entry.name).size(11.5).color(pal().text))
                                                        .truncate(),
                                                );
                                            });
                                        });
                                    });
                                    ui.add_space(2.0);
                                }
                            }
                        });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("3. Pre-Show Checklist").size(12.0).strong().color(pal().text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(small_button("Reset Checks")).clicked() {
                                for item in &mut self.prefs.pre_show_checklist {
                                    item.checked = false;
                                }
                                save_prefs = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(pal().panel2)
                        .stroke(Stroke::new(1.0, pal().line))
                        .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            let mut remove_idx = None;
                            for (idx, item) in self.prefs.pre_show_checklist.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut item.checked, &item.label).changed() {
                                        save_prefs = true;
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.add(small_button("×")).clicked() {
                                            remove_idx = Some(idx);
                                        }
                                    });
                                });
                            }
                            if let Some(idx) = remove_idx {
                                self.prefs.pre_show_checklist.remove(idx);
                                save_prefs = true;
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 90.0).max(140.0);
                                let resp = ui.add(
                                    TextEdit::singleline(&mut self.sound_check_new_item)
                                        .hint_text("Add custom pre-show check item...")
                                        .char_limit(120)
                                        .desired_width(w),
                                );
                                let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if (ui.add(small_button("+ Add")).clicked() || submitted)
                                    && !self.sound_check_new_item.trim().is_empty()
                                {
                                    self.prefs.pre_show_checklist.push(PreShowCheckItem {
                                        label: self.sound_check_new_item.trim().to_string(),
                                        checked: false,
                                    });
                                    self.sound_check_new_item.clear();
                                    save_prefs = true;
                                }
                            });
                        });
                });
        });

        if !apply_batch.is_empty() {
            let count = apply_batch.len();
            for (tid, norm) in apply_batch {
                let mut defaults = self.track_config.settings.get(&tid).cloned().unwrap_or_default();
                defaults.normalize_db = norm;
                let eq = defaults.eq;
                self.track_config.settings.insert(tid.clone(), defaults);
                self.engine.set_track_dsp(&tid, eq, norm);
                self.net.edit_track(
                    tid,
                    TrackEditRequest {
                        normalize_db: norm,
                        clear_normalize: norm.is_none(),
                        ..Default::default()
                    },
                );
            }
            self.refresh_sound_check_scan();
            self.show_toast(format!("Updated normalization on {count} track(s)"), false);
        }
        if save_prefs && self.persist_prefs {
            self.prefs.save();
        }
        if rescan {
            self.refresh_sound_check_scan();
            self.integrity_issues = self.scan_library_integrity();
        }
        if let Some(tid) = open_edit_id {
            self.sound_check_open = false;
            if let Some(track) = self.track_index.get(&tid).cloned() {
                self.open_edit_sound(&track);
            }
        } else if close || modal.should_close() {
            self.sound_check_open = false;
        }
    }

    fn settings_modal(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut close = false;
        let mut save_prefs = false;
        let mut request_state = false;
        let mut open_pick_folder = false;
        let mut open_usb_after = false;
        let mut open_bt_after = false;
        let mut open_pair_after = false;
        let mut open_midi_learn_after = false;
        let mut open_midi_guide_after = false;
        let mut open_diag_after = false;
        let mut open_update_after = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 680.0);
        let modal = egui::Modal::new(egui::Id::unique("unified_settings_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Settings")
                        .size(16.5)
                        .strong()
                        .color(pal().amber),
                );
                ui.label(
                    RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(10.5)
                        .color(pal().dim2),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Done")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);

            ui.horizontal_wrapped(|ui| {
                for tab in SettingsTab::ALL {
                    let selected = self.settings_tab == tab;
                    let sel_t = anim_t(ui.ctx(), egui::Id::unique(("settings_tab", tab.label())), selected, 0.14);
                    let fill = lerp_color(pal().btn_bg, pal().amber_chip_bg, sel_t);
                    let stroke = lerp_color(pal().line2, pal().amber, sel_t);
                    let txt_col = lerp_color(pal().text, pal().amber, sel_t);
                    let btn = Button::new(
                        RichText::new(format!("{} {}", tab.icon(), tab.label()))
                            .size(11.5)
                            .strong()
                            .color(txt_col),
                    )
                    .fill(fill)
                    .stroke(Stroke::new(if selected { 1.5 } else { 1.0 }, stroke))
                    .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                    .min_size(Vec2::new(0.0, 29.0));
                    if ui.add(btn).clicked() {
                        self.settings_tab = tab;
                        if tab == SettingsTab::Audio && self.settings_devices.is_empty() {
                            self.settings_devices = list_output_devices();
                        }
                    }
                }
            });
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            ScrollArea::vertical()
                .id_salt("settings_body_scroll")
                .max_height((modal_h - 132.0).max(200.0))
                .auto_shrink([false, false])
                .show(ui, |ui| match self.settings_tab {
                    SettingsTab::General => {
                        ui.label(RichText::new("Show Library & Venue Profile").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        let cur_dir = self
                            .info
                            .as_ref()
                            .map(|i| i.library_dir.clone())
                            .unwrap_or_else(|| "Not loaded yet".to_string());
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(Label::new(RichText::new(&cur_dir).size(11.0).color(pal().dim)).wrap());
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.add(small_button("Switch Show Folder...")).clicked() {
                                        open_pick_folder = true;
                                    }
                                    if ui.add(small_button("Open Library Folder")).clicked() {
                                        self.net.reveal();
                                    }
                                    if ui.add(small_button("Refresh Library")).clicked() {
                                        self.net.refresh_library();
                                        self.show_toast("Refreshing library...", false);
                                    }
                                    if let Some(info) = &self.info {
                                        let path = info.library_dir.clone();
                                        if ui.add(small_button("Save Venue Profile")).clicked() {
                                            let name = PathBuf::from(&path)
                                                .file_name()
                                                .map(|n| n.to_string_lossy().to_string())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| "Venue".to_string());
                                            self.prefs.save_current_venue_profile(name, path);
                                            save_prefs = true;
                                            self.show_toast("Saved library, audio & theme to Venue Profile", false);
                                        }
                                    }
                                });
                            });

                        ui.add_space(10.0);
                        ui.label(RichText::new("Live Show Safety & Controls").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        if ui
                            .checkbox(
                                &mut self.prefs.live_lock,
                                "Live Lock (prevent editing, deleting, or drag-reordering during show)",
                            )
                            .changed()
                        {
                            save_prefs = true;
                        }
                        if ui
                            .checkbox(
                                &mut self.prefs.allow_overlap,
                                "Allow sounds to overlap (play multiple sounds simultaneously; uncheck for single-sound mode)",
                            )
                            .changed()
                        {
                            save_prefs = true;
                        }
                        if ui
                            .checkbox(
                                &mut self.prefs.double_tap_stop,
                                "Double-tap guard (require second tap within 2s to stop a playing sound)",
                            )
                            .changed()
                        {
                            save_prefs = true;
                        }
                        if ui
                            .checkbox(&mut self.prefs.minimize_to_tray, "Minimize to system tray on window close")
                            .changed()
                        {
                            save_prefs = true;
                        }

                        ui.add_space(10.0);
                        ui.label(RichText::new("Trackpad / Scroll Scene Navigation").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        if ui
                            .checkbox(
                                &mut self.prefs.scroll_scene_swipe,
                                "Scroll past top/bottom of Scenes or Pads list to switch Prev / Next Scene",
                            )
                            .changed()
                        {
                            save_prefs = true;
                        }
                        ui.add_enabled_ui(self.prefs.scroll_scene_swipe, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Scroll length").size(11.0).color(pal().dim));
                                if ui
                                    .add(
                                        Slider::new(&mut self.prefs.scroll_swipe_threshold, 40.0..=600.0)
                                            .suffix(" pt")
                                            .fixed_decimals(0),
                                    )
                                    .changed()
                                {
                                    save_prefs = true;
                                }
                                for (val, lbl) in [
                                    (80.0f32, "Short (80)"),
                                    (160.0, "Medium (160)"),
                                    (280.0, "Long (280)"),
                                    (420.0, "XL (420)"),
                                ] {
                                    let active = (self.prefs.scroll_swipe_threshold - val).abs() < 2.0;
                                    if ui.selectable_label(active, lbl).clicked() {
                                        self.prefs.scroll_swipe_threshold = val;
                                        save_prefs = true;
                                    }
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Trigger cooldown").size(11.0).color(pal().dim));
                                let mut cd = self.prefs.scroll_swipe_cooldown_ms as i32;
                                if ui
                                    .add(Slider::new(&mut cd, 150..=1500).suffix(" ms"))
                                    .changed()
                                {
                                    self.prefs.scroll_swipe_cooldown_ms = cd.clamp(150, 1500) as u32;
                                    save_prefs = true;
                                }
                                ui.label(RichText::new("Reset delay").size(11.0).color(pal().dim));
                                let mut rs = self.prefs.scroll_swipe_reset_ms as i32;
                                if ui
                                    .add(Slider::new(&mut rs, 100..=800).suffix(" ms"))
                                    .changed()
                                {
                                    self.prefs.scroll_swipe_reset_ms = rs.clamp(100, 800) as u32;
                                    save_prefs = true;
                                }
                            });
                            if ui
                                .checkbox(
                                    &mut self.prefs.scroll_swipe_invert,
                                    "Invert scroll direction (scroll up = Next Scene, scroll down = Prev Scene)",
                                )
                                .changed()
                            {
                                save_prefs = true;
                            }
                        });

                        ui.add_space(10.0);
                        ui.label(RichText::new("Trackpad Horizontal Swipe & Gestures").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                if ui
                                    .checkbox(
                                        &mut self.prefs.gestures.pinch_zoom_grid,
                                        "Allow Ctrl + Pinch / Ctrl + Scroll over pads to zoom pad scale",
                                    )
                                    .changed()
                                {
                                    save_prefs = true;
                                }
                                ui.add_space(4.0);
                                let mut gesture_combo = |ui: &mut Ui, id: &str, label: &str, target: &mut GestureAction| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(label).size(11.0).color(pal().dim));
                                        egui::ComboBox::from_id_salt(id)
                                            .selected_text(target.label())
                                            .show_ui(ui, |ui| {
                                                for act in GestureAction::ALL {
                                                    if ui.selectable_value(target, act, act.label()).changed() {
                                                        save_prefs = true;
                                                    }
                                                }
                                            });
                                    });
                                };
                                gesture_combo(ui, "gest_swipe_left", "Two-finger swipe left:", &mut self.prefs.gestures.swipe_left);
                                gesture_combo(ui, "gest_swipe_right", "Two-finger swipe right:", &mut self.prefs.gestures.swipe_right);
                                gesture_combo(ui, "gest_over_down", "Overscroll bottom:", &mut self.prefs.gestures.overscroll_down);
                                gesture_combo(ui, "gest_over_up", "Overscroll top:", &mut self.prefs.gestures.overscroll_up);
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Horizontal swipe distance").size(11.0).color(pal().dim));
                                    if ui
                                        .add(
                                            Slider::new(&mut self.prefs.gestures.horiz_swipe_threshold, 60.0..=400.0)
                                                .suffix(" px")
                                                .fixed_decimals(0),
                                        )
                                        .changed()
                                    {
                                        save_prefs = true;
                                    }
                                    if ui.add(small_button("Reset Gestures")).clicked() {
                                        self.prefs.gestures = GestureMap::default();
                                        save_prefs = true;
                                    }
                                });
                            });

                        ui.add_space(10.0);
                        ui.label(RichText::new("Updates").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.add(small_button("Check for Updates...")).clicked() {
                                open_update_after = true;
                            }
                            if let Some(check) = &self.update_info {
                                let txt = if check.update_available {
                                    format!("Update available: v{}", check.latest_version)
                                } else {
                                    format!("Up to date (v{})", env!("CARGO_PKG_VERSION"))
                                };
                                ui.label(
                                    RichText::new(txt)
                                        .size(11.0)
                                        .color(if check.update_available { GREEN } else { pal().dim }),
                                );
                            }
                        });
                    }
                    SettingsTab::Audio => {
                        let main_rate = self.engine.telemetry.main_sample_rate;
                        let main_ch = self.engine.telemetry.main_channels;
                        let cue_rate = self.engine.telemetry.cue_sample_rate;
                        let cue_ch = self.engine.telemetry.cue_channels;
                        let mut devices_changed = false;

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Audio Routing & Output Devices").size(12.0).strong().color(pal().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_button("Refresh Devices")).clicked() {
                                    self.settings_devices = list_output_devices();
                                }
                            });
                        });
                        ui.add_space(6.0);

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Main Show Output").size(11.0).strong().color(pal().dim));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_button("Test Main")).clicked() {
                                    if self.engine.play_test_chime(false) {
                                        self.show_toast("Played test chime on Main Out", false);
                                    } else {
                                        self.show_toast("Main audio device unavailable", true);
                                    }
                                }
                                if main_rate > 0 {
                                    ui.label(RichText::new(format!("{main_rate} Hz  {main_ch} ch")).size(10.0).color(pal().dim2));
                                }
                            });
                        });
                        let prev_main = self.prefs.main_device.clone();
                        let main_label = self.prefs.main_device.as_deref().unwrap_or("System Default Output");
                        egui::ComboBox::from_id_salt("settings_main_output")
                            .selected_text(main_label)
                            .width(ui.available_width().max(180.0))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.prefs.main_device, None, "System Default Output");
                                for dev in &self.settings_devices {
                                    ui.selectable_value(&mut self.prefs.main_device, Some(dev.clone()), dev);
                                }
                            });
                        if self.prefs.main_device != prev_main {
                            devices_changed = true;
                        }

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Headphone Preview Cue (PFL)").size(11.0).strong().color(pal().dim));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_button("Test PFL")).clicked() {
                                    if self.engine.play_test_chime(true) {
                                        self.show_toast("Played test chime on PFL Headphone Out", false);
                                    } else {
                                        self.show_toast("Select a Headphone Cue (PFL) device first", true);
                                    }
                                }
                                if ui.add(small_button("Stop PFL")).clicked() {
                                    self.engine.stop_all_cues();
                                    self.show_toast("Headphone cue stopped", false);
                                }
                                if cue_rate > 0 {
                                    ui.label(RichText::new(format!("{cue_rate} Hz  {cue_ch} ch")).size(10.0).color(pal().dim2));
                                }
                            });
                        });
                        let prev_cue = self.prefs.cue_device.clone();
                        let cue_label = self.prefs.cue_device.as_deref().unwrap_or("Disabled (none)");
                        egui::ComboBox::from_id_salt("settings_cue_output")
                            .selected_text(cue_label)
                            .width(ui.available_width().max(180.0))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.prefs.cue_device, None, "Disabled (none)");
                                for dev in &self.settings_devices {
                                    ui.selectable_value(&mut self.prefs.cue_device, Some(dev.clone()), dev);
                                }
                            });
                        if self.prefs.cue_device != prev_cue {
                            devices_changed = true;
                        }
                        if devices_changed {
                            self.engine
                                .set_output_devices(self.prefs.main_device.clone(), self.prefs.cue_device.clone());
                            save_prefs = true;
                        }

                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.label(RichText::new("Global Fade & Crossfade Durations").size(12.0).strong().color(pal().text));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Stop All fade").size(11.0).color(pal().dim));
                            if ui
                                .add(Slider::new(&mut self.prefs.stop_all_fade, 0.0..=5.0).suffix("s").fixed_decimals(2))
                                .changed()
                            {
                                save_prefs = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Panic (Esc) fade").size(11.0).color(pal().dim));
                            if ui
                                .add(Slider::new(&mut self.prefs.panic_fade, 0.0..=8.0).suffix("s").fixed_decimals(2))
                                .changed()
                            {
                                save_prefs = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Crossfade duration").size(11.0).color(pal().dim));
                            if ui
                                .add(Slider::new(&mut self.prefs.crossfade_secs, 0.1..=10.0).suffix("s").fixed_decimals(2))
                                .changed()
                            {
                                save_prefs = true;
                            }
                        });

                        ui.add_space(10.0);
                        ui.label(RichText::new("Master 3-Band EQ & Soft Limiter").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                let mut dsp_changed = false;
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut self.prefs.master_dsp.eq.enabled, "Enable Master EQ").changed() {
                                        dsp_changed = true;
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.add(small_button("Flatten EQ")).clicked() {
                                            self.prefs.master_dsp.eq = EqSettings::default();
                                            dsp_changed = true;
                                        }
                                    });
                                });
                                ui.add_enabled_ui(self.prefs.master_dsp.eq.enabled, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Low (~120Hz)").size(11.0).color(pal().dim));
                                        if ui
                                            .add(Slider::new(&mut self.prefs.master_dsp.eq.low_db, -12.0..=12.0).suffix(" dB").fixed_decimals(1))
                                            .changed()
                                        {
                                            dsp_changed = true;
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Mid (~1kHz)  ").size(11.0).color(pal().dim));
                                        if ui
                                            .add(Slider::new(&mut self.prefs.master_dsp.eq.mid_db, -12.0..=12.0).suffix(" dB").fixed_decimals(1))
                                            .changed()
                                        {
                                            dsp_changed = true;
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("High (~6.5kHz)").size(11.0).color(pal().dim));
                                        if ui
                                            .add(Slider::new(&mut self.prefs.master_dsp.eq.high_db, -12.0..=12.0).suffix(" dB").fixed_decimals(1))
                                            .changed()
                                        {
                                            dsp_changed = true;
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                if ui
                                    .checkbox(
                                        &mut self.prefs.master_dsp.limiter_enabled,
                                        "Master Soft-Knee Limiter (prevent digital clipping)",
                                    )
                                    .changed()
                                {
                                    dsp_changed = true;
                                }
                                ui.add_enabled_ui(self.prefs.master_dsp.limiter_enabled, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Limiter ceiling").size(11.0).color(pal().dim));
                                        if ui
                                            .add(
                                                Slider::new(&mut self.prefs.master_dsp.limiter_ceiling_db, -6.0..=-0.1)
                                                    .suffix(" dBFS")
                                                    .fixed_decimals(1),
                                            )
                                            .changed()
                                        {
                                            dsp_changed = true;
                                        }
                                    });
                                });
                                if dsp_changed {
                                    self.engine.set_master_dsp(MasterDsp {
                                        eq: self.prefs.master_dsp.eq,
                                        limiter_enabled: self.prefs.master_dsp.limiter_enabled,
                                        limiter_ceiling_db: self.prefs.master_dsp.limiter_ceiling_db,
                                    });
                                    save_prefs = true;
                                }
                            });
                    }
                    SettingsTab::Appearance => {
                        if self.render_theme_studio_controls(ui) {
                            self.applied_theme = None;
                            save_prefs = true;
                            request_state = true;
                        }
                        ui.add_space(8.0);
                        if ui.add(small_button("Reset Custom Colors")).clicked() {
                            self.prefs.custom_accent = None;
                            self.prefs.custom_bg = None;
                            self.prefs.custom_panel = None;
                            self.applied_theme = None;
                            save_prefs = true;
                            request_state = true;
                        }
                        ui.add_space(10.0);
                        ui.label(RichText::new("Pad Grid Layout").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Density").size(11.0).color(pal().dim));
                                    for density in PadDensity::ALL {
                                        if ui
                                            .selectable_value(&mut self.prefs.pad_grid.density, density, density.label())
                                            .changed()
                                        {
                                            save_prefs = true;
                                        }
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Columns").size(11.0).color(pal().dim));
                                    if ui
                                        .selectable_value(&mut self.prefs.pad_grid.columns, 0, "Auto")
                                        .changed()
                                    {
                                        save_prefs = true;
                                    }
                                    for cols in 2u8..=8 {
                                        if ui
                                            .selectable_value(&mut self.prefs.pad_grid.columns, cols, cols.to_string())
                                            .changed()
                                        {
                                            save_prefs = true;
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Card scale").size(11.0).color(pal().dim));
                                    if ui
                                        .add(
                                            Slider::new(&mut self.prefs.pad_grid.card_scale, 0.75..=1.5)
                                                .suffix("x")
                                                .fixed_decimals(2),
                                        )
                                        .changed()
                                    {
                                        save_prefs = true;
                                    }
                                });
                                if ui
                                    .checkbox(
                                        &mut self.prefs.pad_grid.show_tags,
                                        "Show EQ, Normalize, Note, Bookmark & Category tags on pad footers",
                                    )
                                    .changed()
                                {
                                    save_prefs = true;
                                }
                            });
                    }
                    SettingsTab::Shortcuts => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("All Application & Pad Shortcuts").size(12.0).strong().color(pal().text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(small_button("Reset Defaults")).clicked() {
                                    self.prefs.shortcuts = ShortcutMap::default();
                                    self.shortcut_listening = None;
                                    save_prefs = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        self.render_shortcuts_controls(ui, ctx);
                    }
                    SettingsTab::Access => {
                        ui.label(RichText::new("Phone / WebUI Access Control & Pairing PIN").size(12.0).strong().color(pal().text));
                        ui.add_space(4.0);
                        let mut apply_access = false;
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 160.0).max(120.0);
                            let pin_resp = ui.add(
                                TextEdit::singleline(&mut self.prefs.pairing_pin)
                                    .hint_text("Pairing PIN (empty = open LAN/USB)")
                                    .char_limit(24)
                                    .desired_width(w),
                            );
                            if pin_resp.changed() {
                                save_prefs = true;
                            }
                            if pin_resp.lost_focus() || (pin_resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                                apply_access = true;
                            }
                            if ui.add(small_button("Generate 4-digit")).clicked() {
                                self.prefs.pairing_pin = ((now_ms() % 9000) + 1000).to_string();
                                save_prefs = true;
                                apply_access = true;
                            }
                            if ui.add(small_button("Clear")).clicked() {
                                self.prefs.pairing_pin.clear();
                                save_prefs = true;
                                apply_access = true;
                            }
                        });
                        ui.add_space(8.0);
                        ui.label(RichText::new("Remote Mixer Permissions").size(11.0).strong().color(pal().dim));
                        let prev_perm = self.prefs.mixer_permission;
                        ui.selectable_value(
                            &mut self.prefs.mixer_permission,
                            MixerPermission::Full,
                            "Full Control (mix, seek, switch scenes & launch pads)",
                        );
                        ui.selectable_value(
                            &mut self.prefs.mixer_permission,
                            MixerPermission::MixerOnly,
                            "Mixer Only (faders, mute, stop/seek - cannot trigger pads or scenes)",
                        );
                        ui.selectable_value(
                            &mut self.prefs.mixer_permission,
                            MixerPermission::ReadOnly,
                            "Read-Only Monitor (live status & meters only)",
                        );
                        if self.prefs.mixer_permission != prev_perm {
                            save_prefs = true;
                            apply_access = true;
                        }
                        if apply_access {
                            let pin = self.prefs.pairing_pin.trim().to_string();
                            let pin_opt = if pin.is_empty() { None } else { Some(pin) };
                            self.net.set_access(pin_opt, self.prefs.mixer_permission);
                        }

                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.label(RichText::new("Quick Connection & Diagnostic Windows").size(12.0).strong().color(pal().text));
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(small_button("Wi-Fi / WebUI / QR Pairing...")).clicked() {
                                open_pair_after = true;
                            }
                            if ui.add(small_button("USB Phone Connection...")).clicked() {
                                open_usb_after = true;
                            }
                            if ui.add(small_button("Bluetooth Mixer Server...")).clicked() {
                                open_bt_after = true;
                            }
                            if ui.add(small_button("USB MIDI Phone Guide...")).clicked() {
                                open_midi_guide_after = true;
                            }
                            if ui.add(small_button("Diagnostics & Integrity...")).clicked() {
                                open_diag_after = true;
                            }
                        });
                    }
                    SettingsTab::Midi => {
                        let summary = self.midi_summary.clone();
                        ui.label(RichText::new("MIDI Hardware & Learn Bindings").size(12.0).strong().color(pal().text));
                        ui.add_space(6.0);
                        Frame::new()
                            .fill(pal().panel2)
                            .stroke(Stroke::new(1.0, pal().line))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                let dev = summary.active_device.as_deref().unwrap_or("No MIDI device detected");
                                ui.label(
                                    RichText::new(format!("Active device: {dev}  |  Rx {}  Tx {}", summary.rx_count, summary.tx_count))
                                        .size(11.5)
                                        .color(if summary.active_device.is_some() { GREEN } else { pal().dim }),
                                );
                                ui.label(
                                    RichText::new(format!("Custom learned bindings: {}", self.prefs.midi_bindings.len()))
                                        .size(11.0)
                                        .color(pal().dim2),
                                );
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui.add(primary_button("Open MIDI Learn & Mappings...")).clicked() {
                                        open_midi_learn_after = true;
                                    }
                                    if ui.add(small_button("Scan MIDI Ports")).clicked() {
                                        if let Some(midi) = &self.midi {
                                            midi.scan();
                                        }
                                    }
                                    if !self.prefs.midi_bindings.is_empty() && ui.add(small_button("Clear Custom Bindings")).clicked() {
                                        self.prefs.midi_bindings.clear();
                                        save_prefs = true;
                                    }
                                });
                            });
                    }
                });
        });

        if save_prefs && self.persist_prefs {
            self.prefs.save();
        }
        if request_state {
            self.request_state();
        }
        if open_pick_folder {
            self.settings_open = false;
            self.pick_show_folder();
        } else if open_pair_after {
            self.settings_open = false;
            self.open_pair();
        } else if open_usb_after {
            self.settings_open = false;
            self.open_usb();
        } else if open_bt_after {
            self.settings_open = false;
            self.bt_open = true;
            if let Some(bt) = &self.bt {
                bt.rescan();
            }
            self.net.fetch_addresses();
        } else if open_midi_learn_after {
            self.settings_open = false;
            self.midi_modal_open = true;
        } else if open_midi_guide_after {
            self.settings_open = false;
            self.midi_guide_open = true;
        } else if open_diag_after {
            self.settings_open = false;
            self.open_diagnostics();
        } else if open_update_after {
            self.settings_open = false;
            self.open_update_modal();
        } else if close || (modal.should_close() && !self.shortcut_escape_consumed) {
            self.settings_open = false;
            self.shortcut_listening = None;
        }
    }

    fn restore_session_modal(&mut self, ctx: &egui::Context) {
        let Some(snap) = self.restore_session.clone() else {
            return;
        };
        let mut restore = false;
        let mut dismiss = false;
        let (modal_w, modal_h) = modal_bounds(ctx, 440.0);
        let modal = egui::Modal::new(egui::Id::unique("restore_session_modal")).show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_height(modal_h);
            ui.label(
                RichText::new("Restore Previous Live Session?")
                    .size(15.5)
                    .strong()
                    .color(pal().amber),
            );
            ui.add_space(6.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "Soundy closed unexpectedly while {} track(s) and master {}% were active. Restore scene selection or resume stopped cues safely?",
                        snap.playing.len(),
                        (snap.master * 100.0).round() as i32
                    ))
                    .size(11.5)
                    .color(pal().text),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(primary_button("Restore Session")).clicked() {
                        restore = true;
                    }
                    if ui.add(small_button("Dismiss")).clicked() {
                        dismiss = true;
                    }
                });
            });
        });
        if restore {
            self.set_master(snap.master);
            if let Some(sid) = snap.scene_id {
                self.select_scene(Some(sid));
            }
            self.pending_restore_voices = snap.playing;
            self.restore_session = None;
            SessionSnapshot::mark_clean();
            self.show_toast("Restored previous session", false);
        } else if dismiss || modal.should_close() {
            self.restore_session = None;
            SessionSnapshot::mark_clean();
        }
    }

    fn pads_for_active_scene(&self) -> Vec<Track> {
        if let Some(scene) = self.active_scene() {
            scene
                .tracks
                .iter()
                .filter_map(|id| self.track_index.get(id).cloned())
                .collect()
        } else {
            self.ordered_library()
        }
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else {
            return;
        };
        let elapsed_ms = toast.shown_at.elapsed().as_secs_f32() * 1000.0;
        if elapsed_ms > 2600.0 {
            self.toast = None;
            return;
        }
        let rt = ANIM_PREFS.with(|c| c.get());
        let anim_enabled = anim_channel_enabled(rt, AnimChannel::Overlay);
        let intensity = anim_intensity(AnimChannel::Overlay);
        let alpha = if !anim_enabled {
            1.0
        } else if elapsed_ms < 160.0 {
            (elapsed_ms / 160.0).clamp(0.0, 1.0)
        } else if elapsed_ms > 2240.0 {
            ((2600.0 - elapsed_ms) / 360.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let slide = if anim_enabled && elapsed_ms < 160.0 {
            (1.0 - alpha) * 8.0 * intensity.min(1.5)
        } else {
            0.0
        };
        let color = (if toast.error { RED_SOFT } else { pal().text }).gamma_multiply(alpha);
        let max_w = (ctx.content_rect().width() - 48.0).clamp(180.0, 480.0);
        egui::Area::new(egui::Id::unique("toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0 + slide))
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_max_width(max_w);
                Frame::new()
                    .fill(pal().panel2.gamma_multiply(alpha))
                    .stroke(Stroke::new(1.0, pal().line2.gamma_multiply(alpha)))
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
        painter.rect_filled(card, CornerRadius::same(theme::RADIUS_PANEL), pal().panel2);
        painter.rect_stroke(
            card,
            CornerRadius::same(theme::RADIUS_PANEL),
            Stroke::new(1.0, pal().line2),
            StrokeKind::Inside,
        );
        painter
            .with_clip_rect(card.shrink(12.0))
            .text(
                card.center(),
                Align2::CENTER_CENTER,
                "Drop a .zip to import - each subfolder becomes a scene",
                FontId::proportional(13.5),
                pal().text,
            );
    }
}

impl eframe::App for SoundyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.tray.is_none() && self.persist_prefs {
            self.tray = Some(TrayHandle::spawn(ctx.clone()));
        }
        if self.midi.is_none() && self.persist_prefs {
            let (midi, midi_rx) = MidiHandle::spawn();
            if let Some(info) = &self.info {
                midi.send_info(info.clone());
            }
            self.midi = Some(midi);
            self.midi_rx = Some(midi_rx);
        }
        if self.bt.is_none() && self.persist_prefs {
            let (bt, bt_rx) = BtHandle::spawn();
            self.bt = Some(bt);
            self.bt_rx = Some(bt_rx);
            self.sync_bt_snapshot();
        }
        if self.persist_prefs && !self.update_checked_startup {
            self.update_checked_startup = true;
            self.update_checking = true;
            self.net.check_update();
        }
        self.drain_midi();
        self.drain_bt();
        while let Some(cmd) = self.tray.as_ref().and_then(|t| t.try_recv()) {
            match cmd {
                TrayCommand::Open => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                TrayCommand::NextScene => self.next_scene(),
                TrayCommand::Panic => self.panic(),
                TrayCommand::Quit => {
                    self.quitting_from_tray = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.persist_prefs
            && self.prefs.minimize_to_tray
            && !self.quitting_from_tray
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        set_anim_prefs(&self.prefs);
        let desired_theme = self.prefs.theme_config();
        if self.applied_theme.as_ref() != Some(&desired_theme) {
            self.applied_theme = Some(desired_theme.clone());
            apply_theme_config(&ctx, &desired_theme);
        }
        if self.persist_prefs && !self.pdf_restored {
            self.pdf_restored = true;
            if let Some(path_str) = self.prefs.script_pdf_path.clone() {
                let p = PathBuf::from(path_str);
                if p.is_file() {
                    self.pdf.open_file(p, &ctx);
                }
            }
        }
        self.shortcut_escape_consumed = false;
        self.pdf.poll(&ctx);
        self.drain_events();
        if let Some((eq_tid, eq, at)) = self.quick_eq_dirty.clone() {
            if at.elapsed() >= Duration::from_millis(250) {
                self.quick_eq_dirty = None;
                self.net.edit_track(
                    eq_tid,
                    TrackEditRequest {
                        eq: Some(eq),
                        ..Default::default()
                    },
                );
            }
        }
        if !self.pending_restore_voices.is_empty() {
            let mut still_pending = Vec::new();
            let voices = std::mem::take(&mut self.pending_restore_voices);
            for voice in voices {
                if self.track_is_ready(&voice.track_id) {
                    let prev_overlap = self.prefs.allow_overlap;
                    self.prefs.allow_overlap = true;
                    self.play_track(&voice.track_id, Some(voice.looping));
                    self.prefs.allow_overlap = prev_overlap;
                } else if !matches!(self.decoded.get(&voice.track_id), Some(DecodedSlot::Error { .. })) {
                    still_pending.push(voice);
                }
            }
            self.pending_restore_voices = still_pending;
        }
        self.handle_dropped_files(&ctx);
        self.handle_keyboard(&ctx);
        self.frame_hovered_pad = None;
        self.scroll_zone_at_top = false;
        self.scroll_zone_at_bottom = false;
        self.pads_area_hovered = false;

        let before = self.engine.active_count();
        self.engine.tick();
        if self.engine.active_count() != before {
            self.request_state();
        }

        egui::Panel::top("toolbar")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal().bg)
                    .stroke(Stroke::new(1.0, pal().line))
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| self.unified_toolbar(ui, &ctx));

        egui::Panel::top("topbar")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(pal().topbar)
                    .stroke(Stroke::new(1.0, pal().line))
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| self.top_bar(ui));

        egui::Panel::left("scenes_panel")
            .resizable(false)
            .exact_size(304.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(pal().bg).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.scenes_panel(ui));

        egui::Panel::right("playing_panel")
            .resizable(false)
            .exact_size(304.0)
            .show_separator_line(false)
            .frame(Frame::new().fill(pal().bg).inner_margin(Margin::same(10)))
            .show(ui, |ui| self.playing_panel(ui));

        if self.script_open {
            egui::Panel::right("script_pdf_panel")
                .resizable(true)
                .default_size(430.0)
                .min_size(300.0)
                .show_separator_line(false)
                .frame(Frame::new().fill(pal().bg).inner_margin(Margin::same(10)))
                .show(ui, |ui| self.script_pdf_panel(ui, &ctx));
        }

        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal().bg).inner_margin(Margin::same(10)))
            .show(ui, |ui| {
                if self.detached_pads_open {
                    ui.vertical_centered(|ui| {
                        ui.add_space(48.0);
                        ui.label(
                            RichText::new("Pads & Sound Grid is open in detached 2nd window.")
                                .size(13.0)
                                .color(pal().dim),
                        );
                        ui.add_space(10.0);
                        if ui.add(primary_button("Dock Pads Back Here")).clicked() {
                            self.detached_pads_open = false;
                        }
                    });
                } else {
                    self.pads_panel(ui);
                }
            });

        if self.detached_pads_open {
            let mut keep_open = true;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("soundy_detached_pads"),
                egui::ViewportBuilder::default()
                    .with_title("Soundy â€” Detached Pads Grid")
                    .with_inner_size([680.0, 560.0])
                    .with_min_inner_size([360.0, 320.0]),
                |ui, _class| {
                    if ui.ctx().input(|i| i.viewport().close_requested()) {
                        keep_open = false;
                    }
                    egui::CentralPanel::default()
                        .frame(Frame::new().fill(pal().bg).inner_margin(Margin::same(10)))
                        .show(ui, |ui| self.pads_panel(ui));
                },
            );
            if !keep_open {
                self.detached_pads_open = false;
            }
        }

        if self.persist_prefs && self.last_session_snap.elapsed() >= Duration::from_secs(4) {
            self.last_session_snap = Instant::now();
            let snap = SessionSnapshot {
                dirty: true,
                master: self.master,
                scene_id: self.scene_id.clone(),
                playing: self
                    .engine
                    .list()
                    .iter()
                    .map(|i| SavedVoice {
                        track_id: i.track_id.clone(),
                        gain: i.gain,
                        looping: i.looping,
                        muted: i.muted,
                    })
                    .collect(),
            };
            snap.save();
        }

        self.scene_editor_modal(&ctx);
        self.rename_scene_modal(&ctx);
        self.rename_sound_modal(&ctx);
        self.edit_sound_modal(&ctx);
        self.confirm_delete_modal(&ctx);
        self.confirm_delete_track_modal(&ctx);
        self.pairing_modal(&ctx);
        self.audio_settings_modal(&ctx);
        self.access_control_modal(&ctx);
        self.usb_modal(&ctx);
        self.bt_modal(&ctx);
        self.update_modal(&ctx);
        self.diagnostics_modal(&ctx);
        self.themes_modal(&ctx);
        self.sound_check_modal(&ctx);
        self.settings_modal(&ctx);
        self.cue_editor_modal(&ctx);
        self.shortcuts_modal(&ctx);
        self.midi_learn_modal(&ctx);
        self.midi_guide_modal(&ctx);
        self.restore_session_modal(&ctx);
        self.draw_toast(&ctx);
        self.draw_drop_overlay(&ctx);
        self.handle_scene_scroll_gesture(&ctx);
        self.draw_scene_swipe_overlay(&ctx);
        self.hovered_pad_id = self.frame_hovered_pad.take();
        self.flush_state();
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.persist_prefs {
            self.prefs.master = self.master;
            self.prefs.save();
            SessionSnapshot::mark_clean();
        }
    }
}

// ---- Helpers ----------------------------------------------------------------

enum SceneContextAction {
    Select(Option<String>),
    Crossfade(Scene),
    Rename(Scene),
    Edit(Scene),
    Move(String, i32, Option<bool>),
    ReorderTo(usize, usize),
    Duplicate(Scene),
    Delete(Scene),
    NewScene,
    ResetSoundOrder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverPadAction {
    Fade,
    Crossfade,
    Cut,
    StopOrLoop,
}

struct HoverKeyLabels<'a> {
    fade: &'a str,
    crossfade: &'a str,
    cut: &'a str,
    stop_loop: &'a str,
}

struct PadCellResult {
    response: egui::Response,
    dropped_from: Option<usize>,
    hovered: bool,
    hover_action: Option<HoverPadAction>,
}

enum PadContextAction {
    Play(String),
    PlayLoop(String),
    FadeIn(String, Option<bool>, f32),
    CrossfadeInto(String, f32),
    CutInto(String),
    FadeOut(String, f32),
    PreviewCue(String),
    Stop(String),
    Rename(Track),
    Edit(Track),
    AssignHotkey(Track),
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
    reordered_to: Option<(usize, usize)>,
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
    drag_index: Option<usize>,
) -> SceneRowResult {
    let mut select = false;
    let mut action = None;
    let mut reordered_to = None;
    let mut actions_min_x: Option<f32> = None;
    let row_anim_id = ui.scope_id().with(("scene_anim", number, name));
    let active_t = anim_t_ch(ui.ctx(), row_anim_id.with("act"), AnimChannel::HoverCard, active, 0.14);
    let prev_hover = ui.ctx().memory(|m| m.data.get_temp::<bool>(row_anim_id.with("hv"))).unwrap_or(false);
    let hover_t = anim_t_ch(ui.ctx(), row_anim_id.with("hov"), AnimChannel::HoverCard, prev_hover && !active, 0.11);
    let fill = lerp_color(
        lerp_color(pal().panel2, pal().btn_bg, hover_t * 0.7),
        pal().amber_row_bg,
        active_t,
    );
    let stroke_color = lerp_color(
        lerp_color(pal().line, pal().line2, hover_t),
        pal().amber_row_border,
        active_t,
    );
    let row = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0 + active_t * 0.35, stroke_color))
        .corner_radius(CornerRadius::same(theme::RADIUS_ROW))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((first, last)) = actions {
                        let del_r = mini_action_button(ui, icons::CLOSE, if active { RED } else { pal().dim2 })
                            .on_hover_text("Delete scene");
                        if del_r.clicked() {
                            action = Some(RowActionKind::Delete);
                        }
                        let edit_r = mini_action_button(ui, icons::EDIT, pal().dim).on_hover_text("Edit scene");
                        if edit_r.clicked() {
                            action = Some(RowActionKind::Edit);
                        }
                        let down_r = ui
                            .add_enabled(
                                !last,
                                Button::new(RichText::new(icons::ARROW_DOWN).size(11.0))
                                    .min_size(Vec2::new(22.0, 22.0))
                                    .corner_radius(CornerRadius::same(8))
                                    .fill(pal().btn_bg)
                                    .stroke(Stroke::new(1.0, pal().line)),
                            )
                            .on_hover_text("Move scene down");
                        if down_r.clicked() {
                            action = Some(RowActionKind::Down);
                        }
                        let up_r = ui
                            .add_enabled(
                                !first,
                                Button::new(RichText::new(icons::ARROW_UP).size(11.0))
                                    .min_size(Vec2::new(22.0, 22.0))
                                    .corner_radius(CornerRadius::same(8))
                                    .fill(pal().btn_bg)
                                    .stroke(Stroke::new(1.0, pal().line)),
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
                                    .color(if active { pal().amber } else { pal().dim2 }),
                            ),
                        );
                        ui.vertical(|ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(name).size(12.5).strong().color(pal().text),
                                )
                                .truncate()
                                .selectable(false)
                                .sense(Sense::empty()),
                            );
                            ui.add(
                                Label::new(
                                    RichText::new(sub)
                                        .size(9.5)
                                        .color(if playing { GREEN } else { pal().dim2 }),
                                )
                                .truncate()
                                .selectable(false)
                                .sense(Sense::empty()),
                            );
                        });
                    });
                });
            });
        });
    let rect = row.response.rect;
    let click_right = actions_min_x.unwrap_or(rect.right()).clamp(rect.left() + 8.0, rect.right());
    let click_rect = egui::Rect::from_min_max(rect.min, egui::pos2(click_right, rect.bottom()));
    let sense = if drag_index.is_some() {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let response = ui.interact(
        click_rect,
        ui.scope_id().with(("scene_click", number, name)),
        sense,
    );
    if response.clicked() {
        select = true;
    }
    if let Some(idx) = drag_index {
        response.dnd_set_drag_payload(SceneDrag(idx));
        if response.dnd_hover_payload::<SceneDrag>().is_some() {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(theme::RADIUS_ROW),
                Stroke::new(2.0, pal().amber),
                StrokeKind::Inside,
            );
        }
        if let Some(from) = response.dnd_release_payload::<SceneDrag>() {
            if from.0 != idx {
                reordered_to = Some((from.0, idx));
            }
        }
    }
    let hovered_row = response.hovered() && response.dnd_hover_payload::<SceneDrag>().is_none();
    ui.ctx().memory_mut(|m| m.data.insert_temp(row_anim_id.with("hv"), hovered_row));
    if active_t > 0.02 {
        let bar_h = (rect.height() - 10.0).max(8.0) * active_t;
        let cy = rect.center().y;
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 2.0, cy - bar_h * 0.5),
            egui::pos2(rect.left() + 5.0, cy + bar_h * 0.5),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), pal().amber.gamma_multiply(active_t));
    }
    SceneRowResult {
        select,
        action,
        reordered_to,
        row_response: row.response,
    }
}

fn pad_hover_chip(short: &str, key_hint: &str) -> String {
    let trimmed = key_hint.trim();
    if !trimmed.is_empty() && trimmed.len() <= 2 {
        format!("{short}·{trimmed}")
    } else {
        short.to_string()
    }
}

fn pad_cell(
    ui: &mut Ui,
    pad: &PadView,
    width: f32,
    height: f32,
    show_tags: bool,
    drag_index: Option<usize>,
    hover_keys: &HoverKeyLabels<'_>,
) -> PadCellResult {
    let height = height.max(60.0);
    let compact = height < 74.0;
    let expanded = height >= 96.0;
    let sense = if drag_index.is_some() {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let mut dropped_from = None;
    if let Some(idx) = drag_index {
        response.dnd_set_drag_payload(PadDrag(idx));
        if let Some(from) = response.dnd_release_payload::<PadDrag>() {
            if from.0 != idx {
                dropped_from = Some(from.0);
            }
        }
    }
    let dnd_hover = response.dnd_hover_payload::<PadDrag>().is_some();
    let hovered = !dnd_hover && response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let pad_anim_id = ui.scope_id().with(("pad_anim", &pad.track.id));
    let hover_t = anim_t_ch(ui.ctx(), pad_anim_id.with("hov"), AnimChannel::HoverCard, hovered, 0.11);
    let play_t = anim_t_ch(ui.ctx(), pad_anim_id.with("play"), AnimChannel::HoverCard, pad.playing, 0.14);
    let press_t = anim_t_ch(ui.ctx(), pad_anim_id.with("press"), AnimChannel::HoverCard, pad.playing && pressed, 0.06);
    let glow_intensity = anim_intensity(AnimChannel::HoverCard);

    let idle_fill = lerp_color(pal().panel2, pal().btn_bg, hover_t * 0.85);
    let play_fill = lerp_color(pal().amber_playing_bg, pal().amber_playing_press, press_t);
    let fill = lerp_color(idle_fill, play_fill, play_t);

    let base_border = if let Some([r, g, b]) = pad.defaults.color {
        Color32::from_rgb(r, g, b)
    } else if matches!(pad.status, PadStatus::Error) {
        RED_BORDER
    } else {
        lerp_color(pal().line, pal().line2, hover_t)
    };
    let border = if dnd_hover {
        pal().amber
    } else if pad.armed_stop {
        RED
    } else {
        lerp_color(base_border, pal().amber, play_t)
    };
    let painter = ui.painter();
    if hover_t > 0.02 && !dnd_hover && glow_intensity > 0.01 {
        painter.rect_stroke(
            rect.expand(hover_t * 1.5 * glow_intensity.min(1.5)),
            CornerRadius::same(theme::RADIUS_ROW + 1),
            Stroke::new(1.0, pal().amber.gamma_multiply((hover_t * 0.30 * glow_intensity).clamp(0.0, 0.6))),
            StrokeKind::Outside,
        );
    }
    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS_ROW), fill);
    if let Some([r, g, b]) = pad.defaults.color {
        let bar = egui::Rect::from_min_size(rect.min + Vec2::new(2.0, 6.0), Vec2::new(4.0, rect.height() - 12.0));
        painter.rect_filled(bar, CornerRadius::same(2), Color32::from_rgb(r, g, b));
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_ROW),
        Stroke::new(if dnd_hover { 2.0 } else { 1.0 + play_t * 0.55 + hover_t * 0.2 }, border),
        StrokeKind::Inside,
    );

    let hk_text = pad.defaults.hotkey.as_deref();
    let name_right_reserve = if hk_text.is_some() { 54.0 } else { 10.0 };
    let name_color = match pad.status {
        PadStatus::Error => pal().dim2,
        _ => pal().text,
    };
    let top_pad = if compact { 6.0 } else { 8.0 };
    let foot_reserve = if compact { 24.0 } else { 28.0 };
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                rect.min + Vec2::new(10.0, top_pad),
                egui::pos2((rect.right() - name_right_reserve).max(rect.left() + 40.0), rect.bottom() - foot_reserve),
            ))
            .layout(Layout::top_down(Align::LEFT)),
    );
    child.set_clip_rect(rect.shrink(4.0));
    child.style_mut().interaction.selectable_labels = false;
    child.add(
        Label::new(
            RichText::new(&pad.track.name)
                .size(if compact {
                    12.0
                } else if expanded {
                    13.5
                } else {
                    12.5
                })
                .strong()
                .color(name_color),
        )
        .truncate()
        .selectable(false)
        .sense(Sense::empty()),
    );
    if !compact {
        child.add(
            Label::new(
                RichText::new(if pad.track.folder.is_empty() {
                    "Library"
                } else {
                    pad.track.folder.as_str()
                })
                .size(9.5)
                .color(pal().dim2),
            )
            .truncate()
            .selectable(false)
            .sense(Sense::empty()),
        );
    }
    if let Some(hk) = hk_text {
        let hk_clip = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 52.0, rect.top() + 2.0),
            rect.right_bottom() - Vec2::new(6.0, 28.0),
        );
        ui.painter().with_clip_rect(hk_clip).text(
            egui::pos2(rect.right() - 8.0, rect.top() + 8.0),
            Align2::RIGHT_TOP,
            format!("[{hk}]"),
            FontId::proportional(9.5),
            pal().amber,
        );
    }

    let mut hover_action = None;
    let strip_t = hover_t;
    if hovered && !matches!(pad.status, PadStatus::Error) {
        let strip_offset_y = (1.0 - strip_t) * 4.0 * glow_intensity.min(1.5);
        let strip_top = rect.bottom() - if compact { 24.0 } else { 27.0 } + strip_offset_y;
        let strip_bot = rect.bottom() - if compact { 4.0 } else { 5.0 } + strip_offset_y;
        let strip_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 8.0, strip_top),
            egui::pos2(rect.right() - 8.0, strip_bot),
        );
        let btn_gap = 3.0;
        let btn_w = ((strip_rect.width() - btn_gap * 3.0) / 4.0).max(16.0);
        let btn_h = 20.0;
        let mut bar_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(strip_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        bar_ui.spacing_mut().item_spacing.x = btn_gap;
        bar_ui.set_clip_rect(rect.shrink(3.0));

        let fade_lbl = pad_hover_chip("Fade", hover_keys.fade);
        let fade_tip = if pad.playing {
            format!("Fade out 2.0s  [Hover key: {}]", hover_keys.fade)
        } else {
            format!("Fade in 2.0s  [Hover key: {}]", hover_keys.fade)
        };
        let fade_btn = Button::new(RichText::new(fade_lbl).size(9.0).color(pal().text.gamma_multiply(strip_t.max(0.25))))
            .fill(pal().btn_bg.gamma_multiply(strip_t.max(0.25)))
            .stroke(Stroke::new(1.0, pal().line2.gamma_multiply(strip_t.max(0.25))))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(btn_w, btn_h));
        if bar_ui.add(fade_btn).on_hover_text(fade_tip).clicked() {
            hover_action = Some(HoverPadAction::Fade);
        }

        let xfd_lbl = pad_hover_chip("XFd", hover_keys.crossfade);
        let xfd_btn = Button::new(RichText::new(xfd_lbl).size(9.0).strong().color(pal().amber.gamma_multiply(strip_t.max(0.25))))
            .fill(pal().amber_chip_bg.gamma_multiply(strip_t.max(0.25)))
            .stroke(Stroke::new(1.0, pal().amber_chip_border.gamma_multiply(strip_t.max(0.25))))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(btn_w, btn_h));
        if bar_ui
            .add(xfd_btn)
            .on_hover_text(format!("Crossfade into this sound  [Hover key: {}]", hover_keys.crossfade))
            .clicked()
        {
            hover_action = Some(HoverPadAction::Crossfade);
        }

        let cut_lbl = pad_hover_chip("Cut", hover_keys.cut);
        let cut_btn = Button::new(RichText::new(cut_lbl).size(9.0).color(pal().text.gamma_multiply(strip_t.max(0.25))))
            .fill(pal().btn_bg.gamma_multiply(strip_t.max(0.25)))
            .stroke(Stroke::new(1.0, pal().line2.gamma_multiply(strip_t.max(0.25))))
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(btn_w, btn_h));
        if bar_ui
            .add(cut_btn)
            .on_hover_text(format!(
                "Cut into this sound (stops others immediately)  [Hover key: {}]",
                hover_keys.cut
            ))
            .clicked()
        {
            hover_action = Some(HoverPadAction::Cut);
        }

        let sl_short = if pad.playing { "Stop" } else { "Loop" };
        let sl_lbl = pad_hover_chip(sl_short, hover_keys.stop_loop);
        let sl_btn = if pad.playing {
            Button::new(RichText::new(sl_lbl).size(9.0).strong().color(RED_SOFT.gamma_multiply(strip_t.max(0.25))))
                .fill(RED_BG_DEEP.gamma_multiply(strip_t.max(0.25)))
                .stroke(Stroke::new(1.0, RED_BORDER_STRONG.gamma_multiply(strip_t.max(0.25))))
                .corner_radius(CornerRadius::same(5))
                .min_size(Vec2::new(btn_w, btn_h))
        } else {
            Button::new(RichText::new(sl_lbl).size(9.0).color(pal().text.gamma_multiply(strip_t.max(0.25))))
                .fill(pal().btn_bg.gamma_multiply(strip_t.max(0.25)))
                .stroke(Stroke::new(1.0, pal().line2.gamma_multiply(strip_t.max(0.25))))
                .corner_radius(CornerRadius::same(5))
                .min_size(Vec2::new(btn_w, btn_h))
        };
        let sl_tip = if pad.playing {
            format!("Stop sound  [Hover key: {}]", hover_keys.stop_loop)
        } else {
            format!("Play looping  [Hover key: {}]", hover_keys.stop_loop)
        };
        if bar_ui.add(sl_btn).on_hover_text(sl_tip).clicked() {
            hover_action = Some(HoverPadAction::StopOrLoop);
        }
    } else {
        let (foot_text, foot_color) = if pad.armed_stop {
            ("TAP AGAIN TO STOP".to_string(), RED_SOFT)
        } else {
            match pad.status {
                PadStatus::Ready => {
                    let mut label = fmt_duration(pad.duration);
                    if pad.defaults.looping {
                        label.push_str("  LOOP");
                    }
                    if pad.defaults.delay_secs > 0.05 {
                        label.push_str(&format!("  +{:.1}s", pad.defaults.delay_secs));
                    }
                    match pad.defaults.duck_role {
                        DuckRole::MusicBed => label.push_str("  BED"),
                        DuckRole::DuckOthers => label.push_str("  DUCK"),
                        DuckRole::Normal => {}
                    }
                    if (pad.defaults.gain - 1.0).abs() > 0.02 {
                        label.push_str(&format!("  {}%", (pad.defaults.gain * 100.0).round() as i32));
                    }
                    if show_tags {
                        if pad.defaults.eq.enabled {
                            label.push_str("  EQ");
                        }
                        if let Some(norm) = pad.defaults.normalize_db {
                            if norm.abs() > 0.1 {
                                label.push_str(&format!("  N{:+.1}", norm));
                            }
                        }
                        if !pad.defaults.note.trim().is_empty() {
                            label.push_str("  NOTE");
                        }
                        if !pad.defaults.bookmarks.is_empty() {
                            label.push_str(&format!("  BM{}", pad.defaults.bookmarks.len()));
                        }
                        let cat_tag = pad.defaults.category.short_tag();
                        if !cat_tag.is_empty() {
                            label.push_str(&format!("  [{cat_tag}]"));
                        }
                    }
                    (label, pal().dim)
                }
                PadStatus::Loading => ("loading".to_string(), pal().dim2),
                PadStatus::Error => ("error".to_string(), Color32::from_rgb(0xff, 0x8a, 0x96)),
            }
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
        let dot_color = lerp_color(
            match pad.status {
                PadStatus::Ready => GREEN,
                PadStatus::Loading => pal().dim2,
                PadStatus::Error => RED,
            },
            pal().amber,
            play_t,
        );
        ui.painter().with_clip_rect(rect.shrink(2.0)).circle_filled(
            rect.right_bottom() + Vec2::new(-12.0, -13.0),
            3.0 + play_t * 1.2,
            dot_color,
        );
    }

    PadCellResult {
        response,
        dropped_from,
        hovered,
        hover_action,
    }
}

fn format_key_combo(key: egui::Key, mods: egui::Modifiers) -> Option<String> {
    use egui::Key;
    let key_name = match key {
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Space => "Space",
        Key::Backspace => "Backspace",
        Key::Escape => "Escape",
        Key::Enter => "Enter",
        Key::Tab => "Tab",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        _ => return None,
    };
    let mut parts = Vec::new();
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    parts.push(key_name);
    Some(parts.join("+"))
}

fn hotkey_picker_row(
    ui: &mut Ui,
    ctx: &egui::Context,
    label: &str,
    hotkey: &mut String,
    listening: &mut bool,
    conflict: Option<&str>,
) {
    if *listening {
        let captured = ctx.input(|input| {
            if input.key_pressed(egui::Key::Escape) {
                return Some(None);
            }
            for ev in &input.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = ev
                {
                    if let Some(combo) = format_key_combo(*key, *modifiers) {
                        return Some(Some(combo));
                    }
                }
            }
            None
        });
        if let Some(res) = captured {
            *listening = false;
            if let Some(combo) = res {
                *hotkey = combo;
            }
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(Label::new(RichText::new(label).size(11.0).color(pal().dim)));
        let badge = if hotkey.trim().is_empty() {
            "None".to_string()
        } else {
            format!("[{}]", hotkey.trim())
        };
        ui.add(Label::new(
            RichText::new(badge).size(11.5).strong().color(pal().amber),
        ));
        let bind_label = if *listening {
            "Press key... (Esc)"
        } else {
            "Bind key"
        };
        if ui.add(small_button(bind_label)).clicked() {
            *listening = !*listening;
        }
        if !hotkey.trim().is_empty() && ui.add(small_button("Clear")).clicked() {
            hotkey.clear();
            *listening = false;
        }
    });
    if let Some(owner) = conflict {
        ui.add(Label::new(
            RichText::new(format!("Conflicts with {owner}"))
                .size(10.5)
                .color(RED_SOFT),
        ));
    }
}

fn modal_bounds(ctx: &egui::Context, preferred_w: f32) -> (f32, f32) {
    let vp = ctx.content_rect();
    let w = preferred_w.min((vp.width() - 32.0).max(260.0));
    let h = (vp.height() - 64.0).max(260.0);
    (w, h)
}

fn vu_meter_bar(ui: &mut Ui, id_salt: impl std::hash::Hash + std::fmt::Debug, width: f32, height: f32, peak: f32, clipping: bool) {
    let w = width.max(24.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(2), pal().input_bg);
    let raw_norm = (peak / 1.1).clamp(0.0, 1.0);
    let meter_id = ui.scope_id().with(("vu_bar", id_salt));
    let norm = anim_f_ch(ui.ctx(), meter_id, AnimChannel::Meter, raw_norm, 0.08).clamp(0.0, 1.0);
    if norm > 0.01 {
        let fill_w = (rect.width() * norm).max(2.0);
        let fill = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let col = if clipping || peak >= 0.96 {
            RED
        } else if norm >= 0.65 {
            pal().amber
        } else {
            GREEN
        };
        painter.rect_filled(fill, CornerRadius::same(2), col);
    }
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

    painter.rect_filled(track_rect, CornerRadius::same(5), pal().input_bg);
    painter.rect_stroke(
        track_rect,
        CornerRadius::same(5),
        Stroke::new(1.0, pal().line),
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
            Stroke::new(1.5, pal().line2),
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
        if active { pal().btn_hover } else { pal().btn_active },
    );
    painter.rect_stroke(
        thumb_rect,
        CornerRadius::same(5),
        Stroke::new(if active { 1.4 } else { 1.0 }, if response.dragged() { pal().amber } else { pal().line_hover }),
        StrokeKind::Inside,
    );
    response
}

fn secondary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(text).size(11.5).color(pal().text))
            .fill(pal().btn_bg)
            .stroke(Stroke::new(1.0, pal().line2))
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
            .min_size(Vec2::new(0.0, 36.0)),
    )
}

fn small_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).color(pal().text))
        .fill(pal().btn_bg)
        .stroke(Stroke::new(1.0, pal().line2))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::new(0.0, 27.0))
}

fn small_primary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(11.0).strong().color(pal().amber_dark))
        .fill(pal().amber)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::new(0.0, 27.0))
}

fn primary_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text.to_string()).size(12.0).strong().color(pal().amber_dark))
        .fill(pal().amber)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::new(0.0, 34.0))
}

fn mini_action_button(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(
        Button::new(RichText::new(text).size(11.0).color(color))
            .min_size(Vec2::new(22.0, 22.0))
            .corner_radius(CornerRadius::same(8))
            .fill(pal().btn_bg)
            .stroke(Stroke::new(1.0, pal().line)),
    )
}

fn status_chip(ui: &mut Ui, dot_color: Color32, text: &str) {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0, pal().line))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.5, dot_color);
                ui.add(Label::new(RichText::new(text).size(10.5).color(pal().dim)));
            });
        });
}

fn status_chip_with_color(ui: &mut Ui, color: Color32, text: &str) {
    Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0, pal().line))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(text).size(10.5).color(color)));
        });
}

fn amber_chip(ui: &mut Ui, text: &str) {
    let max_w = ui.available_width().max(24.0);
    Frame::new()
        .fill(pal().amber_chip_bg)
        .stroke(Stroke::new(1.0, pal().amber_chip_border))
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_max_width((max_w - 18.0).max(20.0));
            ui.add(Label::new(RichText::new(text).size(10.0).color(pal().amber)).truncate());
        });
}

fn centered_message(ui: &mut Ui, title: &str, body: &str) {
    ui.add_space(28.0);
    ui.vertical_centered(|ui| {
        ui.add(Label::new(
            RichText::new(title).strong().size(15.0).color(pal().text),
        ));
        ui.add_space(4.0);
        ui.add(
            Label::new(RichText::new(body).size(12.0).color(pal().dim)).wrap(),
        );
    });
}

fn brand_logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), pal().amber);
    let bars = [(7.0, 10.0, 3.0, 8.0), (12.5, 6.0, 3.0, 16.0), (18.0, 12.0, 3.0, 6.0)];
    for (x, y, w, h) in bars {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + Vec2::new(x, y), Vec2::new(w, h)),
            CornerRadius::same(1),
            pal().amber_dark,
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

fn apply_theme_config(ctx: &egui::Context, cfg: &ThemeConfig) {
    let resolved = cfg.resolve();
    set_ui_palette(&resolved);
    let p = pal();
    let radius = CornerRadius::same(theme::RADIUS_CONTROL);
    let mut visuals = if p.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.panel;
    visuals.window_stroke = Stroke::new(1.0, p.line2);
    visuals.window_corner_radius = CornerRadius::same(theme::RADIUS_PANEL);
    visuals.menu_corner_radius = CornerRadius::same(theme::RADIUS_CARD);
    visuals.extreme_bg_color = p.input_bg;
    visuals.faint_bg_color = p.panel2;
    visuals.error_fg_color = RED;
    visuals.warn_fg_color = p.amber;
    visuals.hyperlink_color = p.amber;
    visuals.selection.bg_fill = p.accent_selection;
    visuals.selection.stroke = Stroke::new(1.0, p.amber);

    visuals.widgets.noninteractive.bg_fill = p.panel;
    visuals.widgets.noninteractive.weak_bg_fill = p.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.noninteractive.corner_radius = radius;

    let inactive_stroke = if cfg.preset == ThemePreset::HighContrastStage && cfg.custom_panel.is_none() {
        Stroke::new(1.5, p.amber)
    } else {
        Stroke::new(1.0, p.line2)
    };
    visuals.widgets.inactive.bg_fill = p.btn_bg;
    visuals.widgets.inactive.weak_bg_fill = p.btn_bg;
    visuals.widgets.inactive.bg_stroke = inactive_stroke;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = p.btn_hover;
    visuals.widgets.hovered.weak_bg_fill = p.btn_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.line_hover);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = p.btn_active;
    visuals.widgets.active.weak_bg_fill = p.btn_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.amber);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.active.corner_radius = radius;

    visuals.widgets.open.bg_fill = p.btn_hover;
    visuals.widgets.open.weak_bg_fill = p.btn_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, p.line2);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.open.corner_radius = radius;

    ctx.set_visuals(visuals);
}

fn configure_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "material_icons_round".to_owned(),
        egui::FontData::from_static(icons::MATERIAL_ICONS_ROUND_OTF).into(),
    );
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        prop.push("material_icons_round".to_owned());
    }
    if let Some(mono) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        mono.push("material_icons_round".to_owned());
    }
    ctx.set_fonts(fonts);

    apply_theme_config(ctx, &ThemeConfig::default());
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 7.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.window_margin = Margin::same(16);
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
        .map(|scene| {
            format!(
                "{}:{}:{}:{}:{}",
                scene.id,
                scene.name,
                scene.hotkey.as_deref().unwrap_or(""),
                scene.note,
                scene.tracks.join(",")
            )
        })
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
    if !seconds.is_finite() {
        return "0:00".to_string();
    }
    let s = seconds.max(0.0);
    if s < 10.0 && s > 0.0 && s.fract() != 0.0 {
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
