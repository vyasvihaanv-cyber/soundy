//! Per-user desktop preferences (master volume, selected scene, audio devices,
//! fade defaults, pairing security, tray behavior and saved show profiles),
//! stored as JSON next to the platform's application config.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use soundy_core::MixerPermission;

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

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ShowProfile {
    pub name: String,
    pub path: String,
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
    #[serde(default)]
    pub shows: Vec<ShowProfile>,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub pairing_pin: String,
    #[serde(default)]
    pub mixer_permission: MixerPermission,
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
            shows: Vec::new(),
            minimize_to_tray: true,
            pairing_pin: String::new(),
            mixer_permission: MixerPermission::Full,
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

    pub fn register_show(&mut self, name: impl Into<String>, path: impl Into<String>) {
        let path_str = path.into();
        let name_str = name.into();
        self.shows.retain(|s| !s.path.eq_ignore_ascii_case(&path_str));
        self.shows.insert(
            0,
            ShowProfile {
                name: name_str,
                path: path_str,
            },
        );
        self.shows.truncate(12);
    }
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
