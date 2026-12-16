//! Synthetic library, WAV audio and zip archives used by the stress harness.

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use serde_json::{json, Value};
use soundy_core::{track_id, Track};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// 8 kHz mono 16-bit PCM WAV with a sine tone.
pub fn make_wav(seconds: f32, freq: f32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let samples = ((RATE as f32) * seconds).round() as usize;
    let data_len = samples * 2;
    let mut bytes = Vec::with_capacity(44 + data_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data_len as u32).to_le_bytes());
    let step = 2.0 * std::f32::consts::PI * freq / RATE as f32;
    for i in 0..samples {
        let sample = ((i as f32 * step).sin() * 8000.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// Builds a zip in memory. When `compress` is false entries are stored, which
/// keeps multi-megabyte uploads at a predictable size.
pub fn make_zip(entries: &[(String, Vec<u8>)], compress: bool) -> Result<Vec<u8>, String> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let method = if compress {
        CompressionMethod::Deflated
    } else {
        CompressionMethod::Stored
    };
    let options = SimpleFileOptions::default().compression_method(method);
    for (name, data) in entries {
        writer
            .start_file(name.as_str(), options)
            .map_err(|err| format!("zip start_file {name}: {err}"))?;
        writer
            .write_all(data)
            .map_err(|err| format!("zip write {name}: {err}"))?;
    }
    let cursor = writer.finish().map_err(|err| format!("zip finish: {err}"))?;
    Ok(cursor.into_inner())
}

/// Creates a synthetic library in `dir`, overwriting files with the same names.
pub fn create_library(dir: &Path) -> Result<Vec<Track>, String> {
    let folders = ["Drums", "Doors", "Windows", "Footsteps", "Voices", "FX"];
    let names = ["One", "Two", "Three", "Four", "Five"];
    fs::create_dir_all(dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    for (folder_idx, folder) in folders.iter().enumerate() {
        let folder_dir = dir.join(folder);
        fs::create_dir_all(&folder_dir).map_err(|err| format!("mkdir {}: {err}", folder_dir.display()))?;
        for (idx, name) in names.iter().enumerate() {
            let seconds = 0.22 + idx as f32 * 0.09 + folder_idx as f32 * 0.04;
            let freq = 110.0 + (folder_idx * 5 + idx) as f32 * 37.0;
            let path = folder_dir.join(format!("{folder} {name}.wav"));
            fs::write(&path, make_wav(seconds, freq))
                .map_err(|err| format!("write {}: {err}", path.display()))?;
        }
    }
    // One larger file so Range requests and full downloads are meaningful.
    let long_path = dir.join("FX").join("Long Tail.wav");
    fs::write(&long_path, make_wav(64.0, 55.0))
        .map_err(|err| format!("write {}: {err}", long_path.display()))?;
    let tracks = soundy_core::scan_library(dir).map_err(|err| format!("scan synthetic library: {err}"))?;
    Ok(tracks)
}

/// Initial scene list: one scene per folder holding that folder's tracks.
pub fn initial_scenes_body(tracks: &[Track]) -> Value {
    let mut folders: Vec<String> = Vec::new();
    for track in tracks {
        let folder = if track.folder.is_empty() {
            "Library".to_string()
        } else {
            track.folder.clone()
        };
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    let scenes: Vec<Value> = folders
        .iter()
        .enumerate()
        .map(|(idx, folder)| {
            let ids: Vec<&str> = tracks
                .iter()
                .filter(|track| {
                    let track_folder = if track.folder.is_empty() {
                        "Library"
                    } else {
                        track.folder.as_str()
                    };
                    track_folder == folder
                })
                .map(|track| track.id.as_str())
                .collect();
            json!({
                "id": format!("seed{:02}", idx),
                "name": folder,
                "tracks": ids,
            })
        })
        .collect();
    json!({ "scenes": scenes })
}

/// A multi-megabyte zip that sits in a container folder with two scene folders;
/// the wrapper should be stripped and both folders become scenes.
pub fn lock_zip() -> Result<Vec<u8>, String> {
    let entries = vec![
        ("LockPack/Imp A/Alpha.wav".to_string(), make_wav(0.4, 200.0)),
        ("LockPack/Imp A/Beta.wav".to_string(), make_wav(0.3, 300.0)),
        ("LockPack/Imp A/Long Hiss.wav".to_string(), make_wav(156.0, 500.0)),
        ("LockPack/Imp B/Gamma.ogg".to_string(), b"OggS fake ogg payload".to_vec()),
        ("LockPack/Imp B/Delta.mp3".to_string(), b"ID3 fake mp3 payload".to_vec()),
        ("LockPack/Imp B/sub/Epsilon.flac".to_string(), b"fLaC fake flac payload".to_vec()),
        ("LockPack/notes.txt".to_string(), b"not audio".to_vec()),
        ("LockPack/__MACOSX/._junk.wav".to_string(), b"junk".to_vec()),
        ("LockPack/.hidden.wav".to_string(), b"hidden".to_vec()),
        ("../../../escape.wav".to_string(), b"escape".to_vec()),
    ];
    make_zip(&entries, false)
}

/// Zip whose container folder is named after the archive, so it is stripped;
/// root audio becomes the zip-named scene and child folders become scenes.
pub fn wrapper_zip() -> Result<Vec<u8>, String> {
    let entries = vec![
        ("Wrapper/Top.wav".to_string(), make_wav(0.25, 440.0)),
        ("Wrapper/Scene X/X1.wav".to_string(), make_wav(0.3, 520.0)),
        ("Wrapper/Scene X/X2.wav".to_string(), make_wav(0.3, 620.0)),
        ("Wrapper/Scene Y/Y1.mp3".to_string(), b"ID3 scene y".to_vec()),
    ];
    make_zip(&entries, true)
}

pub fn rel_track_id(rel: &str) -> String {
    track_id(rel)
}
