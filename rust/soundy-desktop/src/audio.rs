//! In-memory decode and playback for the desktop soundboard.
//!
//! Every library sound is decoded once into a `SamplesBuffer` when it arrives
//! from the server, so a pad press starts a new voice immediately. Each voice
//! is its own rodio `Player` connected to the shared output mixer, which gives
//! us overlapping playback, per-voice gain/mute, looping and fade-out while a
//! master volume is applied on top.
//!
//! If the machine has no audio output device (for example in a headless smoke
//! run) the engine still tracks voices and their timing, it just stays silent.

use std::io::Cursor;
use std::time::Instant;

use rodio::buffer::SamplesBuffer;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};

/// A decoded library sound. `SamplesBuffer` holds its samples behind an `Arc`,
/// so cloning it per playback voice is cheap.
#[derive(Clone)]
pub struct Decoded {
    buffer: SamplesBuffer,
    pub duration: f32,
}

impl Decoded {
    #[cfg(test)]
    pub fn channels(&self) -> usize {
        self.buffer.channels().get() as usize
    }

    #[cfg(test)]
    pub fn duration_ms(&self) -> u64 {
        (self.duration.max(0.0) * 1000.0) as u64
    }
}

/// Decodes compressed or PCM audio bytes into an in-memory buffer.
pub fn decode_audio<B>(bytes: B) -> Result<Decoded, String>
where
    B: AsRef<[u8]> + Send + Sync + 'static,
{
    let decoder = Decoder::new(Cursor::new(bytes))
        .map_err(|err| format!("decode failed: {err}"))?;
    let channels = decoder.channels();
    let sample_rate = decoder.sample_rate();
    let duration_hint = decoder.total_duration().map(|d| d.as_secs_f32());
    let samples: Vec<f32> = decoder.collect();
    if samples.is_empty() {
        return Err("decode failed: no audio samples".to_string());
    }
    let frames = samples.len() as f32 / channels.get() as f32;
    let duration = duration_hint.unwrap_or(frames / sample_rate.get() as f32);
    let buffer = SamplesBuffer::new(channels, sample_rate, samples);
    Ok(Decoded { buffer, duration })
}

/// One live sound shown in Now Playing and published to phones.
pub struct Instance {
    pub iid: u64,
    pub track_id: String,
    pub name: String,
    pub scene: Option<String>,
    pub gain: f32,
    pub muted: bool,
    pub looping: bool,
    pub duration: f32,
    started_at: Instant,
    fade_in: f32,
    smoothed_volume: f32,
    buffer: SamplesBuffer,
    player: Option<Player>,
}

struct DyingVoice {
    player: Player,
    started_at: Instant,
    fade: f32,
    start_volume: f32,
}

pub struct SoundEngine {
    sink: Option<MixerDeviceSink>,
    pub master: f32,
    seq: u64,
    instances: Vec<Instance>,
    dying: Vec<DyingVoice>,
    last_tick: Instant,
    pub audio_available: bool,
}

