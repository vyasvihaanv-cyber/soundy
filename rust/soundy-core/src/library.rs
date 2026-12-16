//! Library scanning: recursive, ignores dot-entries, deterministic ids.
//!
//! Mirrors the legacy Node scanner: depth is capped at 10, entries whose
//! names begin with `.` are ignored (which also hides `.soundy/` and staging
//! import folders), and files are sorted naturally by name.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::protocol::Track;
use crate::track::{is_audio_path, natural_cmp, track_id};
use crate::Result;

const MAX_DEPTH: usize = 10;

/// The library folder and its current track list.
#[derive(Debug)]
pub struct Library {
    dir: PathBuf,
    files: Vec<Track>,
}

impl Library {
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let mut lib = Self { dir, files: Vec::new() };
        lib.scan()?;
        Ok(lib)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn files(&self) -> &[Track] {
        &self.files
    }

    /// Rescans the directory and replaces the cached list.
    pub fn scan(&mut self) -> Result<Vec<Track>> {
        self.files = scan_library(&self.dir)?;
        Ok(self.files.clone())
    }

    pub fn find(&self, id: &str) -> Option<&Track> {
        self.files.iter().find(|track| track.id == id)
    }

    pub fn abs_path(&self, track: &Track) -> PathBuf {
        self.dir.join(track.rel.replace('/', std::path::MAIN_SEPARATOR_STR))
    }
}

/// Scans `dir` once and returns the sorted track list.
pub fn scan_library(dir: &Path) -> Result<Vec<Track>> {
    fs::create_dir_all(dir)?;
    let mut rels: Vec<String> = Vec::new();
    walk(dir, "", 0, &mut rels)?;

    let mut files = Vec::new();
    for rel in rels {
        let abs = dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let meta = match fs::metadata(&abs) {
            Ok(meta) if meta.is_file() => meta,
            _ => continue,
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let file_name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let (name, ext) = match file_name.rfind('.') {
            Some(idx) => (
                file_name[..idx].to_string(),
                file_name[idx + 1..].to_ascii_lowercase(),
            ),
            None => (file_name.clone(), String::new()),
        };
        let folder = match rel.rfind('/') {
            Some(idx) => rel[..idx].to_string(),
            None => String::new(),
        };
        let id = track_id(&rel);
        files.push(Track {
            url: format!("/api/audio/{id}"),
            id,
            rel,
            name,
            folder,
            ext,
            bytes: meta.len(),
            modified,
        });
    }

    files.sort_by(|a, b| natural_cmp(&a.name, &b.name).then_with(|| natural_cmp(&a.rel, &b.rel)));
    Ok(files)
}

fn walk(dir: &Path, rel_dir: &str, depth: usize, out: &mut Vec<String>) -> std::io::Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    let current = if rel_dir.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR))
    };
    let entries = match fs::read_dir(&current) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let rel = if rel_dir.is_empty() {
            name.to_string()
        } else {
            format!("{rel_dir}/{name}")
        };
        let file_type = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            walk(dir, &rel, depth + 1, out)?;
        } else if file_type.is_file() && is_audio_path(Path::new(name)) {
            out.push(rel);
        } else if file_type.is_symlink() {
            // Follow symlinks to files only when they look like audio; skip
            // linked directories so a cycle cannot loop the scanner.
            if let Ok(meta) = fs::metadata(entry.path()) {
                if meta.is_file() && is_audio_path(Path::new(name)) {
                    out.push(rel);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    fn touch(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(path).unwrap().write_all(bytes).unwrap();
    }

    #[test]
    fn scans_recursively_skips_dot_dirs_and_sorts_naturally() {
        let base = std::env::temp_dir().join(format!("soundy-scan-{}", crate::random_hex(4)));
        let _ = fs::remove_dir_all(&base);
        touch(&base.join("Pad 10.wav"), b"RIFF");
        touch(&base.join("Pad 2.WAV"), b"RIFF");
        touch(&base.join("Sub/Pad 1.mp3"), b"ID3");
        touch(&base.join(".hidden/secret.wav"), b"RIFF");
        touch(&base.join(".soundy/scenes.json"), b"{}");
        touch(&base.join("notes.txt"), b"x");

        let tracks = scan_library(&base).unwrap();
        let names: Vec<&str> = tracks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["Pad 1", "Pad 2", "Pad 10"]);
        let pad1 = tracks.iter().find(|t| t.name == "Pad 1").unwrap();
        assert_eq!(pad1.rel, "Sub/Pad 1.mp3");
        assert_eq!(pad1.folder, "Sub");
        assert_eq!(pad1.ext, "mp3");
        assert_eq!(pad1.id, track_id("Sub/Pad 1.mp3"));
        assert_eq!(pad1.url, format!("/api/audio/{}", pad1.id));
        assert_eq!(pad1.bytes, 3);
        let pad2 = tracks.iter().find(|t| t.name == "Pad 2").unwrap();
        assert_eq!(pad2.ext, "wav");
        assert_eq!(pad2.folder, "");
        let _ = fs::remove_dir_all(&base);
    }
}
