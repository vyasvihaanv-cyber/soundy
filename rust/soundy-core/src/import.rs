//! Safe zip import: extracts audio into a staging folder inside the library,
//! then publishes each folder as a scene. A failed import never touches the
//! real library. Mirrors the legacy Node importer's rules.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use crate::library::scan_library;
use crate::track::AUDIO_EXTENSIONS;
use crate::{random_hex, CoreError, Result};

/// Uploads larger than this are rejected by the server.
pub const MAX_IMPORT_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct ZipImportScene {
    pub name: String,
    pub imported: usize,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ZipImportResult {
    pub scenes: Vec<ZipImportScene>,
    pub imported: usize,
    pub skipped: usize,
}

/// Makes a folder-suitable scene name out of a zip or folder name.
pub fn sanitize_scene_name(name: &str) -> String {
    let mut base = name.trim().to_string();
    if base.to_ascii_lowercase().ends_with(".zip") {
        base.truncate(base.len() - 4);
    }
    let replaced: String = base
        .chars()
        .map(|ch| {
            if is_windows_forbidden(ch) {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let stripped = collapsed.trim_start_matches('.');
    let mut out = stripped.trim_end_matches(['.', ' ']).to_string();
    if out.is_empty() {
        out = "Imported scenes".to_string();
    }
    if is_windows_reserved(&out) {
        out.push_str(" scene");
    }
    out.chars().take(60).collect()
}

fn is_windows_forbidden(ch: char) -> bool {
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

fn safe_segment(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|ch| if is_windows_forbidden(ch) { '_' } else { ch })
        .collect();
    let stripped = replaced.trim_start_matches('.');
    let mut out = stripped.trim_end_matches(['.', ' ']).to_string();
    if out.is_empty() {
        out = "_".to_string();
    }
    if is_windows_reserved(&out) {
        out = format!("_{out}");
    }
    out
}

fn is_drive_letter(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Splits a zip entry path into raw, safe-to-inspect relative segments.
/// Returns `None` for absolute paths, drive letters, parent traversal and
/// empty paths. Sanitising happens afterwards in [`safe_segments`], so the
/// caller can still reject hidden / `__MACOSX` entries first.
fn raw_segments(name: &str) -> Option<Vec<String>> {
    let normalized = name.replace('\\', "/");
    let normalized = normalized.trim_start_matches('/');
    let segments: Vec<String> = normalized
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .map(str::to_string)
        .collect();
    if segments.is_empty() {
        return None;
    }
    for segment in &segments {
        if segment == ".." || is_drive_letter(segment) {
            return None;
        }
    }
    Some(segments)
}

/// Splits a zip entry path into safe, relative segments. Returns `None` for
/// absolute paths, drive letters, parent traversal and empty paths.
pub fn safe_segments(name: &str) -> Option<Vec<String>> {
    let raw = raw_segments(name)?;
    Some(raw.iter().map(|segment| safe_segment(segment)).collect())
}

fn normalize_wrapper(text: &str) -> String {
    let mut out = String::new();
    let mut in_separator = false;
    for ch in text.chars() {
        if matches!(ch, '.' | '_' | '-') {
            if !in_separator {
                out.push(' ');
                in_separator = true;
            }
        } else {
            in_separator = false;
            out.push(ch.to_ascii_lowercase());
        }
    }
    out.trim().to_string()
}

fn is_generic_wrapper(normalized: &str) -> bool {
    matches!(
        normalized,
        "audio"
            | "sound"
            | "sounds"
            | "soundboard"
            | "soundboards"
            | "scene"
            | "scenes"
            | "cue"
            | "cues"
            | "import"
            | "upload"
            | "file"
            | "files"
            | "media"
            | "content"
    )
}

fn is_audio_segments(segments: &[String]) -> bool {
    let Some(last) = segments.last() else { return false };
    let Some(idx) = last.rfind('.') else { return false };
    let ext = last[idx + 1..].to_ascii_lowercase();
    AUDIO_EXTENSIONS.contains(&ext.as_str())
}

// A single wrapper folder is stripped when it looks like a container: named
// after the zip, a generic name like "Audio", or holding several scene folders.
fn strip_wrapper(audio: &[Vec<String>], fallback_scene: &str) -> bool {
    let roots: HashSet<&str> = audio.iter().map(|segments| segments[0].as_str()).collect();
    if roots.len() != 1 {
        return false;
    }
    if audio.iter().any(|segments| segments.len() == 1) {
        return false;
    }
    let only = *roots.iter().next().unwrap();
    let named_like_zip =
        sanitize_scene_name(only).to_lowercase() == fallback_scene.to_lowercase();
    let generic = is_generic_wrapper(&normalize_wrapper(only));
    if named_like_zip || generic {
        return true;
    }
    let children: HashSet<String> = audio
        .iter()
        .filter(|segments| segments.len() > 2)
        .map(|segments| segments[1].to_lowercase())
        .collect();
    children.len() >= 2
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Imports `upload_path` (a zip file) into `library_dir`.
pub fn import_zip(
    upload_path: &Path,
    library_dir: &Path,
    name: Option<&str>,
) -> Result<ZipImportResult> {
    let fallback_scene = sanitize_scene_name(name.unwrap_or(""));
    let temp_dir = library_dir.join(format!(".import-{}-{}", now_ms(), random_hex(3)));
    let outcome = import_inner(upload_path, library_dir, &temp_dir, &fallback_scene);
    let _ = fs::remove_dir_all(&temp_dir);
    outcome
}

fn import_inner(
    upload_path: &Path,
    library_dir: &Path,
    temp_dir: &Path,
    fallback_scene: &str,
) -> Result<ZipImportResult> {
    fs::create_dir_all(temp_dir)?;
    let file = File::open(upload_path)?;
    let mut archive = ZipArchive::new(file)?;

    struct AudioEntry {
        index: usize,
        segments: Vec<String>,
    }

    let mut audio: Vec<AudioEntry> = Vec::new();
    let mut has_soundy_meta = false;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let raw_name = entry.name().to_string();
        if raw_name.ends_with('/') || entry.is_dir() {
            continue;
        }
        // Inspect the raw path before sanitising so macOS junk and hidden
        // entries are skipped wherever they sit inside the archive.
        let Some(raw) = raw_segments(&raw_name) else { continue };
        if raw.first().map(|s| s == ".soundy").unwrap_or(false) {
            has_soundy_meta = true;
        }
        if raw.iter().any(|segment| segment == "__MACOSX" || segment.starts_with('.')) {
            continue;
        }
        let segments: Vec<String> = raw.iter().map(|segment| safe_segment(segment)).collect();
        if !is_audio_segments(&segments) {
            continue;
        }
        audio.push(AudioEntry { index, segments });
    }

    if audio.is_empty() {
        return Err(CoreError::Import("No audio files found in this zip".to_string()));
    }

    let segments_only: Vec<Vec<String>> = audio.iter().map(|a| a.segments.clone()).collect();
    let can_strip = !has_soundy_meta && strip_wrapper(&segments_only, fallback_scene);

    let mut scene_names: HashMap<String, String> = HashMap::new();
    let mut planned: Vec<(usize, String, Vec<String>)> = Vec::new();
    let mut skipped = 0usize;

    for item in &audio {
        let rel: &[String] = if can_strip { &item.segments[1..] } else { &item.segments };
        if rel.is_empty() {
            skipped += 1;
            continue;
        }
        let scene = if rel.len() > 1 {
            let raw = sanitize_scene_name(&rel[0]);
            let key = raw.to_lowercase();
            scene_names.entry(key).or_insert(raw).clone()
        } else {
            fallback_scene.to_string()
        };
        let rest: Vec<String> = if rel.len() > 1 {
            rel[1..].to_vec()
        } else {
            rel.to_vec()
        };
        planned.push((item.index, scene, rest));
    }

    struct Summary {
        name: String,
        imported: usize,
        files: Vec<String>,
    }
    const MAX_EXTRACTED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
    let mut summaries: Vec<Summary> = Vec::new();
    let mut summary_index: HashMap<String, usize> = HashMap::new();
    let mut seen_targets: HashSet<String> = HashSet::new();
    let mut remaining_budget = MAX_EXTRACTED_BYTES;
    let mut imported = 0usize;

    for (index, scene, rest) in planned {
        let rel_key = format!("{scene}/{}", rest.join("/")).to_ascii_lowercase();
        if !seen_targets.insert(rel_key) {
            skipped += 1;
            continue;
        }
        let mut out_path = temp_dir.join(&scene);
        for segment in &rest {
            out_path.push(segment);
        }
        if !is_safe_staged(temp_dir, &out_path) {
            skipped += 1;
            continue;
        }
        let write_result = (|| -> io::Result<u64> {
            use std::io::Read;
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let entry = archive
                .by_index(index)
                .map_err(|err| io::Error::new(io::ErrorKind::Other, err.to_string()))?;
            let mut bounded = entry.take(remaining_budget.saturating_add(1));
            let mut out = File::create(&out_path)?;
            let copied = io::copy(&mut bounded, &mut out)?;
            if copied > remaining_budget {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Archive exceeds maximum uncompressed size",
                ));
            }
            Ok(copied)
        })();
        let copied = match write_result {
            Ok(n) => n,
            Err(_) => {
                let _ = fs::remove_file(&out_path);
                skipped += 1;
                continue;
            }
        };
        remaining_budget = remaining_budget.saturating_sub(copied);
        imported += 1;
        let summary_pos = match summary_index.get(&scene) {
            Some(pos) => *pos,
            None => {
                let pos = summaries.len();
                summaries.push(Summary {
                    name: scene.clone(),
                    imported: 0,
                    files: Vec::new(),
                });
                summary_index.insert(scene.clone(), pos);
                pos
            }
        };
        let summary = &mut summaries[summary_pos];
        summary.imported += 1;
        summary.files.push(format!("{scene}/{}", rest.join("/")));
    }

    if imported == 0 {
        return Err(CoreError::Import(
            "Could not extract any audio from this zip".to_string(),
        ));
    }

    let mut scenes = Vec::with_capacity(summaries.len());
    for summary in summaries {
        let from_dir = temp_dir.join(&summary.name);
        let target_dir = library_dir.join(&summary.name);
        publish_dir(&from_dir, &target_dir)?;
        scenes.push(ZipImportScene {
            name: summary.name,
            imported: summary.imported,
            files: summary.files,
        });
    }

    Ok(ZipImportResult {
        scenes,
        imported,
        skipped,
    })
}

fn is_safe_staged(temp_dir: &Path, out_path: &Path) -> bool {
    let Ok(relative) = out_path.strip_prefix(temp_dir) else { return false };
    !relative.as_os_str().is_empty()
        && relative.components().all(|component| {
            matches!(component, Component::Normal(_))
        })
}

fn list_files(root: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
    let current = if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR))
    };
    for entry in fs::read_dir(&current)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        let child = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        if entry.file_type()?.is_dir() {
            list_files(root, &child, out)?;
        } else {
            out.push(child);
        }
    }
    Ok(())
}

