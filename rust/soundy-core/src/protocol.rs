//! Wire types shared by the server, desktop, Android and stress harness.

use serde::{Deserialize, Serialize};

/// A single sound file in the library. Field names match the legacy JSON.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Track {
    pub id: String,
    pub rel: String,
    pub name: String,
    pub folder: String,
    pub ext: String,
    pub bytes: u64,
    /// Modification time in milliseconds since the Unix epoch.
    pub modified: u64,
    pub url: String,
}

/// Permission level enforced on phone/WebUI mixer connections.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MixerPermission {
    #[default]
    Full,
    MixerOnly,
    ReadOnly,
}

/// A hand-built, ordered scene. Only sound ids are stored.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub id: String,
    pub name: String,
    pub tracks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApkInfo {
    pub url: String,
    pub bytes: u64,
}

/// `GET /api/info`
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InfoResponse {
    pub library_dir: String,
    pub port: u16,
    pub lan_url: String,
    pub version: String,
    pub discovery: Option<u16>,
    pub apk: Option<ApkInfo>,
    #[serde(default)]
    pub pin_required: bool,
    #[serde(default)]
    pub permission: MixerPermission,
}

/// `GET /api/library`
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LibraryResponse {
    pub tracks: Vec<Track>,
    pub scenes: Vec<Scene>,
}

/// `GET /api/pairing`
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairingResponse {
    pub url: String,
    pub qr: String,
    pub app_url: Option<String>,
    pub app_qr: Option<String>,
    pub port: u16,
    pub mixers: usize,
}

/// One scene line in the `POST /api/import` response.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ImportSummary {
    pub id: Option<String>,
    pub name: String,
    pub imported: usize,
    pub created: bool,
    pub added: usize,
}

/// `POST /api/import`
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ImportResponse {
    pub ok: bool,
    pub scenes: Vec<ImportSummary>,
    pub imported: usize,
    pub skipped: usize,
}

/// Request body for `POST /api/tracks/{id}/edit`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackEditRequest {
    pub name: Option<String>,
    pub folder: Option<String>,
    pub gain: Option<f32>,
    pub looping: Option<bool>,
    pub fade_in: Option<f32>,
    pub fade_out: Option<f32>,
    pub delay_secs: Option<f32>,
    pub duck_role: Option<crate::DuckRole>,
    pub duck_depth: Option<f32>,
    pub hotkey: Option<String>,
    #[serde(default)]
    pub category: Option<crate::PadCategory>,
    #[serde(default)]
    pub color: Option<[u8; 3]>,
    #[serde(default)]
    pub clear_color: bool,
    #[serde(default)]
    pub eq: Option<crate::EqSettings>,
    #[serde(default)]
    pub normalize_db: Option<f32>,
    #[serde(default)]
    pub clear_normalize: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub bookmarks: Option<Vec<crate::TrackBookmark>>,
}

/// Response body for `POST /api/tracks/{id}/edit`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackEditResponse {
    pub ok: bool,
    pub old_id: String,
    pub track: Track,
    pub scenes: Vec<Scene>,
    pub config: crate::TrackConfig,
}

/// One usable local IPv4 address for pairing / USB tethering.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct AddressInfo {
    pub name: String,
    pub ip: String,
    pub url: String,
    #[serde(default)]
    pub kind: String,
}

/// Commands the phone mixer sends to the desktop.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum MixerCommand {
    Gain { iid: u64, value: f32 },
    Mute { iid: u64, value: bool },
    Loop { iid: u64, value: bool },
    Seek { iid: u64, pos: f32 },
    Stop { iid: u64 },
    FadeOut {
        iid: u64,
        #[serde(default)]
        duration: Option<f32>,
    },
    Master { value: f32 },
    MasterMute { value: bool },
    Play {
        #[serde(rename = "trackId")]
        track_id: String,
        #[serde(rename = "sceneId", default)]
        scene_id: Option<String>,
    },
    StopTrack {
        #[serde(rename = "trackId")]
        track_id: String,
    },
    SelectScene {
        #[serde(rename = "sceneId", default)]
        scene_id: Option<String>,
    },
    CrossfadeScene {
        #[serde(rename = "sceneId")]
        scene_id: String,
        #[serde(default)]
        duration: Option<f32>,
    },
    CrossfadeNext {
        #[serde(default)]
        duration: Option<f32>,
    },
    NextScene,
    PrevScene,
    StopAll,
}