impl SoundEngine {
    pub fn new(master: f32) -> Self {
        let (sink, audio_available) = match DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => (Some(sink), true),
            Err(err) => {
                eprintln!("soundy-desktop: no audio output device ({err}); playback will be silent");
                (None, false)
            }
        };
        Self {
            sink,
            master: master.clamp(0.0, 1.0),
            seq: 0,
            instances: Vec::new(),
            dying: Vec::new(),
            last_tick: Instant::now(),
            audio_available,
        }
    }

    fn make_player(&self, buffer: &SamplesBuffer) -> Option<Player> {
        let sink = self.sink.as_ref()?;
        let player = Player::connect_new(sink.mixer());
        player.append(buffer.clone());
        player.set_volume(0.0);
        Some(player)
    }

    pub fn play(
        &mut self,
        decoded: &Decoded,
        track_id: &str,
        name: &str,
        scene: Option<String>,
        looping: bool,
    ) -> u64 {
        self.play_with(decoded, track_id, name, scene, 1.0, looping, 0.01)
    }

    pub fn play_with(
        &mut self,
        decoded: &Decoded,
        track_id: &str,
        name: &str,
        scene: Option<String>,
        gain: f32,
        looping: bool,
        fade_in: f32,
    ) -> u64 {
        self.seq = self.seq.wrapping_add(1).max(1);
        let iid = self.seq;
        let player = self.make_player(&decoded.buffer);
        self.instances.push(Instance {
            iid,
            track_id: track_id.to_string(),
            name: name.to_string(),
            scene,
            gain: clamp_f32(gain, 0.0, 1.5),
            muted: false,
            looping,
            duration: decoded.duration,
            started_at: Instant::now(),
            fade_in: clamp_f32(fade_in, 0.0, 10.0),
            smoothed_volume: 0.0,
            buffer: decoded.buffer.clone(),
            player,
        });
        self.tick();
        iid
    }

    pub fn rename_track(&mut self, old_id: &str, new_id: &str, new_name: &str) {
        for inst in &mut self.instances {
            if inst.track_id == old_id {
                inst.track_id = new_id.to_string();
                inst.name = new_name.to_string();
            }
        }
    }

    pub fn set_gain(&mut self, iid: u64, value: f32) -> bool {
        let Some(inst) = self.instances.iter_mut().find(|inst| inst.iid == iid) else {
            return false;
        };
        inst.gain = clamp_f32(value, 0.0, 1.5);
        true
    }

    pub fn set_muted(&mut self, iid: u64, muted: bool) -> bool {
        let Some(inst) = self.instances.iter_mut().find(|inst| inst.iid == iid) else {
            return false;
        };
        inst.muted = muted;
        true
    }

    pub fn set_loop(&mut self, iid: u64, looping: bool) -> bool {
        let Some(inst) = self.instances.iter_mut().find(|inst| inst.iid == iid) else {
            return false;
        };
        inst.looping = looping;
        true
    }

    pub fn stop(&mut self, iid: u64, fade: f32) -> bool {
        let Some(index) = self.instances.iter().position(|inst| inst.iid == iid) else {
            return false;
        };
        let inst = self.instances.remove(index);
        if let Some(player) = inst.player {
            self.dying.push(DyingVoice {
                player,
                started_at: Instant::now(),
                fade: fade.max(0.005),
                start_volume: inst.smoothed_volume.max(0.0001),
            });
        }
        true
    }

    pub fn stop_all(&mut self, fade: f32) -> usize {
        let ids: Vec<u64> = self.instances.iter().map(|inst| inst.iid).collect();
        let mut stopped = 0;
        for iid in ids {
            if self.stop(iid, fade) {
                stopped += 1;
            }
        }
        stopped
    }

    pub fn stop_track(&mut self, track_id: &str, fade: f32) -> usize {
        let ids: Vec<u64> = self
            .instances
            .iter()
            .filter(|inst| inst.track_id == track_id)
            .map(|inst| inst.iid)
            .collect();
        let mut stopped = 0;
        for iid in ids {
            if self.stop(iid, fade) {
                stopped += 1;
            }
        }
        stopped
    }

    pub fn set_master(&mut self, value: f32) {
        self.master = clamp_f32(value, 0.0, 1.0);
    }

    pub fn list(&self) -> &[Instance] {
        &self.instances
    }

    pub fn active_count(&self) -> usize {
        self.instances.len()
    }

    pub fn find(&self, iid: u64) -> Option<&Instance> {
        self.instances.iter().find(|inst| inst.iid == iid)
    }

    pub fn count_for_track(&self, track_id: &str) -> usize {
        self.instances
            .iter()
            .filter(|inst| inst.track_id == track_id)
            .count()
    }

    pub fn position(&self, iid: u64) -> f32 {
        let Some(inst) = self.find(iid) else {
            return 0.0;
        };
        let elapsed = inst.started_at.elapsed().as_secs_f32();
        if inst.looping && inst.duration > 0.0 {
            elapsed % inst.duration
        } else {
            elapsed.min(inst.duration)
        }
    }

    /// Advances fades, applies volumes and retires finished voices. Call this
    /// regularly (the UI requests a repaint every 50 ms while open).
    pub fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().clamp(0.0, 0.25);
        self.last_tick = now;

        let mut finished: Vec<usize> = Vec::new();
        let master = self.master;
        let sink = self.sink.as_ref();
        for (index, inst) in self.instances.iter_mut().enumerate() {
            let elapsed = inst.started_at.elapsed().as_secs_f32();

            let ended = match &inst.player {
                Some(player) => player.empty(),
                None => !inst.looping && inst.duration > 0.0 && elapsed >= inst.duration,
            };
            if ended {
                if inst.looping {
                    if inst.player.is_some() {
                        if let Some(sink) = sink {
                            let player = Player::connect_new(sink.mixer());
                            player.append(inst.buffer.clone());
                            player.set_volume(inst.smoothed_volume);
                            inst.player = Some(player);
                        }
                    }
                } else {
                    finished.push(index);
                }
            }

            let fade = if inst.fade_in > 0.0 {
                (elapsed / inst.fade_in).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let base_gain = if inst.muted {
                0.0
            } else {
                inst.gain.clamp(0.0, 1.5)
            };
            let target = base_gain * master * fade;
            let alpha = 1.0 - (-dt / 0.012).exp();
            inst.smoothed_volume += (target - inst.smoothed_volume) * alpha;
            if target <= 0.0001 && inst.smoothed_volume < 0.0005 {
                inst.smoothed_volume = 0.0;
            }
            if let Some(player) = &inst.player {
                player.set_volume(inst.smoothed_volume);
            }
        }
        if !finished.is_empty() {
            let mut keep = Vec::with_capacity(self.instances.len() - finished.len());
            for (index, inst) in self.instances.drain(..).enumerate() {
                if !finished.contains(&index) {
                    keep.push(inst);
                }
            }
            self.instances = keep;
        }

        let mut dying_done: Vec<usize> = Vec::new();
        for (index, voice) in self.dying.iter_mut().enumerate() {
            let t = (voice.started_at.elapsed().as_secs_f32() / voice.fade).clamp(0.0, 1.0);
            let volume = voice.start_volume * (1.0 - t) * master;
            voice.player.set_volume(volume.max(0.0));
            if t >= 1.0 {
                dying_done.push(index);
            }
        }
        if !dying_done.is_empty() {
            let mut keep = Vec::with_capacity(self.dying.len() - dying_done.len());
            for (index, voice) in self.dying.drain(..).enumerate() {
                if dying_done.contains(&index) {
                    voice.player.stop();
                } else {
                    keep.push(voice);
                }
            }
            self.dying = keep;
        }
    }
}