fn join_rel(root: &Path, rel: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
    }
    path
}

fn publish_dir(from_dir: &Path, target_dir: &Path) -> io::Result<()> {
    if !target_dir.exists() {
        fs::rename(from_dir, target_dir)?;
        return Ok(());
    }
    let mut files = Vec::new();
    list_files(from_dir, "", &mut files)?;
    for rel in files {
        let from = join_rel(from_dir, &rel);
        let to = join_rel(target_dir, &rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if to.exists() {
            fs::remove_file(&to)?;
        }
        if fs::rename(&from, &to).is_err() {
            fs::copy(&from, &to)?;
            fs::remove_file(&from)?;
        }
    }
    let _ = fs::remove_dir_all(from_dir);
    Ok(())
}

/// Convenience helper used by tests and the stress harness: imports a zip and
/// returns the freshly scanned tracks plus the import result.
pub fn import_zip_and_scan(
    upload_path: &Path,
    library_dir: &Path,
    name: Option<&str>,
) -> Result<(ZipImportResult, Vec<crate::protocol::Track>)> {
    let result = import_zip(upload_path, library_dir, name)?;
    let tracks = scan_library(library_dir)?;
    Ok((result, tracks))
}

/// Optional `.soundy/` show metadata bundled inside an exported Show Pack `.zip`.
#[derive(Clone, Debug, Default)]
pub struct ShowPackMetadata {
    pub scenes_json: Option<String>,
    pub tracks_json: Option<String>,
    pub cues_json: Option<String>,
}

/// Reads `.soundy/scenes.json` and `.soundy/tracks.json` from a zip if present.
pub fn read_show_pack_metadata(upload_path: &Path) -> Option<ShowPackMetadata> {
    let file = File::open(upload_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let mut meta = ShowPackMetadata::default();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).ok()?;
        let normalized = entry.name().replace('\\', "/");
        if normalized.eq_ignore_ascii_case(".soundy/scenes.json")
            || normalized.to_ascii_lowercase().ends_with("/.soundy/scenes.json")
        {
            if entry.size() <= 4 * 1024 * 1024 {
                let mut text = String::new();
                if io::Read::read_to_string(&mut entry, &mut text).is_ok() {
                    meta.scenes_json = Some(text);
                }
            }
        } else if normalized.eq_ignore_ascii_case(".soundy/tracks.json")
            || normalized.to_ascii_lowercase().ends_with("/.soundy/tracks.json")
        {
            if entry.size() <= 4 * 1024 * 1024 {
                let mut text = String::new();
                if io::Read::read_to_string(&mut entry, &mut text).is_ok() {
                    meta.tracks_json = Some(text);
                }
            }
        } else if normalized.eq_ignore_ascii_case(".soundy/cues.json")
            || normalized.to_ascii_lowercase().ends_with("/.soundy/cues.json")
        {
            if entry.size() <= 4 * 1024 * 1024 {
                let mut text = String::new();
                if io::Read::read_to_string(&mut entry, &mut text).is_ok() {
                    meta.cues_json = Some(text);
                }
            }
        }
    }
    if meta.scenes_json.is_some() || meta.tracks_json.is_some() || meta.cues_json.is_some() {
        Some(meta)
    } else {
        None
    }
}

