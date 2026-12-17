//! Bidirectional USB MIDI protocol shared by `soundy-desktop` and `soundy-android`.
//!
//! Uses non-commercial SysEx manufacturer ID `0x7D` followed by `"SDY"` (`0x53, 0x44, 0x59`)
//! with 7-bit packed JSON payloads so commands, state snapshots, and info frames survive
//! standard MIDI 1.0 transports without MSB byte corruption. Also decodes compact CC/Note
//! shortcuts for standard hardware MIDI controllers and phone MIDI controller apps.

use serde::{Deserialize, Serialize};

use crate::protocol::{DesktopState, InfoResponse, MixerCommand};

pub const SYSEX_START: u8 = 0xF0;
pub const SYSEX_END: u8 = 0xF7;
pub const SYSEX_MFR_ID: [u8; 4] = [0x7D, b'S', b'D', b'Y'];

pub const TAG_COMMAND: u8 = 0x01;
pub const TAG_STATE: u8 = 0x02;
pub const TAG_INFO: u8 = 0x03;
pub const TAG_PING: u8 = 0x04;
pub const TAG_PONG: u8 = 0x05;

/// Envelope carried inside Soundy SysEx messages.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiPacket {
    Command(MixerCommand),
    State(Box<DesktopState>),
    Info(Box<InfoResponse>),
    Ping(u32),
    Pong(u32),
    ControlChange { channel: u8, controller: u8, value: u8 },
    NoteOn { channel: u8, note: u8, velocity: u8 },
}

/// Packs arbitrary 8-bit bytes into 7-bit-safe SysEx data.
/// Groups up to 7 source bytes preceded by 1 header byte storing their MSBs (`bit i` = MSB of `src[i]`).
pub fn pack_7bit(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + (raw.len() / 7) + 2);
    for chunk in raw.chunks(7) {
        let mut msbs = 0u8;
        for (i, &b) in chunk.iter().enumerate() {
            if b & 0x80 != 0 {
                msbs |= 1 << i;
            }
        }
        out.push(msbs & 0x7F);
        for &b in chunk {
            out.push(b & 0x7F);
        }
    }
    out
}

/// Unpacks 7-bit SysEx data produced by [`pack_7bit`].
pub fn unpack_7bit(packed: &[u8]) -> Option<Vec<u8>> {
    if packed.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity(packed.len());
    let mut idx = 0usize;
    while idx < packed.len() {
        let msbs = packed[idx];
        if msbs & 0x80 != 0 {
            return None;
        }
        idx += 1;
        let remain = (packed.len() - idx).min(7);
        if remain == 0 {
            return None;
        }
        for i in 0..remain {
            let b = packed[idx + i];
            if b & 0x80 != 0 {
                return None;
            }
            let hi = if (msbs & (1 << i)) != 0 { 0x80 } else { 0 };
            out.push(b | hi);
        }
        idx += remain;
    }
    Some(out)
}

fn xor_checksum(tag: u8, data: &[u8]) -> u8 {
    let mut acc = tag & 0x7F;
    for &b in data {
        acc ^= b & 0x7F;
    }
    acc & 0x7F
}

fn encode_sysex(tag: u8, payload: &[u8]) -> Vec<u8> {
    let packed = pack_7bit(payload);
    let csum = xor_checksum(tag, &packed);
    let mut out = Vec::with_capacity(7 + packed.len());
    out.push(SYSEX_START);
    out.extend_from_slice(&SYSEX_MFR_ID);
    out.push(tag & 0x7F);
    out.extend_from_slice(&packed);
    out.push(csum);
    out.push(SYSEX_END);
    out
}

pub fn encode_command_sysex(cmd: &MixerCommand) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(cmd).ok()?;
    Some(encode_sysex(TAG_COMMAND, &bytes))
}

pub fn encode_state_sysex(state: &DesktopState) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(state).ok()?;
    Some(encode_sysex(TAG_STATE, &bytes))
}

pub fn encode_info_sysex(info: &InfoResponse) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(info).ok()?;
    Some(encode_sysex(TAG_INFO, &bytes))
}

pub fn encode_ping_sysex(seq: u32) -> Vec<u8> {
    encode_sysex(TAG_PING, &seq.to_le_bytes())
}

