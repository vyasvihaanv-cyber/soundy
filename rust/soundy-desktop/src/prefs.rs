//! Per-user desktop preferences (master volume, selected scene, audio devices,
//! fade defaults, pairing security, tray behavior and saved show profiles),
//! stored as JSON next to the platform's application config.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use soundy_core::{EqSettings, MixerPermission, ThemeConfig, ThemePreset};

const ALL_SOUNDS: &str = "__all__";

fn default_master() -> f32 {
    0.8
}

fn default_stop_fade() -> f32 {
    0.4
}

fn default_panic_fade() -> f32 {
    0.6
}

fn default_crossfade() -> f32 {
    1.5
}

fn default_true() -> bool {
    true
}

fn default_anim_speed() -> f32 {
    1.0
}

fn default_swipe_threshold() -> f32 {
    160.0
}

fn default_swipe_cooldown_ms() -> u32 {
    450
}

fn default_swipe_reset_ms() -> u32 {
    240
}

fn default_anim_intensity() -> f32 {
    1.0
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AnimationStyle {
    Crisp,
    #[default]
    Smooth,
    Expressive,
    Minimal,
}

impl AnimationStyle {
    pub const ALL: [AnimationStyle; 4] = [
        AnimationStyle::Crisp,
        AnimationStyle::Smooth,
        AnimationStyle::Expressive,
        AnimationStyle::Minimal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AnimationStyle::Crisp => "Crisp",
            AnimationStyle::Smooth => "Smooth",
            AnimationStyle::Expressive => "Expressive",
            AnimationStyle::Minimal => "Minimal",
        }
    }

    pub fn duration_scale(self) -> f32 {
        match self {
            AnimationStyle::Crisp => 0.65,
            AnimationStyle::Smooth => 1.0,
            AnimationStyle::Expressive => 1.3,
            AnimationStyle::Minimal => 0.75,
        }
    }

    pub fn intensity_scale(self) -> f32 {
        match self {
            AnimationStyle::Crisp => 0.75,
            AnimationStyle::Smooth => 1.0,
            AnimationStyle::Expressive => 1.45,
            AnimationStyle::Minimal => 0.4,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct ShortcutMap {
    pub next_scene: String,
    pub prev_scene: String,
    pub crossfade_next: String,
    pub panic: String,
    pub import_zip: String,
    pub new_scene: String,
    pub refresh_library: String,
    pub toggle_live_lock: String,
    pub cue_go: String,
    pub hover_fade: String,
    pub hover_crossfade: String,
    pub hover_cut: String,
    pub hover_stop_loop: String,
}

impl Default for ShortcutMap {
    fn default() -> Self {
        Self {
            next_scene: "Space".to_string(),
            prev_scene: "Backspace".to_string(),
            crossfade_next: "Ctrl+Space".to_string(),
            panic: "Escape".to_string(),
            import_zip: "Ctrl+O".to_string(),
            new_scene: "Ctrl+N".to_string(),
            refresh_library: "F5".to_string(),
            toggle_live_lock: "Ctrl+L".to_string(),
            cue_go: "Enter".to_string(),
            hover_fade: "F".to_string(),
            hover_crossfade: "X".to_string(),
            hover_cut: "C".to_string(),
            hover_stop_loop: "S".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MidiSourceKind {
    Cc,
    Note,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MidiTarget {
    MasterGain,
    NextScene,
    PrevScene,
    CrossfadeNext,
    Panic,
    StopAll,
    Scene { id: String },
    TrackToggle { id: String },
    TrackFadeOut { id: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MidiBinding {
    pub channel: u8,
    pub source_kind: MidiSourceKind,
    pub code: u8,
    pub target: MidiTarget,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct ShowProfile {
    pub name: String,
    pub path: String,
    pub main_device: Option<String>,
    pub cue_device: Option<String>,
    pub theme_preset: ThemePreset,
}

impl Default for ShowProfile {
    fn default() -> Self {
        Self {
            name: String::new(),
            path: String::new(),
            main_device: None,
            cue_device: None,
            theme_preset: ThemePreset::AmberStage,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SavedVoice {
    pub track_id: String,
    pub gain: f32,
    pub looping: bool,
    pub muted: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SessionSnapshot {
    pub dirty: bool,
    pub master: f32,
    pub scene_id: Option<String>,
    pub playing: Vec<SavedVoice>,
}

impl SessionSnapshot {
    pub fn load_unclean() -> Option<Self> {
        let path = session_path()?;
        let raw = std::fs::read_to_string(&path).ok()?;
        let snap: Self = serde_json::from_str(&raw).ok()?;
        if snap.dirty && (!snap.playing.is_empty() || snap.scene_id.is_some()) {
            Some(snap)
        } else {
            None
        }
    }

    pub fn save(&self) {
        let Some(path) = session_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn mark_clean() {
        let snap = SessionSnapshot {
            dirty: false,
            ..Default::default()
        };
        snap.save();
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct MasterDspConfig {
    pub eq: EqSettings,
    pub limiter_enabled: bool,
    pub limiter_ceiling_db: f32,
}

impl Default for MasterDspConfig {
    fn default() -> Self {
        Self {
            eq: EqSettings::default(),
            limiter_enabled: true,
            limiter_ceiling_db: -0.5,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PadDensity {
    Compact,
    #[default]
    Standard,
    Expanded,
}

impl PadDensity {
    pub const ALL: [PadDensity; 3] = [
        PadDensity::Compact,
        PadDensity::Standard,
        PadDensity::Expanded,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PadDensity::Compact => "Compact",
            PadDensity::Standard => "Standard",
            PadDensity::Expanded => "Expanded",
        }
    }

    pub fn pad_height(self) -> f32 {
        match self {
            PadDensity::Compact => 68.0,
            PadDensity::Standard => 84.0,
            PadDensity::Expanded => 104.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct PadGridPrefs {
    pub density: PadDensity,
    /// `0` = Auto-fit by window width; `2..=8` = fixed column count.
    pub columns: u8,
    pub card_scale: f32,
    pub show_tags: bool,
}

impl Default for PadGridPrefs {
    fn default() -> Self {
        Self {
            density: PadDensity::Standard,
            columns: 0,
            card_scale: 1.0,
            show_tags: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GestureAction {
    #[default]
    None,
    NextScene,
    PrevScene,
    CrossfadeNext,
    Panic,
    StopAll,
    ToggleLiveLock,
    ZoomInGrid,
    ZoomOutGrid,
}

impl GestureAction {
    pub const ALL: [GestureAction; 9] = [
        GestureAction::None,
        GestureAction::NextScene,
        GestureAction::PrevScene,
        GestureAction::CrossfadeNext,
        GestureAction::Panic,
        GestureAction::StopAll,
        GestureAction::ToggleLiveLock,
        GestureAction::ZoomInGrid,
        GestureAction::ZoomOutGrid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GestureAction::None => "Disabled",
            GestureAction::NextScene => "Next Scene",
            GestureAction::PrevScene => "Previous Scene",
            GestureAction::CrossfadeNext => "Crossfade Next Scene",
            GestureAction::Panic => "Panic (Fade All)",
            GestureAction::StopAll => "Stop All Sounds",
            GestureAction::ToggleLiveLock => "Toggle Live Lock",
            GestureAction::ZoomInGrid => "Zoom In Pad Grid",
            GestureAction::ZoomOutGrid => "Zoom Out Pad Grid",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct GestureMap {
    pub swipe_left: GestureAction,
    pub swipe_right: GestureAction,
    pub overscroll_down: GestureAction,
    pub overscroll_up: GestureAction,
    pub pinch_zoom_grid: bool,
    pub horiz_swipe_threshold: f32,
}

impl Default for GestureMap {
    fn default() -> Self {
        Self {
            swipe_left: GestureAction::NextScene,
            swipe_right: GestureAction::PrevScene,
            overscroll_down: GestureAction::NextScene,
            overscroll_up: GestureAction::PrevScene,
            pinch_zoom_grid: true,
            horiz_swipe_threshold: 140.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct PreShowCheckItem {
    pub label: String,
    pub checked: bool,
}

pub fn default_pre_show_checklist() -> Vec<PreShowCheckItem> {
    vec![
        PreShowCheckItem {
            label: "Test Main speaker output chime".to_string(),
            checked: false,
        },
        PreShowCheckItem {
            label: "Verify Headphone Cue (PFL) monitoring".to_string(),
            checked: false,
        },
        PreShowCheckItem {
            label: "Run automated library Loudness & Integrity scan".to_string(),
            checked: false,
        },
        PreShowCheckItem {
            label: "Verify Phone / WebUI / Bluetooth remote mixer link".to_string(),
            checked: false,
        },
        PreShowCheckItem {
            label: "Enable Live Lock (Ctrl+L) before doors open".to_string(),
            checked: false,
        },
    ]
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Prefs {
    #[serde(default = "default_master")]
    pub master: f32,
    /// `None` = never saved; `Some("__all__")` = All sounds; otherwise scene id.
    pub scene_id: Option<String>,
    pub main_device: Option<String>,
    pub cue_device: Option<String>,
    #[serde(default = "default_stop_fade")]
    pub stop_all_fade: f32,
    #[serde(default = "default_panic_fade")]
    pub panic_fade: f32,
    #[serde(default = "default_crossfade")]
    pub crossfade_secs: f32,
    #[serde(default)]
    pub live_lock: bool,
    #[serde(default = "default_true")]
    pub allow_overlap: bool,
    #[serde(default)]
    pub double_tap_stop: bool,
    #[serde(default)]
    pub script_pdf_path: Option<String>,
    #[serde(default)]
    pub shortcuts: ShortcutMap,
    #[serde(default)]
    pub midi_bindings: Vec<MidiBinding>,
    #[serde(default)]
    pub theme_preset: ThemePreset,
    #[serde(default)]
    pub custom_accent: Option<[u8; 3]>,
    #[serde(default)]
    pub custom_bg: Option<[u8; 3]>,
    #[serde(default)]
    pub custom_panel: Option<[u8; 3]>,
    #[serde(default)]
    pub shows: Vec<ShowProfile>,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub pairing_pin: String,
    #[serde(default)]
    pub mixer_permission: MixerPermission,
    #[serde(default = "default_true")]
    pub smooth_animations: bool,
    #[serde(default)]
    pub animation_style: AnimationStyle,
    #[serde(default = "default_anim_speed")]
    pub animation_speed: f32,
    #[serde(default = "default_anim_intensity")]
    pub animation_intensity: f32,
    #[serde(default = "default_true")]
    pub anim_hover_cards: bool,
    #[serde(default = "default_true")]
    pub anim_meters: bool,
    #[serde(default = "default_true")]
    pub anim_toasts_overlays: bool,
    #[serde(default = "default_true")]
    pub scroll_scene_swipe: bool,
    #[serde(default = "default_swipe_threshold")]
    pub scroll_swipe_threshold: f32,
    #[serde(default = "default_swipe_cooldown_ms")]
    pub scroll_swipe_cooldown_ms: u32,
    #[serde(default = "default_swipe_reset_ms")]
    pub scroll_swipe_reset_ms: u32,
    #[serde(default)]
    pub scroll_swipe_invert: bool,
    #[serde(default)]
    pub master_dsp: MasterDspConfig,
    #[serde(default)]
    pub pad_grid: PadGridPrefs,
    #[serde(default)]
    pub gestures: GestureMap,
    #[serde(default = "default_pre_show_checklist")]
    pub pre_show_checklist: Vec<PreShowCheckItem>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            master: default_master(),
            scene_id: None,
            main_device: None,
            cue_device: None,
            stop_all_fade: default_stop_fade(),
            panic_fade: default_panic_fade(),
            crossfade_secs: default_crossfade(),
            live_lock: false,
            allow_overlap: true,
            double_tap_stop: false,
            script_pdf_path: None,
            shortcuts: ShortcutMap::default(),
            midi_bindings: Vec::new(),
            theme_preset: ThemePreset::AmberStage,
            custom_accent: None,
            custom_bg: None,
            custom_panel: None,
            shows: Vec::new(),
            minimize_to_tray: true,
            pairing_pin: String::new(),
            mixer_permission: MixerPermission::Full,
            smooth_animations: true,
            animation_style: AnimationStyle::Smooth,
            animation_speed: default_anim_speed(),
            animation_intensity: default_anim_intensity(),
            anim_hover_cards: true,
            anim_meters: true,
            anim_toasts_overlays: true,
            scroll_scene_swipe: true,
            scroll_swipe_threshold: default_swipe_threshold(),
            scroll_swipe_cooldown_ms: default_swipe_cooldown_ms(),
            scroll_swipe_reset_ms: default_swipe_reset_ms(),
            scroll_swipe_invert: false,
            master_dsp: MasterDspConfig::default(),
            pad_grid: PadGridPrefs::default(),
            gestures: GestureMap::default(),
            pre_show_checklist: default_pre_show_checklist(),
        }
    }
}

impl Prefs {
    pub fn load() -> Self {
        let Some(path) = prefs_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut prefs: Prefs = serde_json::from_str(&raw).unwrap_or_default();
        if !prefs.master.is_finite() {
            prefs.master = default_master();
        }
        prefs.master = prefs.master.clamp(0.0, 1.0);
        if !prefs.stop_all_fade.is_finite() {
            prefs.stop_all_fade = default_stop_fade();
        }
        prefs.stop_all_fade = prefs.stop_all_fade.clamp(0.0, 10.0);
        if !prefs.panic_fade.is_finite() {
            prefs.panic_fade = default_panic_fade();
        }
        prefs.panic_fade = prefs.panic_fade.clamp(0.0, 10.0);
        if !prefs.crossfade_secs.is_finite() {
            prefs.crossfade_secs = default_crossfade();
        }
        prefs.crossfade_secs = prefs.crossfade_secs.clamp(0.1, 10.0);
        if !prefs.animation_speed.is_finite() {
            prefs.animation_speed = default_anim_speed();
        }
        prefs.animation_speed = prefs.animation_speed.clamp(0.35, 3.0);
        if !prefs.animation_intensity.is_finite() {
            prefs.animation_intensity = default_anim_intensity();
        }
        prefs.animation_intensity = prefs.animation_intensity.clamp(0.2, 2.0);
        if !prefs.scroll_swipe_threshold.is_finite() {
            prefs.scroll_swipe_threshold = default_swipe_threshold();
        }
        prefs.scroll_swipe_threshold = prefs.scroll_swipe_threshold.clamp(40.0, 600.0);
        prefs.scroll_swipe_cooldown_ms = prefs.scroll_swipe_cooldown_ms.clamp(150, 1500);
        prefs.scroll_swipe_reset_ms = prefs.scroll_swipe_reset_ms.clamp(100, 800);
        prefs.master_dsp.eq = prefs.master_dsp.eq.normalized();
        if !prefs.master_dsp.limiter_ceiling_db.is_finite() {
            prefs.master_dsp.limiter_ceiling_db = -0.5;
        }
        prefs.master_dsp.limiter_ceiling_db = prefs.master_dsp.limiter_ceiling_db.clamp(-6.0, -0.1);
        if prefs.pad_grid.columns > 8 {
            prefs.pad_grid.columns = 8;
        }
        if !prefs.pad_grid.card_scale.is_finite() {
            prefs.pad_grid.card_scale = 1.0;
        }
        prefs.pad_grid.card_scale = prefs.pad_grid.card_scale.clamp(0.75, 1.5);
        if !prefs.gestures.horiz_swipe_threshold.is_finite() {
            prefs.gestures.horiz_swipe_threshold = 140.0;
        }
        prefs.gestures.horiz_swipe_threshold = prefs.gestures.horiz_swipe_threshold.clamp(60.0, 400.0);
        prefs
    }

    pub fn save(&self) {
        let Some(path) = prefs_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn saved_scene(&self) -> Option<Option<String>> {
        match self.scene_id.as_deref() {
            None => None,
            Some(ALL_SOUNDS) => Some(None),
            Some(id) => Some(Some(id.to_string())),
        }
    }

    pub fn set_scene(&mut self, scene_id: Option<&str>) {
        self.scene_id = Some(match scene_id {
            Some(id) => id.to_string(),
            None => ALL_SOUNDS.to_string(),
        });
    }

    pub fn theme_config(&self) -> ThemeConfig {
        ThemeConfig {
            preset: self.theme_preset,
            custom_accent: self.custom_accent,
            custom_bg: self.custom_bg,
            custom_panel: self.custom_panel,
        }
    }

    pub fn register_show(&mut self, name: impl Into<String>, path: impl Into<String>) {
        let path_str = path.into();
        let name_str = name.into();
        let existing = self
            .shows
            .iter()
            .find(|s| s.path.eq_ignore_ascii_case(&path_str))
            .cloned();
        self.shows.retain(|s| !s.path.eq_ignore_ascii_case(&path_str));
        self.shows.insert(
            0,
            ShowProfile {
                name: name_str,
                path: path_str,
                main_device: existing.as_ref().and_then(|e| e.main_device.clone()),
                cue_device: existing.as_ref().and_then(|e| e.cue_device.clone()),
                theme_preset: existing
                    .as_ref()
                    .map(|e| e.theme_preset)
                    .unwrap_or(self.theme_preset),
            },
        );
        self.shows.truncate(12);
    }

    pub fn save_current_venue_profile(&mut self, name: impl Into<String>, path: impl Into<String>) {
        let path_str = path.into();
        let name_str = name.into();
        self.shows.retain(|s| !s.path.eq_ignore_ascii_case(&path_str));
        self.shows.insert(
            0,
            ShowProfile {
                name: name_str,
                path: path_str,
                main_device: self.main_device.clone(),
                cue_device: self.cue_device.clone(),
                theme_preset: self.theme_preset,
            },
        );
        self.shows.truncate(12);
    }
}

fn session_path() -> Option<PathBuf> {
    let mut p = prefs_path()?;
    p.set_file_name("session.json");
    Some(p)
}

fn prefs_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("SOUNDY_CONFIG_DIR") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir).join("desktop.json"));
        }
    }
    if cfg!(target_os = "windows") {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return Some(PathBuf::from(appdata).join("Soundy").join("desktop.json"));
            }
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Some(PathBuf::from(xdg).join("soundy").join("desktop.json"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return Some(
                PathBuf::from(home)
                    .join(".config")
                    .join("soundy")
                    .join("desktop.json"),
            );
        }
    }
    Some(PathBuf::from(".soundy-desktop.json"))
}

#[cfg(test)]
mod tests {
    use super::ShortcutMap;

    #[test]
    fn shortcut_map_has_hover_action_defaults_and_deserializes_legacy_json() {
        let def = ShortcutMap::default();
        assert_eq!(def.hover_fade, "F");
        assert_eq!(def.hover_crossfade, "X");
        assert_eq!(def.hover_cut, "C");
        assert_eq!(def.hover_stop_loop, "S");

        let legacy: ShortcutMap =
            serde_json::from_str(r#"{"next_scene":"N","panic":"Escape"}"#).unwrap();
        assert_eq!(legacy.next_scene, "N");
        assert_eq!(legacy.hover_crossfade, "X");
        assert_eq!(legacy.hover_fade, "F");
    }

    #[test]
    fn prefs_animation_and_swipe_defaults_deserialize_cleanly() {
        let legacy: super::Prefs = serde_json::from_str(r#"{"master":0.75}"#).unwrap();
        assert_eq!(legacy.master, 0.75);
        assert!(legacy.smooth_animations);
        assert!((legacy.animation_speed - 1.0).abs() < 0.001);
        assert!(legacy.scroll_scene_swipe);
        assert!((legacy.scroll_swipe_threshold - 160.0).abs() < 0.001);
        assert_eq!(legacy.animation_style, super::AnimationStyle::Smooth);
        assert!((legacy.animation_intensity - 1.0).abs() < 0.001);
        assert!(legacy.anim_hover_cards);
        assert!(legacy.anim_meters);
        assert!(legacy.anim_toasts_overlays);
        assert_eq!(legacy.scroll_swipe_cooldown_ms, 450);
        assert_eq!(legacy.scroll_swipe_reset_ms, 240);
        assert!(!legacy.scroll_swipe_invert);
        assert!(legacy.master_dsp.limiter_enabled);
        assert_eq!(legacy.pad_grid.density, super::PadDensity::Standard);
        assert_eq!(legacy.gestures.swipe_left, super::GestureAction::NextScene);
        assert_eq!(legacy.gestures.swipe_right, super::GestureAction::PrevScene);
        assert_eq!(legacy.pre_show_checklist.len(), 5);
        assert!(legacy.allow_overlap);
    }
}
