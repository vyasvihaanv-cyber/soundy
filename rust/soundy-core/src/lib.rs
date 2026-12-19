//! Pure-Rust core for Soundy: a LAN soundboard.
//!
//! This crate contains no UI and no HTML. It owns the pieces the server, the
//! desktop client, the Android client and the stress harness all agree on:
//! the library scanner, the manual scene store, zip import, the UDP discovery
//! helpers and the wire protocol types.

pub mod bt_proto;
pub mod cues;
pub mod discovery;
pub mod icons;
pub mod import;
pub mod library;
pub mod midi_proto;
pub mod protocol;
pub mod scenes;
pub mod theme;
pub mod track;
pub mod track_config;
pub mod updater;

pub use cues::{clean_cues, CueStore, ScriptCue};
pub use discovery::{
    address_for, all_lan_addresses, all_lan_addresses_classified, build_reply,
    classify_interface_kind, is_probe, lan_address, DiscoveryReply, DISCOVERY_APP,
    DISCOVERY_BASE_PORT, DISCOVERY_SPAN,
};
pub use import::{
    export_show_pack_bytes, import_zip, read_show_pack_metadata, sanitize_scene_name,
    ShowPackMetadata, MAX_IMPORT_BYTES,
};
pub use library::{scan_library, Library};
pub use protocol::*;
pub use scenes::{clean_name, clean_tracks, valid_track_id, ImportedScene, SceneStore};
pub use theme::{format_time_secs, ThemeConfig, ThemePalette, ThemePreset};
pub use track::{is_audio_path, natural_cmp, track_id};
pub use track_config::{
    build_target_rel, clean_hotkey, DuckRole, EqSettings, PadCategory, TrackBookmark, TrackConfig,
    TrackConfigStore, TrackDefaults,
};
pub use updater::{
    is_newer_version, parse_github_release, parse_semver, UpdateCheck, ANDROID_ASSET_NAME,
    DESKTOP_ASSET_NAME, GITHUB_LATEST_API, GITHUB_RELEASES_WEB,
};

use std::fmt;

/// Errors shared across core operations.
#[derive(Debug)]
pub enum CoreError {
    Io(std::io::Error),
    Zip(zip::result::ZipError),
    Json(serde_json::Error),
    Import(String),
    TooLarge,
}

impl CoreError {
    pub fn message(&self) -> String {
        match self {
            CoreError::Io(err) => err.to_string(),
            CoreError::Zip(err) => err.to_string(),
            CoreError::Json(err) => err.to_string(),
            CoreError::Import(message) => message.clone(),
            CoreError::TooLarge => "Zip is larger than the 1 GB limit".to_string(),
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for CoreError {}

impl From<std::io::Error> for CoreError {
    fn from(err: std::io::Error) -> Self {
        CoreError::Io(err)
    }
}

impl From<zip::result::ZipError> for CoreError {
    fn from(err: zip::result::ZipError) -> Self {
        CoreError::Zip(err)
    }
}

impl From<serde_json::Error> for CoreError {
    fn from(err: serde_json::Error) -> Self {
        CoreError::Json(err)
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// A small random lowercase-hex id (like the legacy 5 random bytes).
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // getrandom only fails if the OS RNG is unavailable; fall back to time.
    if getrandom::getrandom(&mut buf).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((nanos >> ((i % 16) * 8)) as u8) ^ (i as u8).wrapping_mul(31);
        }
    }
    let mut out = String::with_capacity(bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}