pub fn encode_pong_sysex(seq: u32) -> Vec<u8> {
    encode_sysex(TAG_PONG, &seq.to_le_bytes())
}

/// Decodes a complete `[0xF0, ..., 0xF7]` SysEx message if it matches Soundy's framing.
pub fn decode_sysex(frame: &[u8]) -> Option<MidiPacket> {
    if frame.len() < 8 || frame[0] != SYSEX_START || *frame.last()? != SYSEX_END {
        return None;
    }
    if frame[1..5] != SYSEX_MFR_ID {
        return None;
    }
    let tag = frame[5];
    let body = &frame[6..frame.len() - 1];
    if body.is_empty() {
        return None;
    }
    let (packed, csum) = (&body[..body.len() - 1], body[body.len() - 1]);
    if xor_checksum(tag, packed) != (csum & 0x7F) {
        return None;
    }
    let raw = unpack_7bit(packed)?;
    match tag {
        TAG_COMMAND => serde_json::from_slice::<MixerCommand>(&raw)
            .ok()
            .map(MidiPacket::Command),
        TAG_STATE => serde_json::from_slice::<DesktopState>(&raw)
            .ok()
            .map(|s| MidiPacket::State(Box::new(s))),
        TAG_INFO => serde_json::from_slice::<InfoResponse>(&raw)
            .ok()
            .map(|i| MidiPacket::Info(Box::new(i))),
        TAG_PING if raw.len() == 4 => {
            Some(MidiPacket::Ping(u32::from_le_bytes(raw.try_into().ok()?)))
        }
        TAG_PONG if raw.len() == 4 => {
            Some(MidiPacket::Pong(u32::from_le_bytes(raw.try_into().ok()?)))
        }
        _ => None,
    }
}

/// Decodes a compact 3-byte MIDI 1.0 CC or NoteOn shortcut into a [`MidiPacket`].
pub fn decode_channel_message(status: u8, d1: u8, d2: u8) -> Option<MidiPacket> {
    let kind = status & 0xF0;
    let channel = status & 0x0F;
    match kind {
        0xB0 => Some(MidiPacket::ControlChange {
            channel,
            controller: d1 & 0x7F,
            value: d2 & 0x7F,
        }),
        0x90 if (d2 & 0x7F) > 0 => Some(MidiPacket::NoteOn {
            channel,
            note: d1 & 0x7F,
            velocity: d2 & 0x7F,
        }),
        _ => None,
    }
}

/// Stateful incremental MIDI byte parser that tolerates arbitrarily chunked USB MIDI transfers.
#[derive(Default)]
pub struct MidiStreamParser {
    in_sysex: bool,
    sysex_buf: Vec<u8>,
    short_buf: [u8; 3],
    short_len: u8,
    short_expected: u8,
}

impl MidiStreamParser {
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<MidiPacket> {
        let mut out = Vec::new();
        for &b in bytes {
            // System real-time messages (0xF8..=0xFF) can be interleaved anywhere cleanly.
            if b >= 0xF8 {
                continue;
            }
            if b == SYSEX_START {
                self.in_sysex = true;
                self.sysex_buf.clear();
                self.sysex_buf.push(b);
                self.short_len = 0;
                continue;
            }
            if b == SYSEX_END {
                if self.in_sysex {
                    self.sysex_buf.push(b);
                    if let Some(pkt) = decode_sysex(&self.sysex_buf) {
                        out.push(pkt);
                    }
                    self.sysex_buf.clear();
                    self.in_sysex = false;
                }
                continue;
            }
            if b & 0x80 != 0 {
                // Status byte aborts incomplete SysEx cleanly.
                self.in_sysex = false;
                self.sysex_buf.clear();
                self.short_buf[0] = b;
                self.short_len = 1;
                self.short_expected = match b & 0xF0 {
                    0xC0 | 0xD0 => 2,
                    0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => 3,
                    _ => 0,
                };
                continue;
            }
            if self.in_sysex {
                if self.sysex_buf.len() < 128 * 1024 {
                    self.sysex_buf.push(b);
                } else {
                    // Guard against runaway SysEx buffer.
                    self.in_sysex = false;
                    self.sysex_buf.clear();
                }
                continue;
            }
            if self.short_expected > 0 && self.short_len > 0 {
                let idx = self.short_len as usize;
                self.short_buf[idx] = b;
                self.short_len += 1;
                if self.short_len == self.short_expected {
                    if self.short_expected == 3 {
                        if let Some(pkt) = decode_channel_message(
                            self.short_buf[0],
                            self.short_buf[1],
                            self.short_buf[2],
                        ) {
                            out.push(pkt);
                        }
                    }
                    // Preserve running status length=1 for consecutive MIDI messages.
                    self.short_len = 1;
                }
            }
        }
        out
    }
}

