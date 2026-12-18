//! The manual, ordered scene list stored in `<library>/.soundy/scenes.json`.
//!
//! Scenes are never created by a rescan. The desktop replaces the whole list
//! when editing; zip import merges same-named scenes by appending sounds.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::protocol::Scene;
use crate::{random_hex, Result};

pub const MAX_NAME: usize = 60;
const SCENE_FILE_VERSION: u32 = 1;

/// Trims and normalises a scene name; returns an empty string when unusable.
pub fn clean_name(value: &str) -> String {
    let mut cleaned = String::with_capacity(value.len());
    for ch in value.chars() {
        if (ch as u32) <= 0x1f {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let no_leading_dots = collapsed.trim_start_matches('.');
    let sliced: String = no_leading_dots.chars().take(MAX_NAME).collect();
    sliced.trim().to_string()
}

/// Keeps only valid 12-hex sound ids, dropping duplicates and other values.
pub fn clean_tracks(value: Option<&Value>) -> Vec<String> {
    let Some(items) = value.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.as_str() else { continue };
        if !valid_track_id(id) || !seen.insert(id.to_string()) {
            continue;
        }
        out.push(id.to_string());
    }
    out
}

pub fn valid_track_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid_scene_id(id: &str) -> bool {
    (6..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// One scene from an import, plus what the merge did to it.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedScene {
    pub id: String,
    pub name: String,
    pub created: bool,
    pub added: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SceneStore {
    dir: PathBuf,
    file: PathBuf,
    scenes: Vec<Scene>,
}

impl SceneStore {
    pub fn new(library_dir: impl AsRef<Path>) -> Self {
        let dir = library_dir.as_ref().join(".soundy");
        let file = dir.join("scenes.json");
        Self { dir, file, scenes: Vec::new() }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn load(&mut self) -> &[Scene] {
        let parsed = fs::read_to_string(&self.file)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        self.scenes = match parsed {
            Some(value) => {
                let list = if let Some(arr) = value.as_array() {
                    Some(arr.clone())
                } else {
                    value.get("scenes").and_then(|v| v.as_array()).cloned()
                };
                match list {
                    Some(items) => parse_scene_values(&items),
                    None => Vec::new(),
                }
            }
            None => Vec::new(),
        };
        &self.scenes
    }

    pub fn list(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn get(&self, id: &str) -> Option<&Scene> {
        self.scenes.iter().find(|scene| scene.id == id)
    }

    pub fn find_by_name(&self, name: &str) -> Option<&Scene> {
        let key = name.trim().to_lowercase();
        self.scenes
            .iter()
            .find(|scene| scene.name.to_lowercase() == key)
    }

    /// Sanitises an arbitrary JSON scene list without touching disk.
    pub fn parse_values(&self, input: &[Value]) -> Vec<Scene> {
        parse_scene_values(input)
    }

    /// Replaces the whole ordered list and saves it atomically.
    pub fn replace_values(&mut self, input: &[Value]) -> Result<Vec<Scene>> {
        self.scenes = parse_scene_values(input);
        self.save()?;
        Ok(self.scenes.clone())
    }

    /// Adds sounds from an import: same-named scenes grow, new names append.
    /// Returns one optional entry per input, in the same order.
    pub fn add_imported(&mut self, entries: &[(String, Vec<String>)]) -> Result<Vec<Option<ImportedScene>>> {
        let mut results = Vec::with_capacity(entries.len());
        let mut changed = false;
        for (name, track_ids) in entries {
            let name = clean_name(name);
            if name.is_empty() {
                results.push(None);
                continue;
            }
            let track_ids = clean_ids(track_ids);
            let key = name.to_lowercase();
            let existing = self
                .scenes
                .iter()
                .position(|scene| scene.name.to_lowercase() == key);
            let created = existing.is_none();
            let index = match existing {
                Some(index) => index,
                None => {
                    let id = self.fresh_scene_id();
                    self.scenes.push(Scene {
                        id,
                        name: name.clone(),
                        tracks: Vec::new(),
                        hotkey: None,
                        note: String::new(),
                    });
                    self.scenes.len() - 1
                }
            };
            let scene = &mut self.scenes[index];
            let mut have: HashSet<String> = scene.tracks.iter().cloned().collect();
            let mut added = 0usize;
            for id in track_ids {
                if have.insert(id.clone()) {
                    scene.tracks.push(id);
                    added += 1;
                }
            }
            changed = true;
            results.push(Some(ImportedScene {
                id: scene.id.clone(),
                name: scene.name.clone(),
                created,
                added,
            }));
        }
        if changed {
            self.save()?;
        }
        Ok(results)
    }

    /// Replaces `old_id` with `new_id` in every scene while preserving order.
    pub fn rename_track_id(&mut self, old_id: &str, new_id: &str) -> Result<bool> {
        if old_id == new_id || !valid_track_id(new_id) {
            return Ok(false);
        }
        let mut changed = false;
        for scene in &mut self.scenes {
            if !scene.tracks.iter().any(|id| id == old_id) {
                continue;
            }
            changed = true;
            let mut next = Vec::with_capacity(scene.tracks.len());
            let mut seen = HashSet::new();
            for id in &scene.tracks {
                let mapped = if id == old_id {
                    new_id.to_string()
                } else {
                    id.clone()
                };
                if seen.insert(mapped.clone()) {
                    next.push(mapped);
                }
            }
            scene.tracks = next;
        }
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    /// Removes `track_id` from every scene.
    pub fn remove_track_id(&mut self, track_id: &str) -> Result<bool> {
        let mut changed = false;
        for scene in &mut self.scenes {
            let before = scene.tracks.len();
            scene.tracks.retain(|id| id != track_id);
            if scene.tracks.len() != before {
                changed = true;
            }
        }
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    fn fresh_scene_id(&self) -> String {
        loop {
            let id = random_hex(5);
            if self.scenes.iter().all(|scene| scene.id != id) {
                return id;
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let body = serde_json::json!({ "version": SCENE_FILE_VERSION, "scenes": self.scenes });
        let text = format!("{}\n", serde_json::to_string_pretty(&body)?);
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &self.file)?;
        Ok(())
    }
}

fn clean_ids(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in ids {
        if valid_track_id(id) && seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
}

fn parse_scene_values(input: &[Value]) -> Vec<Scene> {
    let mut scenes = Vec::new();
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for item in input {
        let Some(object) = item.as_object() else { continue };
        let name = clean_name(object.get("name").and_then(Value::as_str).unwrap_or(""));
        if name.is_empty() {
            continue;
        }
        let key = name.to_lowercase();
        if !names.insert(key) {
            continue;
        }
        let raw_id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| valid_scene_id(id))
            .map(str::to_string);
        let mut id = raw_id.unwrap_or_else(|| random_hex(5));
        if !ids.insert(id.clone()) {
            loop {
                let next = random_hex(5);
                if ids.insert(next.clone()) {
                    id = next;
                    break;
                }
            }
        }
        let hotkey = object
            .get("hotkey")
            .and_then(Value::as_str)
            .and_then(crate::track_config::clean_hotkey);
        let note: String = object
            .get("note")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .take(400)
            .collect();
        scenes.push(Scene {
            id,
            name,
            tracks: clean_tracks(object.get("tracks")),
            hotkey,
            note,
        });
    }
    scenes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_library(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soundy-scenes-{tag}-{}", random_hex(4)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn clean_name_trims_controls_dots_and_caps_length() {
        assert_eq!(clean_name("  .Q1\u{0007}   Door  "), "Q1 Door");
        assert_eq!(clean_name("..."), "");
        let long = "a".repeat(80);
        assert_eq!(clean_name(&long).len(), 60);
    }

    #[test]
    fn parse_normalizes_and_dedupes() {
        let store = SceneStore::new(std::env::temp_dir());
        let scenes = store.parse_values(&[
            json!({"id": "abc123", "name": " Scene  A ", "tracks": ["0123456789ab", "bad", "0123456789ab", "ffffffffffff"]}),
            json!({"id": "abc123", "name": "scene a", "tracks": []}),
            json!({"name": "Scene  A", "tracks": []}),
            json!({"id": "xyz", "name": "Scene B", "tracks": ["ABCDEF012345"]}),
            json!({"id": "abc123", "name": "Scene C", "tracks": []}),
            json!("nope"),
        ]);
        assert_eq!(scenes.len(), 3);
        assert_eq!(scenes[0].name, "Scene A");
        assert_eq!(scenes[0].tracks, vec!["0123456789ab", "ffffffffffff"]);
        assert_eq!(scenes[1].name, "Scene B");
        assert!(scenes[1].tracks.is_empty(), "uppercase track ids are dropped");
        assert_ne!(scenes[2].id, scenes[0].id, "duplicate ids are regenerated");
    }

    #[test]
    fn replace_persists_and_reloads() {
        let lib = temp_library("replace");
        let mut store = SceneStore::new(&lib);
        let saved = store
            .replace_values(&[json!({"id": "one123", "name": "One", "tracks": ["0123456789ab"]})])
            .unwrap();
        assert_eq!(saved.len(), 1);
        let raw = fs::read_to_string(lib.join(".soundy/scenes.json")).unwrap();
        assert!(raw.contains("\"version\": 1"));
        assert!(raw.contains("\"name\": \"One\""));

        let mut reloaded = SceneStore::new(&lib);
        reloaded.load();
        assert_eq!(reloaded.list(), saved.as_slice());
        let _ = fs::remove_dir_all(&lib);
    }

    #[test]
    fn add_imported_merges_by_name_case_insensitively() {
        let lib = temp_library("import");
        let mut store = SceneStore::new(&lib);
        store
            .replace_values(&[json!({"id": "one123", "name": "Doors", "tracks": ["0123456789ab"]})])
            .unwrap();
        let results = store
            .add_imported(&[
                ("doors".into(), vec!["0123456789ab".into(), "111111111111".into()]),
                ("Windows".into(), vec!["222222222222".into()]),
                ("   ".into(), vec![]),
            ])
            .unwrap();
        assert!(results[0].as_ref().unwrap().created == false);
        assert_eq!(results[0].as_ref().unwrap().id, "one123");
        assert_eq!(results[0].as_ref().unwrap().added, 1);
        assert!(results[1].as_ref().unwrap().created);
        assert!(results[2].is_none());
        assert_eq!(store.list().len(), 2);
        assert_eq!(store.list()[0].tracks, vec!["0123456789ab", "111111111111"]);
        assert_eq!(store.list()[1].name, "Windows");
        let _ = fs::remove_dir_all(&lib);
    }

    #[test]
    fn load_falls_back_to_empty_on_bad_json() {
        let lib = temp_library("badjson");
        fs::create_dir_all(lib.join(".soundy")).unwrap();
        fs::write(lib.join(".soundy/scenes.json"), "not json").unwrap();
        let mut store = SceneStore::new(&lib);
        assert!(store.load().is_empty());
        let _ = fs::remove_dir_all(&lib);
    }
}
