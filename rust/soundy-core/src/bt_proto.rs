//! Framed JSON-lines protocol for connecting the Android Soundy Mixer directly
//! to Soundy Desktop over Classic Bluetooth RFCOMM/SPP (`SOUNDY_BT_UUID_STR`),
//! needing no Wi-Fi network, no tethering, and no USB cable.

use serde::{Deserialize, Serialize};

use crate::{DesktopState, InfoResponse, LibraryResponse, MixerCommand, TrackConfig};

/// Canonical RFCOMM Service Class UUID ("SOUNDYMIXER00001" in ASCII hex).
pub const SOUNDY_BT_UUID_STR: &str = "534f554e-4459-4d49-5845-523030303031";
pub const SOUNDY_BT_UUID_U128: u128 = 0x534f554e_4459_4d49_5845_52303030_3031;

/// Maximum serialized line length accepted over a Bluetooth RFCOMM stream (2 MB).
pub const BT_MAX_LINE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtDeviceInfo {
    pub name: String,
    pub address: String,
    pub connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtStatusSummary {
    pub radio_ready: bool,
    pub radio_name: Option<String>,
    pub channel: Option<u32>,
    pub paired_devices: Vec<BtDeviceInfo>,
    pub connected_clients: usize,
    pub note: Option<String>,
}

/// NDJSON messages exchanged over a Bluetooth RFCOMM stream.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BtMessage {
    Hello {
        app: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pin: Option<String>,
    },
    Welcome {
        ok: bool,
        #[serde(default)]
        pin_required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        info: Option<InfoResponse>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library: Option<LibraryResponse>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track_config: Option<TrackConfig>,
    },
    Sync {
        info: InfoResponse,
        library: LibraryResponse,
        track_config: TrackConfig,
    },
    State {
        state: DesktopState,
        mixers: usize,
        desktops: usize,
    },
    Command {
        command: MixerCommand,
    },
    RequestSync,
    Ping,
    Pong,
}

pub fn encode_bt_line(msg: &BtMessage) -> Option<String> {
    let mut s = serde_json::to_string(msg).ok()?;
    if s.len() > BT_MAX_LINE_BYTES {
        return None;
    }
    s.push('\n');
    Some(s)
}

pub fn decode_bt_line(line: &str) -> Option<BtMessage> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.len() > BT_MAX_LINE_BYTES {
        return None;
    }
    serde_json::from_str::<BtMessage>(trimmed).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_bt_messages() {
        let cmd = BtMessage::Command {
            command: MixerCommand::CrossfadeNext { duration: Some(1.5) },
        };
        let encoded = encode_bt_line(&cmd).unwrap();
        assert!(encoded.ends_with('\n'));
        match decode_bt_line(&encoded).unwrap() {
            BtMessage::Command { command } => {
                assert_eq!(command, MixerCommand::CrossfadeNext { duration: Some(1.5) });
            }
            other => panic!("unexpected: {other:?}"),
        }

        let hello = BtMessage::Hello {
            app: "soundy-android".into(),
            pin: Some("1234".into()),
        };
        let encoded = encode_bt_line(&hello).unwrap();
        match decode_bt_line(&encoded).unwrap() {
            BtMessage::Hello { app, pin } => {
                assert_eq!(app, "soundy-android");
                assert_eq!(pin.as_deref(), Some("1234"));
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(decode_bt_line("not valid json").is_none());
    }
}
