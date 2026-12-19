//! Per-sound custom order and default playback settings stored in
//! `<library>/.soundy/tracks.json`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scenes::valid_track_id;
use crate::Result;

const TRACK_FILE_VERSION: u32 = 1;

fn default_gain() -> f32 {
    1.0
}

fn default_fade_in() -> f32 {
    0.01
}

fn default_fade_out() -> f32 {
    0.08
}

fn default_duck_depth() -> f32 {
    0.25
}

/// Auto-ducking behavior when foreground voice/SFX cues trigger.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DuckRole {
    #[default]
    Normal,
    MusicBed,
    DuckOthers,
}

pub fn clean_hotkey(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clipped: String = trimmed.chars().take(24).collect();
    Some(clipped)
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PadCategory {
    #[default]
    Default,
    Music,
    Sfx,
    Ambience,
    Voice,
}

impl PadCategory {
    pub fn short_tag(self) -> &'static str {
        match self {
            PadCategory::Default => "",
            PadCategory::Music => "MUS",
            PadCategory::Sfx => "SFX",
            PadCategory::Ambience => "AMB",
            PadCategory::Voice => "VOX",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct EqSettings {
    pub enabled: bool,
    pub low_db: f32,
    pub mid_db: f32,
    pub high_db: f32,
}

impl EqSettings {
    pub fn normalized(self) -> Self {
        let clamp_db = |v: f32| if v.is_finite() { v.clamp(-12.0, 12.0) } else { 0.0 };
        Self {
            enabled: self.enabled,
            low_db: clamp_db(self.low_db),
            mid_db: clamp_db(self.mid_db),
            high_db: clamp_db(self.high_db),
        }
    }

    pub fn is_flat(&self) -> bool {
        !self.enabled
            || (self.low_db.abs() < 0.05 && self.mid_db.abs() < 0.05 && self.high_db.abs() < 0.05)
    }
}

fn is_flat_eq(eq: &EqSettings) -> bool {
    !eq.enabled && eq.low_db.abs() < 0.01 && eq.mid_db.abs() < 0.01 && eq.high_db.abs() < 0.01
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct TrackBookmark {
    pub time_secs: f32,
    pub label: String,
}

impl TrackBookmark {
    pub fn clean(self) -> Option<Self> {
        let label = self.label.trim().chars().take(60).collect::<String>();
        if !self.time_secs.is_finite() || self.time_secs < 0.0 {
            return None;
        }
        Some(Self {
            time_secs: self.time_secs.clamp(0.0, 86_400.0),
            label: if label.is_empty() {
                "Cue".to_string()
            } else {
                label
            },
        })
    }
}

/// Per-sound playback defaults applied when triggering a pad.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackDefaults {
    #[serde(default = "default_gain")]
    pub gain: f32,
    #[serde(default)]
    pub looping: bool,
    #[serde(default = "default_fade_in")]
    pub fade_in: f32,
    #[serde(default = "default_fade_out")]
    pub fade_out: f32,
    #[serde(default)]
    pub delay_secs: f32,
    #[serde(default)]
    pub duck_role: DuckRole,
    #[serde(default = "default_duck_depth")]
    pub duck_depth: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    #[serde(default)]
    pub category: PadCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "is_flat_eq")]
    pub eq: EqSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize_db: Option<f32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<TrackBookmark>,
}

impl Default for TrackDefaults {
    fn default() -> Self {
        Self {
            gain: default_gain(),
            looping: false,
            fade_in: default_fade_in(),
            fade_out: default_fade_out(),
            delay_secs: 0.0,
            duck_role: DuckRole::Normal,
            duck_depth: default_duck_depth(),
            hotkey: None,
            category: PadCategory::Default,
            color: None,
            eq: EqSettings::default(),
            normalize_db: None,
            note: String::new(),
            bookmarks: Vec::new(),
        }
    }
}

impl TrackDefaults {
    pub fn normalized(&self) -> Self {
        let gain = if self.gain.is_finite() {
            self.gain.clamp(0.0, 1.5)
        } else {
            1.0
        };
        let fade_in = if self.fade_in.is_finite() {
            self.fade_in.clamp(0.0, 10.0)
        } else {
            0.01
        };
        let fade_out = if self.fade_out.is_finite() {
            self.fade_out.clamp(0.0, 10.0)
        } else {
            0.08
        };
        let delay_secs = if self.delay_secs.is_finite() {
            self.delay_secs.clamp(0.0, 30.0)
        } else {
            0.0
        };
        let duck_depth = if self.duck_depth.is_finite() {
            self.duck_depth.clamp(0.05, 1.0)
        } else {
            0.25
        };
        let normalize_db = self
            .normalize_db
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(-18.0, 12.0));
        let mut bookmarks: Vec<TrackBookmark> = self
            .bookmarks
            .iter()
            .cloned()
            .filter_map(TrackBookmark::clean)
            .collect();
        bookmarks.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
        bookmarks.truncate(32);
        let note = self.note.trim().chars().take(400).collect();
        Self {
            gain,
            looping: self.looping,
            fade_in,
            fade_out,
            delay_secs,
            duck_role: self.duck_role,
            duck_depth,
            hotkey: self.hotkey.as_deref().and_then(clean_hotkey),
            category: self.category,
            color: self.color,
            eq: self.eq.normalized(),
            normalize_db,
            note,
            bookmarks,
        }
    }

    pub fn is_default(&self) -> bool {
        (self.gain - 1.0).abs() < 0.001
            && !self.looping
            && (self.fade_in - 0.01).abs() < 0.001
            && (self.fade_out - 0.08).abs() < 0.001
            && self.delay_secs <= 0.001
            && self.duck_role == DuckRole::Normal
            && (self.duck_depth - 0.25).abs() < 0.001
            && self.hotkey.is_none()
            && self.category == PadCategory::Default
            && self.color.is_none()
            && is_flat_eq(&self.eq)
            && self.normalize_db.is_none()
            && self.note.trim().is_empty()
            && self.bookmarks.is_empty()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackConfig {
    #[serde(default)]
    pub order: Vec<String>,
    #[serde(default)]
    pub settings: HashMap<String, TrackDefaults>,
}

#[derive(Clone, Debug, Default)]
pub struct TrackConfigStore {
    dir: PathBuf,
    file: PathBuf,
    config: TrackConfig,
}

impl TrackConfigStore {
    pub fn new(library_dir: impl AsRef<Path>) -> Self {
        let dir = library_dir.as_ref().join(".soundy");
        let file = dir.join("tracks.json");
        Self {
            dir,
            file,
            config: TrackConfig::default(),
        }
    }

    pub fn load(&mut self) -> &TrackConfig {
        let parsed = fs::read_to_string(&self.file)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        self.config = match parsed {
            Some(value) => parse_config(&value),
            None => TrackConfig::default(),
        };
        &self.config
    }

    pub fn config(&self) -> TrackConfig {
        self.config.clone()
    }

    pub fn set_order(&mut self, order: Vec<String>) -> Result<TrackConfig> {
        self.config.order = clean_order(&order);
        self.save()?;
        Ok(self.config.clone())
    }

    pub fn set_settings(&mut self, track_id: &str, defaults: TrackDefaults) -> Result<TrackConfig> {
        if !valid_track_id(track_id) {
            return Ok(self.config.clone());
        }
        let norm = defaults.normalized();
        if norm.is_default() {
            self.config.settings.remove(track_id);
        } else {
            self.config.settings.insert(track_id.to_string(), norm);
        }
        self.save()?;
        Ok(self.config.clone())
    }

    pub fn rename_track_id(&mut self, old_id: &str, new_id: &str) -> Result<bool> {
        if old_id == new_id || !valid_track_id(new_id) {
            return Ok(false);
        }
        let mut changed = false;
        let mut next_order = Vec::with_capacity(self.config.order.len());
        let mut seen = HashSet::new();
        for id in &self.config.order {
            let mapped = if id == old_id {
                changed = true;
                new_id.to_string()
            } else {
                id.clone()
            };
            if seen.insert(mapped.clone()) {
                next_order.push(mapped);
            }
        }
        if changed {
            self.config.order = next_order;
        }
        if let Some(settings) = self.config.settings.remove(old_id) {
            self.config
                .settings
                .entry(new_id.to_string())
                .or_insert(settings);
            changed = true;
        }
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn remove_track(&mut self, track_id: &str) -> Result<bool> {
        let len_before = self.config.order.len();
        self.config.order.retain(|id| id != track_id);
        let removed_order = self.config.order.len() != len_before;
        let removed_settings = self.config.settings.remove(track_id).is_some();
        if removed_order || removed_settings {
            self.save()?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let body = serde_json::json!({
            "version": TRACK_FILE_VERSION,
            "order": self.config.order,
            "settings": self.config.settings,
        });
        let text = format!("{}\n", serde_json::to_string_pretty(&body)?);
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &self.file)?;
        Ok(())
    }
}

fn clean_order(input: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in input {
        if valid_track_id(id) && seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
}

fn parse_config(value: &Value) -> TrackConfig {
    let order = value
        .get("order")
        .and_then(Value::as_array)
        .map(|items| {
            let ids: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            clean_order(&ids)
        })
        .unwrap_or_default();

    let mut settings = HashMap::new();
    if let Some(map) = value.get("settings").and_then(Value::as_object) {
        for (id, raw) in map {
            if !valid_track_id(id) {
                continue;
            }
            if let Ok(parsed) = serde_json::from_value::<TrackDefaults>(raw.clone()) {
                let norm = parsed.normalized();
                if !norm.is_default() {
                    settings.insert(id.clone(), norm);
                }
            }
        }
    }

    TrackConfig { order, settings }
}

fn is_forbidden_char(ch: char) -> bool {
    matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (ch as u32) <= 0x1f
}

fn is_windows_reserved(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "con" | "prn" | "aux" | "nul" => true,
        _ => {
            let bytes = lower.as_bytes();
            bytes.len() == 4
                && (lower.starts_with("com") || lower.starts_with("lpt"))
                && (b'1'..=b'9').contains(&bytes[3])
        }
    }
}

fn clean_file_stem(raw: &str, ext: &str) -> std::result::Result<String, String> {
    let mut trimmed = raw.trim().to_string();
    if !ext.is_empty() {
        let suffix = format!(".{}", ext.to_ascii_lowercase());
        if trimmed.to_ascii_lowercase().ends_with(&suffix) {
            trimmed.truncate(trimmed.len() - suffix.len());
        }
    }
    let cleaned: String = trimmed
        .chars()
        .map(|ch| if is_forbidden_char(ch) { ' ' } else { ch })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let stripped = collapsed.trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    if stripped.is_empty() {
        return Err("Sound name cannot be empty".to_string());
    }
    if is_windows_reserved(&stripped) {
        return Err(format!("\"{stripped}\" is a reserved file name"));
    }
    let capped: String = stripped.chars().take(100).collect();
    let final_stem = capped.trim_end_matches(['.', ' ']).to_string();
    if final_stem.is_empty() {
        return Err("Sound name cannot be empty".to_string());
    }
    if is_windows_reserved(&final_stem) {
        return Err(format!("\"{final_stem}\" is a reserved file name"));
    }
    Ok(final_stem)
}

fn clean_folder_rel(raw: &str) -> std::result::Result<String, String> {
    let normalized = raw.replace('\\', "/");
    let mut segments = Vec::new();
    for part in normalized.split('/') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "." || trimmed == ".." || (trimmed.len() == 2 && trimmed.as_bytes()[1] == b':') {
            return Err("Invalid folder path".to_string());
        }
        if trimmed.starts_with('.') {
            return Err("Folder names cannot start with '.'".to_string());
        }
        if trimmed.chars().any(is_forbidden_char) {
            return Err("Folder name contains invalid characters".to_string());
        }
        let clean = trimmed.trim_end_matches(['.', ' ']).to_string();
        if clean.is_empty() || is_windows_reserved(&clean) {
            return Err("Invalid folder name".to_string());
        }
        segments.push(clean);
    }
    if segments.len() > 8 {
        return Err("Folder nesting is too deep".to_string());
    }
    Ok(segments.join("/"))
}

/// Validates and builds the destination library-relative path for renaming or
/// moving an audio track while keeping its original extension.
pub fn build_target_rel(
    current_rel: &str,
    ext: &str,
    new_name: Option<&str>,
    new_folder: Option<&str>,
) -> std::result::Result<String, String> {
    let (cur_folder, cur_file) = match current_rel.rfind('/') {
        Some(idx) => (&current_rel[..idx], &current_rel[idx + 1..]),
        None => ("", current_rel),
    };
    let cur_stem = match cur_file.rfind('.') {
        Some(idx) => &cur_file[..idx],
        None => cur_file,
    };
    let stem = match new_name {
        Some(name) => clean_file_stem(name, ext)?,
        None => cur_stem.to_string(),
    };
    let folder = match new_folder {
        Some(folder) => clean_folder_rel(folder)?,
        None => cur_folder.to_string(),
    };
    let file_name = if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    };
    Ok(if folder.is_empty() {
        file_name
    } else {
        format!("{folder}/{file_name}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random_hex;

    #[test]
    fn builds_safe_target_paths() {
        assert_eq!(
            build_target_rel("Doors/Creak.wav", "wav", Some("Heavy Door.wav"), None).unwrap(),
            "Doors/Heavy Door.wav"
        );
        assert_eq!(
            build_target_rel("Doors/Creak.wav", "wav", None, Some("")).unwrap(),
            "Creak.wav"
        );
        assert_eq!(
            build_target_rel("Creak.mp3", "mp3", Some("Thunder"), Some("Act 1\\Weather")).unwrap(),
            "Act 1/Weather/Thunder.mp3"
        );
        assert!(build_target_rel("Creak.wav", "wav", Some("   "), None).is_err());
        assert!(build_target_rel("Creak.wav", "wav", None, Some("../escape")).is_err());
        assert!(build_target_rel("Creak.wav", "wav", Some("CON"), None).is_err());
    }

    #[test]
    fn persists_renames_and_cleans_track_config() {
        let lib = std::env::temp_dir().join(format!("soundy-tcfg-{}", random_hex(4)));
        let _ = fs::remove_dir_all(&lib);
        fs::create_dir_all(&lib).unwrap();

        let mut store = TrackConfigStore::new(&lib);
        store.set_order(vec!["0123456789ab".into(), "bad".into(), "ffffffffffff".into()]).unwrap();
        store
            .set_settings(
                "0123456789ab",
                TrackDefaults {
                    gain: 2.0,
                    looping: true,
                    fade_in: 0.4,
                    fade_out: 0.75,
                    delay_secs: 1.5,
                    duck_role: DuckRole::DuckOthers,
                    duck_depth: 0.4,
                    hotkey: Some(" F1 ".into()),
                    category: PadCategory::Music,
                    color: Some([0x3b, 0x82, 0xf6]),
                    eq: EqSettings {
                        enabled: true,
                        low_db: 4.0,
                        mid_db: -2.0,
                        high_db: 18.0,
                    },
                    normalize_db: Some(-3.5),
                    note: "  Watch conductor  ".into(),
                    bookmarks: vec![
                        TrackBookmark { time_secs: 45.0, label: "Chorus".into() },
                        TrackBookmark { time_secs: 12.0, label: "Intro".into() },
                    ],
                },
            )
            .unwrap();
        assert!(store.rename_track_id("0123456789ab", "aaaaaaaaaaaa").unwrap());

        let mut reloaded = TrackConfigStore::new(&lib);
        let cfg = reloaded.load();
        assert_eq!(cfg.order, vec!["aaaaaaaaaaaa", "ffffffffffff"]);
        let s = cfg.settings.get("aaaaaaaaaaaa").unwrap();
        assert!((s.gain - 1.5).abs() < 0.001);
        assert!(s.looping);
        assert!((s.fade_in - 0.4).abs() < 0.001);
        assert!((s.fade_out - 0.75).abs() < 0.001);
        assert!((s.delay_secs - 1.5).abs() < 0.001);
        assert_eq!(s.duck_role, DuckRole::DuckOthers);
        assert!((s.duck_depth - 0.4).abs() < 0.001);
        assert_eq!(s.hotkey.as_deref(), Some("F1"));
        assert!(s.eq.enabled);
        assert!((s.eq.high_db - 12.0).abs() < 0.001);
        assert_eq!(s.normalize_db, Some(-3.5));
        assert_eq!(s.note, "Watch conductor");
        assert_eq!(s.bookmarks.len(), 2);
        assert_eq!(s.bookmarks[0].label, "Intro");

        assert!(reloaded.remove_track("aaaaaaaaaaaa").unwrap());
        assert_eq!(reloaded.config().order, vec!["ffffffffffff"]);
        let _ = fs::remove_dir_all(&lib);
    }
}
