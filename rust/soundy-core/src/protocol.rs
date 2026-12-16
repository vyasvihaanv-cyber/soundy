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

/// A hand-built, ordered scene. Only sound ids are stored.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Scene {
    pub id: String,
    pub name: String,
    pub tracks: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApkInfo {
    pub url: String,
    pub bytes: u64,
}

/// `GET /api/info`
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InfoResponse {
    pub library_dir: String,
    pub port: u16,
    pub lan_url: String,
    pub version: String,
    pub discovery: Option<u16>,
    pub apk: Option<ApkInfo>,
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
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AddressInfo {
    pub name: String,
    pub ip: String,
    pub url: String,
}

/// Commands the phone mixer sends to the desktop.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum MixerCommand {
    Gain { iid: u64, value: f32 },
    Mute { iid: u64, value: bool },
    Stop { iid: u64 },
    Master { value: f32 },
}

/// One live sound in the desktop's state snapshot.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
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
}

/// The scene header sent to the phone.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SceneState {
    pub key: Option<String>,
    pub label: String,
    pub index: usize,
    pub total: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct NextSceneState {
    pub label: String,
    pub index: usize,
}

/// The desktop publishes this after every change; the server caches it for
/// newly connected phones.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DesktopState {
    pub master: f32,
    pub tracks: Vec<TrackState>,
    pub scene: SceneState,
    pub next_scene: Option<NextSceneState>,
    pub library_count: usize,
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
        };
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(value["tracks"][0]["trackId"], "0123456789ab");
        assert_eq!(value["tracks"][0]["loop"], false);
        assert_eq!(value["nextScene"]["label"], "Scene B");
        assert_eq!(value["scene"]["key"], "abcdef");
    }
}
