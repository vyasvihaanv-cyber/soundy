//! Tiny per-user desktop preferences (master volume and selected scene),
//! stored as JSON next to the platform's application config.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const ALL_SOUNDS: &str = "__all__";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Prefs {
    pub master: f32,
    /// `None` = never saved; `Some("__all__")` = All sounds; otherwise scene id.
    pub scene_id: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            master: 0.8,
            scene_id: None,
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
            prefs.master = 0.8;
        }
        prefs.master = prefs.master.clamp(0.0, 1.0);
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