/// One live sound in the desktop's state snapshot.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackState {
    pub iid: u64,
    pub track_id: String,
    pub name: String,
    pub scene: Option<String>,
    pub gain: f32,
    pub muted: bool,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub duration: f32,
    pub pos: f32,
    #[serde(default)]
    pub peak: f32,
    #[serde(default)]
    pub pending_delay: f32,
}

/// The scene header sent to the phone.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SceneState {
    pub key: Option<String>,
    pub label: String,
    pub index: usize,
    pub total: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct NextSceneState {
    pub label: String,
    pub index: usize,
}

/// The desktop publishes this after every change; the server caches it for
/// newly connected phones.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DesktopState {
    pub master: f32,
    #[serde(default)]
    pub master_muted: bool,
    #[serde(default)]
    pub master_peak: f32,
    #[serde(default)]
    pub master_clipping: bool,
    pub tracks: Vec<TrackState>,
    pub scene: SceneState,
    pub next_scene: Option<NextSceneState>,
    pub library_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<crate::ThemeConfig>,
    pub sent_at: u64,
}

/// `{ type: 'clients', mixers, desktops }` broadcast to desktop clients.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ClientsMessage {
    #[serde(rename = "type")]
    pub kind: String,
    pub mixers: usize,
    pub desktops: usize,
}

impl ClientsMessage {
    pub fn new(mixers: usize, desktops: usize) -> Self {
        Self {
            kind: "clients".to_string(),
            mixers,
            desktops,
        }
    }
}

/// Parses a `{"type":"command","payload":{...}}` WebSocket frame.
pub fn parse_command(payload: &serde_json::Value) -> Option<MixerCommand> {
    serde_json::from_value(payload.clone()).ok()
}

/// Current Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_match_legacy_shape() {
        let cmd: MixerCommand = serde_json::from_str(r#"{"action":"gain","iid":7,"value":0.4}"#).unwrap();
        assert_eq!(cmd, MixerCommand::Gain { iid: 7, value: 0.4 });
        let cmd: MixerCommand = serde_json::from_str(r#"{"action":"mute","iid":2,"value":true}"#).unwrap();
        assert_eq!(cmd, MixerCommand::Mute { iid: 2, value: true });
        let cmd: MixerCommand = serde_json::from_str(r#"{"action":"stop","iid":2}"#).unwrap();
        assert_eq!(cmd, MixerCommand::Stop { iid: 2 });
        let cmd: MixerCommand =
            serde_json::from_str(r#"{"action":"fadeOut","iid":2,"duration":2.0}"#).unwrap();
        assert_eq!(
            cmd,
            MixerCommand::FadeOut {
                iid: 2,
                duration: Some(2.0)
            }
        );
        let cmd: MixerCommand = serde_json::from_str(r#"{"action":"master","value":0.8}"#).unwrap();
        assert_eq!(cmd, MixerCommand::Master { value: 0.8 });
        assert!(serde_json::from_str::<MixerCommand>(r#"{"action":"bogus"}"#).is_err());
    }

    #[test]
    fn desktop_state_uses_camel_case_and_loop_key() {
        let state = DesktopState {
            master: 0.8,
            tracks: vec![TrackState {
                iid: 1,
                track_id: "0123456789ab".into(),
                name: "Door slam".into(),
                scene: Some("Scene A".into()),
                gain: 1.0,
                muted: false,
                looping: false,
                duration: 1.2,
                pos: 0.1,
                ..Default::default()
            }],
            scene: SceneState {
                key: Some("abcdef".into()),
                label: "Scene A".into(),
                index: 1,
                total: 3,
            },
            next_scene: Some(NextSceneState { label: "Scene B".into(), index: 2 }),
            library_count: 2,
            sent_at: 123,
            ..Default::default()
        };
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(value["tracks"][0]["trackId"], "0123456789ab");
        assert_eq!(value["tracks"][0]["loop"], false);
        assert_eq!(value["nextScene"]["label"], "Scene B");
        assert_eq!(value["scene"]["key"], "abcdef");
    }
}
