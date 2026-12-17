//! Ordered Show Script Cue list stored alongside scenes and track settings
//! in `<library>/.soundy/cues.json`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{random_hex, Result};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScriptCue {
    pub id: String,
    #[serde(default)]
    pub cue_number: String,
    pub title: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_id: Option<String>,
    #[serde(default)]
    pub crossfade: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_page: Option<u32>,
}

/// Sanitizes an incoming cue list cleanly for persistence and wire broadcast.
pub fn clean_cues(raw: Vec<ScriptCue>) -> Vec<ScriptCue> {
    let mut out = Vec::with_capacity(raw.len());
    for (idx, cue) in raw.into_iter().enumerate() {
        let id = if cue.id.trim().is_empty() {
            format!("cue-{}", random_hex(4))
        } else {
            cue.id.trim().chars().take(48).collect()
        };
        let cue_number = {
            let trimmed: String = cue.cue_number.trim().chars().take(16).collect();
            if trimmed.is_empty() {
                format!("Q{}", idx + 1)
            } else {
                trimmed
            }
        };
        let title: String = cue.title.trim().chars().take(80).collect();
        let note: String = cue.note.trim().chars().take(320).collect();
        let final_title = if title.is_empty() {
            cue_number.clone()
        } else {
            title
        };
        out.push(ScriptCue {
            id,
            cue_number,
            title: final_title,
            note,
            scene_id: cue.scene_id.filter(|s| !s.trim().is_empty()),
            track_id: cue.track_id.filter(|s| !s.trim().is_empty()),
            crossfade: cue.crossfade,
            pdf_page: cue.pdf_page.filter(|&p| p >= 1),
        });
    }
    out
}

pub struct CueStore {
    file: PathBuf,
    cues: Vec<ScriptCue>,
}

impl CueStore {
    pub fn new(library_dir: &Path) -> Self {
        Self {
            file: library_dir.join(".soundy").join("cues.json"),
            cues: Vec::new(),
        }
    }

    pub fn load(&mut self) -> Vec<ScriptCue> {
        let Ok(raw) = fs::read_to_string(&self.file) else {
            self.cues.clear();
            return Vec::new();
        };
        let parsed = serde_json::from_str::<Vec<ScriptCue>>(&raw).unwrap_or_default();
        self.cues = clean_cues(parsed);
        self.cues.clone()
    }

    pub fn list(&self) -> &[ScriptCue] {
        &self.cues
    }

    pub fn replace(&mut self, cues: Vec<ScriptCue>) -> Result<Vec<ScriptCue>> {
        let cleaned = clean_cues(cues);
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&cleaned)?;
        fs::write(&self.file, json)?;
        self.cues = cleaned.clone();
        Ok(cleaned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_cue_store() {
        let dir = std::env::temp_dir().join(format!("soundy-cues-{}", random_hex(4)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut store = CueStore::new(&dir);
        let saved = store
            .replace(vec![ScriptCue {
                id: String::new(),
                cue_number: "  1A ".into(),
                title: "  Blackout ".into(),
                note: "Wait for line".into(),
                scene_id: Some("sc-1".into()),
                track_id: None,
                crossfade: true,
                pdf_page: Some(12),
            }])
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].cue_number, "1A");
        assert_eq!(saved[0].title, "Blackout");
        assert_eq!(saved[0].pdf_page, Some(12));

        let mut reloaded = CueStore::new(&dir);
        let loaded = reloaded.load();
        assert_eq!(loaded, saved);
        let _ = fs::remove_dir_all(&dir);
    }
}