/// Optional status snapshot surfaced in Desktop & Android USB UIs.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiStatusSummary {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub active_device: Option<String>,
    pub rx_count: u64,
    pub tx_count: u64,
    pub note: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{MixerPermission, SceneState, TrackState};

    #[test]
    fn roundtrips_command_state_and_info_over_sysex() {
        let cmd = MixerCommand::Play {
            track_id: "0123456789ab".into(),
            scene_id: Some("scene1".into()),
        };
        let bytes = encode_command_sysex(&cmd).unwrap();
        assert!(bytes[1..bytes.len() - 1].iter().all(|&b| b < 0x80));
        assert_eq!(decode_sysex(&bytes), Some(MidiPacket::Command(cmd)));

        let state = DesktopState {
            master: 0.72,
            master_muted: true,
            master_peak: 0.91,
            master_clipping: true,
            tracks: vec![TrackState {
                iid: 7,
                track_id: "abcdef012345".into(),
                name: "Thundér Ω🎵".into(), // multi-byte UTF-8 exercises MSB packing!
                scene: Some("Storm".into()),
                gain: 1.25,
                muted: false,
                looping: true,
                duration: 12.5,
                pos: 3.1,
                peak: 0.65,
                pending_delay: 0.0,
            }],
            scene: SceneState {
                key: Some("s1".into()),
                label: "Act 1".into(),
                index: 1,
                total: 2,
            },
            next_scene: None,
            library_count: 14,
            theme: Some(crate::ThemeConfig::default()),
            sent_at: 123456,
        };
        let state_bytes = encode_state_sysex(&state).unwrap();
        assert!(state_bytes[1..state_bytes.len() - 1].iter().all(|&b| b < 0x80));
        assert_eq!(
            decode_sysex(&state_bytes),
            Some(MidiPacket::State(Box::new(state)))
        );

        let info = InfoResponse {
            library_dir: "C:/Shows/Test".into(),
            port: 4400,
            lan_url: "http://192.168.1.10:4400/mixer".into(),
            version: "0.5.0".into(),
            discovery: Some(4401),
            apk: None,
            pin_required: true,
            permission: MixerPermission::MixerOnly,
        };
        let info_bytes = encode_info_sysex(&info).unwrap();
        assert_eq!(
            decode_sysex(&info_bytes),
            Some(MidiPacket::Info(Box::new(info)))
        );
    }

    #[test]
    fn parses_fragmented_sysex_and_cc_shortcuts() {
        let mut parser = MidiStreamParser::default();
        let mut stream = Vec::new();
        stream.extend_from_slice(&encode_ping_sysex(42));
        stream.extend_from_slice(&[0xB0, 0x07, 100]); // Master CC
        stream.extend_from_slice(&[0xF8]); // MIDI clock tick inside stream
        stream.extend_from_slice(&[0x90, 12, 127]); // NoteOn trigger
        stream.extend_from_slice(&encode_pong_sysex(99));

        let mut packets = Vec::new();
        for chunk in stream.chunks(5) {
            packets.extend(parser.push_bytes(chunk));
        }
        assert_eq!(
            packets,
            vec![
                MidiPacket::Ping(42),
                MidiPacket::ControlChange {
                    channel: 0,
                    controller: 7,
                    value: 100
                },
                MidiPacket::NoteOn {
                    channel: 0,
                    note: 12,
                    velocity: 127
                },
                MidiPacket::Pong(99),
            ]
        );
    }

    #[test]
    fn rejects_corrupt_or_foreign_sysex() {
        let mut bad = encode_ping_sysex(5);
        let flip = bad.len() - 2;
        bad[flip] ^= 0x01; // Corrupt checksum
        assert_eq!(decode_sysex(&bad), None);
        assert_eq!(decode_sysex(&[0xF0, 0x7E, 0x00, 0x01, 0xF7]), None);
    }
}