fn clamp_f32(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.max(min).min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tiny_wav() -> Vec<u8> {
        // 0.25 s of mono 8 kHz 16-bit silence with a valid WAV header.
        let sample_rate: u32 = 8000;
        let samples: u32 = 2000;
        let data_len = samples * 2;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.resize(out.len() + data_len as usize, 0);
        out
    }

    #[test]
    fn decodes_wav_duration() {
        let decoded = decode_audio(tiny_wav()).expect("wav decodes");
        assert!((decoded.duration - 0.25).abs() < 0.02, "duration {}", decoded.duration);
    }

    #[test]
    fn voice_lifecycle_without_audio_device() {
        let mut engine = SoundEngine::new(0.8);
        if engine.audio_available {
            // Do not require an output device in tests, but if one exists the
            // lifecycle below still applies.
        }
        let decoded = decode_audio(tiny_wav()).unwrap();
        let iid = engine.play(&decoded, "abc123abc123", "Tiny", Some("Scene".into()), false);
        assert_eq!(engine.active_count(), 1);
        assert_eq!(engine.count_for_track("abc123abc123"), 1);
        assert!(engine.set_gain(iid, 0.5));
        assert!(engine.set_muted(iid, true));
        assert!(engine.set_loop(iid, true));
        assert!(engine.set_muted(iid, false));
        assert!(engine.set_loop(iid, false));
        let stopped = engine.stop(iid, 0.05);
        assert!(stopped);
        assert_eq!(engine.active_count(), 0);
        assert!(!engine.stop(iid, 0.05));
    }

    #[test]
    fn playing_twice_overlaps_instances() {
        let mut engine = SoundEngine::new(0.8);
        let decoded = decode_audio(tiny_wav()).unwrap();
        let a = engine.play(&decoded, "abc123abc123", "Tiny", None, false);
        let b = engine.play(&decoded, "abc123abc123", "Tiny", None, true);
        assert_ne!(a, b);
        assert_eq!(engine.count_for_track("abc123abc123"), 2);
        assert!(engine.find(b).unwrap().looping);
        assert_eq!(engine.stop_track("abc123abc123", 0.05), 2);
        assert_eq!(engine.active_count(), 0);
    }

    #[test]
    fn non_loop_voice_ends_by_itself() {
        let mut engine = SoundEngine::new(1.0);
        let decoded = decode_audio(tiny_wav()).unwrap();
        let iid = engine.play(&decoded, "abc123abc123", "Tiny", None, false);
        let deadline = std::time::Instant::now() + Duration::from_millis(1500);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
            engine.tick();
            if engine.find(iid).is_none() {
                break;
            }
        }
        assert!(engine.find(iid).is_none());
        assert_eq!(engine.active_count(), 0);
    }

    #[test]
    fn loop_voice_keeps_running() {
        let mut engine = SoundEngine::new(1.0);
        let decoded = decode_audio(tiny_wav()).unwrap();
        let iid = engine.play(&decoded, "abc123abc123", "Tiny", None, true);
        std::thread::sleep(Duration::from_millis(320));
        engine.tick();
        assert!(engine.find(iid).is_some());
        assert_eq!(engine.active_count(), 1);
        engine.stop(iid, 0.01);
        assert_eq!(engine.active_count(), 0);
    }

    #[test]
    fn decoded_keeps_channel_layout() {
        let decoded = decode_audio(tiny_wav()).unwrap();
        assert_eq!(decoded.channels(), 1);
        assert!(decoded.duration_ms() >= 240 && decoded.duration_ms() <= 260);
    }
}