/// Packages all scanned audio files plus `.soundy/scenes.json` and
/// `.soundy/tracks.json` into an in-memory Show Pack `.zip` archive.
pub fn export_show_pack_bytes(library_dir: &Path) -> Result<(Vec<u8>, usize)> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let tracks = scan_library(library_dir)?;
    let mut cursor = io::Cursor::new(Vec::<u8>::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let audio_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let meta_opts =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        for track in &tracks {
            let disk_path = library_dir.join(track.rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if !disk_path.is_file() {
                continue;
            }
            if let Ok(mut f) = File::open(&disk_path) {
                writer.start_file(&track.rel, audio_opts)?;
                io::copy(&mut f, &mut writer)?;
            }
        }

        let soundy_dir = library_dir.join(".soundy");
        for name in ["scenes.json", "tracks.json", "cues.json"] {
            let path = soundy_dir.join(name);
            if path.is_file() {
                if let Ok(bytes) = fs::read(&path) {
                    writer.start_file(format!(".soundy/{name}"), meta_opts)?;
                    writer.write_all(&bytes)?;
                }
            }
        }
        writer.finish()?;
    }
    Ok((cursor.into_inner(), tracks.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::SceneStore;
    use crate::track::track_id;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let dir_options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            if name.ends_with('/') {
                writer.add_directory(*name, dir_options).unwrap();
            } else {
                writer.start_file(*name, options).unwrap();
                writer.write_all(bytes).unwrap();
            }
        }
        writer.finish().unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soundy-import-{tag}-{}", random_hex(4)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wav() -> &'static [u8] {
        // A tiny valid WAV header plus one silent sample frame.
        &[
            b'R', b'I', b'F', b'F', 40, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ',
            16, 0, 0, 0, 1, 0, 1, 0, 0x40, 0x1f, 0, 0, 0x80, 0x3e, 0, 0, 2, 0, 16, 0, b'd', b'a',
            b't', b'a', 4, 0, 0, 0, 0, 0, 0, 0,
        ]
    }

    #[test]
    fn scene_names_and_segments_are_sanitized() {
        assert_eq!(sanitize_scene_name("My: Scene?.zip"), "My Scene");
        assert_eq!(sanitize_scene_name("  ...hidden.  "), "hidden");
        assert_eq!(sanitize_scene_name("CON"), "CON scene");
        assert_eq!(sanitize_scene_name(""), "Imported scenes");
        assert_eq!(sanitize_scene_name(&"a".repeat(80)).len(), 60);

        assert_eq!(safe_segments("../../evil.wav"), None);
        assert_eq!(safe_segments("C:/Windows/evil.wav"), None);
        assert_eq!(safe_segments("a/../b.wav"), None);
        assert_eq!(safe_segments("///"), None);
        assert_eq!(
            safe_segments("/folder/./sub\\clap?.wav"),
            Some(vec![
                "folder".to_string(),
                "sub".to_string(),
                "clap_.wav".to_string()
            ])
        );
        assert_eq!(
            safe_segments("CON/a.wav"),
            Some(vec!["_CON".to_string(), "a.wav".to_string()])
        );
    }

    #[test]
    fn imports_folders_as_scenes_and_rejects_traversal() {
        let base = temp_dir("folders");
        let lib = base.join("library");
        fs::create_dir_all(&lib).unwrap();
        let zip_path = base.join("pack.zip");
        make_zip(
            &zip_path,
            &[
                ("Doors/Door slam.wav", wav()),
                ("Doors/Knock.mp3", b"mp3"),
                ("Windows/Open.ogg", b"ogg"),
                ("Windows/sub/Glass.flac", b"flac"),
                ("readme.txt", b"ignore"),
                ("__MACOSX/._junk.wav", b"ignore"),
                ("Nested/__MACOSX/._more.wav", b"ignore"),
                (".hidden.wav", b"ignore"),
                ("Doors/.secret.wav", b"ignore"),
                ("../evil.wav", b"ignore"),
                ("C:/Windows/evil.wav", b"ignore"),
            ],
        );
        let (result, tracks) = import_zip_and_scan(&zip_path, &lib, Some("Pack.zip")).unwrap();
        // Traversal, hidden entries and macOS junk are skipped; other
        // non-audio files are ignored.
        assert_eq!(result.imported, 4);
        assert_eq!(result.skipped, 0);
        let names: Vec<&str> = result.scenes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Doors", "Windows"]);
        assert_eq!(result.scenes[1].files.len(), 2);
        assert!(lib.join("Doors/Door slam.wav").is_file());
        assert!(lib.join("Windows/sub/Glass.flac").is_file());
        assert!(!lib.join(".hidden.wav").exists());
        assert!(!lib.join("hidden.wav").exists());
        assert!(!lib.join("Doors/.secret.wav").exists());
        assert!(!lib.join("__MACOSX").exists());
        assert!(!base.join("evil.wav").exists());
        assert!(!lib.join("evil.wav").exists());
        assert_eq!(tracks.len(), 4);

        // Imported folders become scenes with the scanned track ids.
        let mut store = SceneStore::new(&lib);
        let entries: Vec<(String, Vec<String>)> = result
            .scenes
            .iter()
            .map(|scene| {
                (
                    scene.name.clone(),
                    scene.files.iter().map(|file| track_id(file)).collect(),
                )
            })
            .collect();
        let added = store.add_imported(&entries).unwrap();
        assert!(added.iter().all(|entry| entry.as_ref().unwrap().created));
        assert_eq!(store.list()[0].name, "Doors");
        assert_eq!(store.list()[0].tracks.len(), 2);
        assert!(tracks.iter().any(|t| t.rel == "Doors/Door slam.wav" && t.id == track_id("Doors/Door slam.wav")));

        // Re-importing merges into the same scenes without duplicating.
        let (again, _) = import_zip_and_scan(&zip_path, &lib, Some("Pack.zip")).unwrap();
        let entries: Vec<(String, Vec<String>)> = again
            .scenes
            .iter()
            .map(|scene| {
                (
                    scene.name.clone(),
                    scene.files.iter().map(|file| track_id(file)).collect(),
                )
            })
            .collect();
        let merged = store.add_imported(&entries).unwrap();
        assert_eq!(merged.len(), 2);
        assert!(!merged[0].as_ref().unwrap().created);
        assert_eq!(merged[0].as_ref().unwrap().added, 0);
        assert_eq!(store.list().len(), 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn strips_zip_named_wrapper_and_groups_root_audio() {
        let base = temp_dir("wrapper");
        let lib = base.join("library");
        fs::create_dir_all(&lib).unwrap();
        let zip_path = base.join("pack.zip");
        make_zip(
            &zip_path,
            &[
                ("My Pack/Intro.wav", wav()),
                ("My Pack/Scene One/a.wav", wav()),
                ("My Pack/Scene Two/b.wav", wav()),
            ],
        );
        let result = import_zip(&zip_path, &lib, Some("My Pack.zip")).unwrap();
        let names: Vec<&str> = result.scenes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["My Pack", "Scene One", "Scene Two"]);
        assert!(lib.join("My Pack/Intro.wav").is_file());
        assert!(lib.join("Scene One/a.wav").is_file());

        let root_zip = base.join("root.zip");
        make_zip(&root_zip, &[("a.wav", wav()), ("b.wav", wav())]);
        let root_result = import_zip(&root_zip, &lib, Some("Root Sounds.zip")).unwrap();
        assert_eq!(root_result.scenes.len(), 1);
        assert_eq!(root_result.scenes[0].name, "Root Sounds");
        assert_eq!(root_result.imported, 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn wrapper_with_two_child_folders_is_stripped() {
        let base = temp_dir("wrapper-children");
        let lib = base.join("library");
        fs::create_dir_all(&lib).unwrap();
        let zip_path = base.join("pack.zip");
        make_zip(
            &zip_path,
            &[
                ("Container/One/a.wav", wav()),
                ("Container/Two/b.wav", wav()),
            ],
        );
        let result = import_zip(&zip_path, &lib, Some("Other.zip")).unwrap();
        let names: Vec<&str> = result.scenes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["One", "Two"]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_zips_without_audio_and_leaves_library_clean() {
        let base = temp_dir("noaudio");
        let lib = base.join("library");
        fs::create_dir_all(&lib).unwrap();
        let zip_path = base.join("pack.zip");
        make_zip(&zip_path, &[("readme.txt", b"nothing")]);
        let err = import_zip(&zip_path, &lib, Some("Pack.zip")).unwrap_err();
        assert!(err.message().contains("No audio files found"));
        let leftovers: Vec<_> = fs::read_dir(&lib).unwrap().flatten().collect();
        assert!(leftovers.is_empty(), "no staging folders are left behind");

        let bad = base.join("not-a-zip.zip");
        fs::write(&bad, b"this is not a zip").unwrap();
        assert!(import_zip(&bad, &lib, None).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn import_handles_case_insensitive_duplicate_folders() {
        let base = temp_dir("casefold");
        let lib = base.join("library");
        fs::create_dir_all(&lib).unwrap();
        let zip_path = base.join("pack.zip");
        make_zip(
            &zip_path,
            &[("Doors/a.wav", wav()), ("doors/b.wav", wav())],
        );
        let result = import_zip(&zip_path, &lib, Some("Pack.zip")).unwrap();
        assert_eq!(result.scenes.len(), 1);
        assert_eq!(result.scenes[0].name, "Doors");
        assert_eq!(result.scenes[0].imported, 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn export_show_pack_includes_tracks_and_soundy_metadata() {
        let base = temp_dir("export");
        let lib = base.join("library");
        fs::create_dir_all(lib.join("Act 1")).unwrap();
        fs::write(lib.join("Act 1/Bell.wav"), wav()).unwrap();
        fs::create_dir_all(lib.join(".soundy")).unwrap();
        fs::write(
            lib.join(".soundy/scenes.json"),
            r#"[{"id":"s1","name":"Act 1","tracks":[],"hotkey":"1"}]"#,
        )
        .unwrap();
        fs::write(
            lib.join(".soundy/tracks.json"),
            r#"{"version":1,"order":[],"settings":{"x":{"gain":0.9,"fadeIn":1.5,"category":"music","color":[48,140,210]}}}"#,
        )
        .unwrap();
        fs::write(
            lib.join(".soundy/cues.json"),
            r#"[{"id":"q1","cueNumber":"Q1","title":"Curtain","note":"","crossfade":true,"pdfPage":2}]"#,
        )
        .unwrap();

        let (bytes, count) = export_show_pack_bytes(&lib).unwrap();
        assert_eq!(count, 1);
        let export_zip = base.join("export.zip");
        fs::write(&export_zip, &bytes).unwrap();
        let meta = read_show_pack_metadata(&export_zip).unwrap();
        assert!(meta.scenes_json.unwrap().contains("\"hotkey\":\"1\""));
        assert!(meta.tracks_json.unwrap().contains("\"category\":\"music\""));
        assert!(meta.cues_json.unwrap().contains("\"cueNumber\":\"Q1\""));
        let _ = fs::remove_dir_all(&base);
    }
}
