//! In-memory decode and playback for the desktop soundboard.
//!
//! Every library sound is decoded once into a `SamplesBuffer` when it arrives
//! from the server, so a pad press starts a new voice immediately. Each voice
//! wraps a metered `rodio::Player` connected to the active output mixer, giving
//! us overlapping playback, per-voice gain/mute, looping, real-time VU metering,
//! seeking, fade-in/fade-out, delayed triggers, auto-ducking, and PFL cueing.

use std::io::Cursor;
use std::num::NonZero;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait};
use rodio::buffer::SamplesBuffer;
use rodio::source::SeekError;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use soundy_core::DuckRole;

/// A decoded library sound. `SamplesBuffer` holds its samples behind an `Arc`,
/// so cloning it per playback voice is cheap.
#[derive(Clone)]
pub struct Decoded {
    buffer: SamplesBuffer,
    pub duration: f32,
    pub peaks: Arc<[f32]>,
    pub max_peak: f32,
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

fn compute_waveform_peaks(samples: &[f32], channels: usize, buckets: usize) -> (Arc<[f32]>, f32) {
    let ch = channels.max(1);
    let total_frames = samples.len() / ch;
    let bucket_count = buckets.max(8);
    if total_frames == 0 {
        return (Arc::from(vec![0.0; bucket_count]), 0.0);
    }
    let mut out = vec![0.0f32; bucket_count];
    let mut global_max = 0.0f32;
    for (b_idx, slot) in out.iter_mut().enumerate() {
        let start_frame = (b_idx * total_frames) / bucket_count;
        let end_frame = (((b_idx + 1) * total_frames) / bucket_count).max(start_frame + 1).min(total_frames);
        let mut peak = 0.0f32;
        for frame in start_frame..end_frame {
            let base = frame * ch;
            for c in 0..ch {
                if let Some(&s) = samples.get(base + c) {
                    let abs = s.abs();
                    if abs > peak {
                        peak = abs;
                    }
                }
            }
        }
        if peak > global_max {
            global_max = peak;
        }
        *slot = peak;
    }
    if global_max > 0.001 {
        for slot in &mut out {
            *slot = (*slot / global_max).clamp(0.0, 1.0);
        }
    }
    (Arc::from(out), global_max)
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
    let (peaks, max_peak) = compute_waveform_peaks(&samples, channels.get() as usize, 96);
    let frames = samples.len() as f32 / channels.get() as f32;
    let duration = duration_hint.unwrap_or(frames / sample_rate.get() as f32);
    let buffer = SamplesBuffer::new(channels, sample_rate, samples);
    Ok(Decoded {
        buffer,
        duration,
        peaks,
        max_peak,
    })
}

/// Enumerates usable output device names on the host.
pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for dev in devices {
        if let Ok(desc) = dev.description() {
            let name = desc.name().trim().to_string();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

#[derive(Clone, Debug, Default)]
pub struct AudioTelemetry {
    pub main_sample_rate: u32,
    pub main_channels: u16,
    pub cue_sample_rate: u32,
    pub cue_channels: u16,
    pub clip_count: u64,
    pub tick_ms_avg: f32,
    pub tick_ms_max: f32,
    pub active_voices: usize,
    pub dying_voices: usize,
}

fn open_sink_named(preferred: Option<&str>) -> Option<(MixerDeviceSink, u32, u16)> {
    if let Some(target) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(devices) = cpal::default_host().output_devices() {
            for dev in devices {
                let matches = dev
                    .description()
                    .map(|d| d.name().eq_ignore_ascii_case(target))
                    .unwrap_or(false);
                if matches {
                    let cfg = dev.default_output_config().ok();
                    let sr = cfg.as_ref().map(|c| c.sample_rate()).unwrap_or(48_000);
                    let ch = cfg.as_ref().map(|c| c.channels()).unwrap_or(2);
                    if let Ok(builder) = DeviceSinkBuilder::from_device(dev) {
                        if let Ok(sink) = builder.open_sink_or_fallback() {
                            return Some((sink, sr, ch));
                        }
                    }
                }
            }
        }
    }
    let default_dev = cpal::default_host().default_output_device();
    let cfg = default_dev.and_then(|d| d.default_output_config().ok());
    let sr = cfg.as_ref().map(|c| c.sample_rate()).unwrap_or(48_000);
    let ch = cfg.as_ref().map(|c| c.channels()).unwrap_or(2);
    DeviceSinkBuilder::open_default_sink()
        .ok()
        .map(|s| (s, sr, ch))
}

/// Builds a short clean two-note chime buffer for testing output device routing.
pub fn build_test_chime() -> Decoded {
    let sample_rate = 48_000u32;
    let total = (sample_rate as f32 * 0.42) as usize;
    let mut samples = Vec::with_capacity(total * 2);
    for i in 0..total {
        let t = i as f32 / sample_rate as f32;
        let freq = if t < 0.16 { 523.25 } else { 659.25 };
        let local_t = if t < 0.16 { t } else { t - 0.16 };
        let seg_len = if t < 0.16 { 0.16 } else { 0.26 };
        let env = (local_t / 0.015).min(1.0) * (1.0 - local_t / seg_len).max(0.0).powf(1.5);
        let v = (2.0 * std::f32::consts::PI * freq * t).sin() * 0.28 * env;
        samples.push(v);
        samples.push(v);
    }
    let (peaks, max_peak) = compute_waveform_peaks(&samples, 2, 96);
    let buffer = SamplesBuffer::new(NonZero::new(2).unwrap(), NonZero::new(sample_rate).unwrap(), samples);
    Decoded {
        buffer,
        duration: 0.42,
        peaks,
        max_peak,
    }
}

/// Lock-free peak-metering wrapper around any `rodio::Source`.
struct MeteredSource<S> {
    inner: S,
    peak_bits: Arc<AtomicU32>,
    local_peak: f32,
    sample_counter: u16,
}

impl<S> MeteredSource<S> {
    fn new(inner: S, peak_bits: Arc<AtomicU32>) -> Self {
        Self {
            inner,
            peak_bits,
            local_peak: 0.0,
            sample_counter: 0,
        }
    }

    #[inline]
    fn flush_peak(&mut self) {
        let bits = self.local_peak.to_bits();
        loop {
            let cur = self.peak_bits.load(Ordering::Relaxed);
            if f32::from_bits(cur) >= self.local_peak {
                break;
            }
            if self
                .peak_bits
                .compare_exchange_weak(cur, bits, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                break;
            }
        }
        self.local_peak = 0.0;
    }
}

impl<S: Source> Iterator for MeteredSource<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let s = self.inner.next()?;
        let abs = s.abs();
        if abs > self.local_peak {
            self.local_peak = abs;
        }
        self.sample_counter = self.sample_counter.wrapping_add(1);
        if self.sample_counter & 127 == 0 {
            self.flush_peak();
        }
        Some(s)
    }
}

impl<S: Source> Source for MeteredSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> NonZero<u16> {
        self.inner.channels()
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(pos)
    }
}

#[derive(Clone, Debug)]
pub struct PlayOptions {
    pub gain: f32,
    pub looping: bool,
    pub fade_in: f32,
    pub fade_out: f32,
    pub delay_secs: f32,
    pub duck_role: DuckRole,
    pub duck_depth: f32,
}

impl Default for PlayOptions {
    fn default() -> Self {
        Self {
            gain: 1.0,
            looping: false,
            fade_in: 0.01,
            fade_out: 0.08,
            delay_secs: 0.0,
            duck_role: DuckRole::Normal,
            duck_depth: 0.25,
        }
    }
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
    pub peak: f32,
    pub fade_out: f32,
    pub duck_role: DuckRole,
    pub duck_depth: f32,
    pub pending_delay: f32,
    start_at: Instant,
    started_at: Instant,
    base_pos: f32,
    resumed_at: Instant,
    fade_in: f32,
    smoothed_volume: f32,
    duck_envelope: f32,
    raw_peak: Arc<AtomicU32>,
    buffer: SamplesBuffer,
    player: Option<Player>,
}

struct DyingVoice {
    player: Player,
    started_at: Instant,
    fade: f32,
    start_volume: f32,
}

struct CueVoice {
    player: Player,
}

pub struct SoundEngine {
    sink: Option<MixerDeviceSink>,
    cue_sink: Option<MixerDeviceSink>,
    main_device: Option<String>,
    cue_device: Option<String>,
    pub master: f32,
    pub master_muted: bool,
    pub master_peak: f32,
    pub master_clipping: bool,
    clip_until: Option<Instant>,
    seq: u64,
    instances: Vec<Instance>,
    dying: Vec<DyingVoice>,
    cues: Vec<CueVoice>,
    last_tick: Instant,
    pub audio_available: bool,
    pub cue_available: bool,
    pub telemetry: AudioTelemetry,
    was_clipping: bool,
}

impl SoundEngine {
    #[allow(dead_code)]
    pub fn new(master: f32) -> Self {
        Self::with_devices(master, None, None)
    }

    pub fn with_devices(
        master: f32,
        main_device: Option<String>,
        cue_device: Option<String>,
    ) -> Self {
        let opened_main = open_sink_named(main_device.as_deref());
        let (sink, main_sample_rate, main_channels) = match opened_main {
            Some((s, sr, ch)) => (Some(s), sr, ch),
            None => (None, 0, 0),
        };
        let audio_available = sink.is_some();
        if !audio_available {
            eprintln!("soundy-desktop: no audio output device; playback will be silent");
        }
        let opened_cue = cue_device
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|name| open_sink_named(Some(name)));
        let (cue_sink, cue_sample_rate, cue_channels) = match opened_cue {
            Some((s, sr, ch)) => (Some(s), sr, ch),
            None => (None, 0, 0),
        };
        let cue_available = cue_sink.is_some();
        Self {
            sink,
            cue_sink,
            main_device,
            cue_device,
            master: master.clamp(0.0, 1.0),
            master_muted: false,
            master_peak: 0.0,
            master_clipping: false,
            clip_until: None,
            seq: 0,
            instances: Vec::new(),
            dying: Vec::new(),
            cues: Vec::new(),
            last_tick: Instant::now(),
            audio_available,
            cue_available,
            telemetry: AudioTelemetry {
                main_sample_rate,
                main_channels,
                cue_sample_rate,
                cue_channels,
                ..Default::default()
            },
            was_clipping: false,
        }
    }

    pub fn main_device(&self) -> Option<&str> {
        self.main_device.as_deref()
    }

    pub fn cue_device(&self) -> Option<&str> {
        self.cue_device.as_deref()
    }

    pub fn set_output_devices(
        &mut self,
        main_device: Option<String>,
        cue_device: Option<String>,
    ) {
        self.main_device = main_device.filter(|s| !s.trim().is_empty());
        self.cue_device = cue_device.filter(|s| !s.trim().is_empty());
        let _ = self.stop_all(0.05);
        self.stop_all_cues();
        let (sink, main_sr, main_ch) = match open_sink_named(self.main_device.as_deref()) {
            Some((s, sr, ch)) => (Some(s), sr, ch),
            None => (None, 0, 0),
        };
        self.sink = sink;
        self.audio_available = self.sink.is_some();
        let (cue_sink, cue_sr, cue_ch) = match self
            .cue_device
            .as_deref()
            .and_then(|name| open_sink_named(Some(name)))
        {
            Some((s, sr, ch)) => (Some(s), sr, ch),
            None => (None, 0, 0),
        };
        self.cue_sink = cue_sink;
        self.cue_available = self.cue_sink.is_some();
        self.telemetry.main_sample_rate = main_sr;
        self.telemetry.main_channels = main_ch;
        self.telemetry.cue_sample_rate = cue_sr;
        self.telemetry.cue_channels = cue_ch;
    }

    /// Plays a gentle test chime onto either Main Out (`to_cue = false`) or PFL Cue (`to_cue = true`).
    pub fn play_test_chime(&mut self, to_cue: bool) -> bool {
        let chime = build_test_chime();
        if to_cue {
            self.preview_cue(&chime, 0.9)
        } else {
            let Some(sink) = &self.sink else {
                return false;
            };
            let player = Player::connect_new(sink.mixer());
            player.append(chime.buffer);
            player.set_volume(if self.master_muted { 0.0 } else { self.master.max(0.25) });
            self.cues.push(CueVoice { player });
            true
        }
    }

    fn make_player(&self, buffer: &SamplesBuffer, peak_bits: Arc<AtomicU32>) -> Option<Player> {
        let sink = self.sink.as_ref()?;
        let player = Player::connect_new(sink.mixer());
        player.append(MeteredSource::new(buffer.clone(), peak_bits));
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
        self.play_with_options(
            decoded,
            track_id,
            name,
            scene,
            PlayOptions {
                looping,
                ..Default::default()
            },
        )
    }

    #[allow(dead_code)]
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
        self.play_with_options(
            decoded,
            track_id,
            name,
            scene,
            PlayOptions {
                gain,
                looping,
                fade_in,
                ..Default::default()
            },
        )
    }

    pub fn play_with_options(
        &mut self,
        decoded: &Decoded,
        track_id: &str,
        name: &str,
        scene: Option<String>,
        opts: PlayOptions,
    ) -> u64 {
        self.seq = self.seq.wrapping_add(1).max(1);
        let iid = self.seq;
        let now = Instant::now();
        let delay = clamp_f32(opts.delay_secs, 0.0, 30.0);
        let raw_peak = Arc::new(AtomicU32::new(0));
        let player = if delay <= 0.005 {
            self.make_player(&decoded.buffer, raw_peak.clone())
        } else {
            None
        };
        let start_at = if delay <= 0.005 {
            now
        } else {
            now + Duration::from_secs_f32(delay)
        };
        self.instances.push(Instance {
            iid,
            track_id: track_id.to_string(),
            name: name.to_string(),
            scene,
            gain: clamp_f32(opts.gain, 0.0, 1.5),
            muted: false,
            looping: opts.looping,
            duration: decoded.duration,
            peak: 0.0,
            fade_out: clamp_f32(opts.fade_out, 0.0, 10.0),
            duck_role: opts.duck_role,
            duck_depth: clamp_f32(opts.duck_depth, 0.05, 1.0),
            pending_delay: if delay > 0.005 { delay } else { 0.0 },
            start_at,
            started_at: start_at,
            base_pos: 0.0,
            resumed_at: start_at,
            fade_in: clamp_f32(opts.fade_in, 0.0, 10.0),
            smoothed_volume: 0.0,
            duck_envelope: 1.0,
            raw_peak,
            buffer: decoded.buffer.clone(),
            player,
        });
        self.tick();
        iid
    }

    /// Plays a preview onto the headphone cue (`cue_sink`) without touching
    /// main output or remote state. Returns `false` if no cue sink is configured.
    pub fn preview_cue(&mut self, decoded: &Decoded, gain: f32) -> bool {
        self.stop_all_cues();
        let Some(sink) = &self.cue_sink else {
            return false;
        };
        let player = Player::connect_new(sink.mixer());
        player.append(decoded.buffer.clone());
        player.set_volume(clamp_f32(gain, 0.0, 1.5));
        self.cues.push(CueVoice { player });
        true
    }

    pub fn stop_all_cues(&mut self) {
        for cue in self.cues.drain(..) {
            cue.player.stop();
        }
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

    pub fn seek(&mut self, iid: u64, pos_secs: f32) -> bool {
        let Some(inst) = self.instances.iter_mut().find(|inst| inst.iid == iid) else {
            return false;
        };
        if inst.pending_delay > 0.0 {
            return false;
        }
        let max_pos = (inst.duration - 0.05).max(0.0);
        let target = clamp_f32(pos_secs, 0.0, max_pos);
        if let Some(player) = &inst.player {
            let dur = Duration::from_secs_f32(target);
            if player.try_seek(dur).is_err() {
                if let Some(sink) = &self.sink {
                    player.stop();
                    let next = Player::connect_new(sink.mixer());
                    let mut source = inst.buffer.clone();
                    let _ = source.try_seek(dur);
                    next.append(MeteredSource::new(source, inst.raw_peak.clone()));
                    next.set_volume(inst.smoothed_volume);
                    inst.player = Some(next);
                }
            }
        }
        inst.base_pos = target;
        inst.resumed_at = Instant::now();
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

    pub fn stop_with_default_fade(&mut self, iid: u64) -> bool {
        let fade = self.find(iid).map(|i| i.fade_out).unwrap_or(0.08);
        self.stop(iid, fade)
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

    pub fn stop_track(&mut self, track_id: &str, fade_override: Option<f32>) -> usize {
        let targets: Vec<(u64, f32)> = self
            .instances
            .iter()
            .filter(|inst| inst.track_id == track_id)
            .map(|inst| (inst.iid, fade_override.unwrap_or(inst.fade_out)))
            .collect();
        let mut stopped = 0;
        for (iid, fade) in targets {
            if self.stop(iid, fade) {
                stopped += 1;
            }
        }
        stopped
    }

    pub fn set_master(&mut self, value: f32) {
        self.master = clamp_f32(value, 0.0, 1.0);
    }

    pub fn set_master_muted(&mut self, muted: bool) {
        self.master_muted = muted;
    }

    pub fn clear_clip_warning(&mut self) {
        self.master_clipping = false;
        self.clip_until = None;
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
        if inst.pending_delay > 0.0 {
            return 0.0;
        }
        let elapsed = inst.base_pos + inst.resumed_at.elapsed().as_secs_f32();
        if inst.looping && inst.duration > 0.0 {
            elapsed % inst.duration
        } else {
            elapsed.min(inst.duration)
        }
    }

    /// Advances delays, ducking envelopes, fades, meters and retires finished voices.
    pub fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().clamp(0.0, 0.25);
        self.last_tick = now;

        // Prune finished cue previews.
        self.cues.retain(|cue| !cue.player.empty());

        // Check if any unmuted non-delayed DuckOthers voice is active.
        let mut active_duck_target = 1.0f32;
        for inst in &self.instances {
            if inst.pending_delay <= 0.0
                && !inst.muted
                && inst.duck_role == DuckRole::DuckOthers
                && inst.gain > 0.01
            {
                active_duck_target = active_duck_target.min(inst.duck_depth.clamp(0.05, 1.0));
            }
        }

        let mut finished: Vec<usize> = Vec::new();
        let effective_master = if self.master_muted { 0.0 } else { self.master };
        let sink = self.sink.as_ref();
        let mut combined_peak = 0.0f32;

        for (index, inst) in self.instances.iter_mut().enumerate() {
            // Check pending delay trigger first.
            if inst.pending_delay > 0.0 {
                if now >= inst.start_at {
                    inst.pending_delay = 0.0;
                    inst.started_at = now;
                    inst.resumed_at = now;
                    inst.base_pos = 0.0;
                    if let Some(sink) = sink {
                        let player = Player::connect_new(sink.mixer());
                        player.append(MeteredSource::new(
                            inst.buffer.clone(),
                            inst.raw_peak.clone(),
                        ));
                        player.set_volume(0.0);
                        inst.player = Some(player);
                    }
                } else {
                    inst.pending_delay = (inst.start_at - now).as_secs_f32().max(0.0);
                    inst.peak = 0.0;
                    continue;
                }
            }

            let play_elapsed = inst.base_pos + inst.resumed_at.elapsed().as_secs_f32();
            let env_elapsed = inst.started_at.elapsed().as_secs_f32();

            let ended = match &inst.player {
                Some(player) => player.empty(),
                None => !inst.looping && inst.duration > 0.0 && play_elapsed >= inst.duration,
            };
            if ended {
                if inst.looping {
                    inst.base_pos = 0.0;
                    inst.resumed_at = now;
                    if inst.player.is_some() {
                        if let Some(sink) = sink {
                            let player = Player::connect_new(sink.mixer());
                            player.append(MeteredSource::new(
                                inst.buffer.clone(),
                                inst.raw_peak.clone(),
                            ));
                            player.set_volume(inst.smoothed_volume);
                            inst.player = Some(player);
                        }
                    }
                } else {
                    finished.push(index);
                    continue;
                }
            }

            let target_duck = if inst.duck_role == DuckRole::MusicBed {
                active_duck_target
            } else {
                1.0
            };
            let duck_tau = if target_duck < inst.duck_envelope {
                0.04
            } else {
                0.28
            };
            let duck_alpha = 1.0 - (-dt / duck_tau).exp();
            inst.duck_envelope += (target_duck - inst.duck_envelope) * duck_alpha;

            let fade = if inst.fade_in > 0.0 {
                (env_elapsed / inst.fade_in).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let base_gain = if inst.muted {
                0.0
            } else {
                inst.gain.clamp(0.0, 1.5)
            };
            let target = base_gain * effective_master * fade * inst.duck_envelope;
            let alpha = 1.0 - (-dt / 0.012).exp();
            inst.smoothed_volume += (target - inst.smoothed_volume) * alpha;
            if target <= 0.0001 && inst.smoothed_volume < 0.0005 {
                inst.smoothed_volume = 0.0;
            }
            if let Some(player) = &inst.player {
                player.set_volume(inst.smoothed_volume);
            }

            // Read & smooth post-fader peak level for meters.
            let raw = f32::from_bits(inst.raw_peak.swap(0, Ordering::Relaxed));
            let post_fader = if self.sink.is_some() {
                let effective_track_vol = base_gain * fade * inst.duck_envelope;
                (raw * effective_track_vol).clamp(0.0, 1.5)
            } else if inst.muted {
                0.0
            } else {
                // Synthetic level indicator when running headless without audio device.
                (base_gain * 0.45).clamp(0.0, 1.2)
            };
            let fall = (inst.peak - dt * 2.4).max(0.0);
            inst.peak = post_fader.max(fall);
            combined_peak += (raw * inst.smoothed_volume).max(0.0);
        }

        if self.sink.is_none() {
            combined_peak = self
                .instances
                .iter()
                .filter(|i| i.pending_delay <= 0.0 && !i.muted)
                .map(|i| i.peak * effective_master)
                .sum();
        }
        let m_fall = (self.master_peak - dt * 2.4).max(0.0);
        self.master_peak = combined_peak.min(1.5).max(m_fall);
        if combined_peak >= 0.99 {
            self.clip_until = Some(now + Duration::from_millis(1500));
            if !self.was_clipping {
                self.telemetry.clip_count = self.telemetry.clip_count.saturating_add(1);
            }
            self.was_clipping = true;
        } else {
            self.was_clipping = false;
        }
        self.master_clipping = self.clip_until.map(|until| now < until).unwrap_or(false);
        let tick_ms = now.elapsed().as_secs_f32() * 1000.0;
        self.telemetry.tick_ms_avg = if self.telemetry.tick_ms_avg == 0.0 {
            tick_ms
        } else {
            self.telemetry.tick_ms_avg * 0.9 + tick_ms * 0.1
        };
        if tick_ms > self.telemetry.tick_ms_max {
            self.telemetry.tick_ms_max = tick_ms;
        }
        self.telemetry.active_voices = self.instances.len();
        self.telemetry.dying_voices = self.dying.len();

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
            let volume = voice.start_volume * (1.0 - t) * (if self.master_muted { 0.0 } else { 1.0 });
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

    fn tiny_wav_tone(amp: i16) -> Vec<u8> {
        let sample_rate: u32 = 8000;
        let samples: u32 = 2000; // 0.25 s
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
        for i in 0..samples {
            let v = if amp == 0 {
                0i16
            } else {
                let phase = (i as f32 * 440.0 * std::f32::consts::TAU) / sample_rate as f32;
                (phase.sin() * amp as f32) as i16
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn tiny_wav() -> Vec<u8> {
        tiny_wav_tone(0)
    }

    #[test]
    fn decodes_wav_duration() {
        let decoded = decode_audio(tiny_wav()).expect("wav decodes");
        assert!((decoded.duration - 0.25).abs() < 0.02, "duration {}", decoded.duration);
    }

    #[test]
    fn voice_lifecycle_without_audio_device() {
        let mut engine = SoundEngine::new(0.8);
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
        assert_eq!(engine.stop_track("abc123abc123", Some(0.05)), 2);
        assert_eq!(engine.active_count(), 0);
    }

    #[test]
    fn non_loop_voice_ends_by_itself() {
        let mut engine = SoundEngine::new(1.0);
        let decoded = decode_audio(tiny_wav()).unwrap();
        let iid = engine.play(&decoded, "abc123abc123", "Tiny", None, false);
        let deadline = Instant::now() + Duration::from_millis(4000);
        while Instant::now() < deadline {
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
    fn seek_updates_position_and_master_mute_silences() {
        let mut engine = SoundEngine::new(0.9);
        let decoded = decode_audio(tiny_wav_tone(12000)).unwrap();
        let iid = engine.play(&decoded, "abc123abc123", "Tone", None, true);
        assert!(engine.seek(iid, 0.12));
        let pos = engine.position(iid);
        assert!(pos >= 0.11, "expected seek >= 0.11, got {pos}");
        engine.set_master_muted(true);
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(12));
            engine.tick();
        }
        assert!(engine.master_muted);
        assert!(engine.find(iid).unwrap().smoothed_volume < 0.05);
        engine.stop(iid, 0.01);
    }

    #[test]
    fn delayed_cue_counts_down_and_auto_ducking_attenuates_bed() {
        let mut engine = SoundEngine::new(1.0);
        let decoded = decode_audio(tiny_wav_tone(8000)).unwrap();
        let delayed = engine.play_with_options(
            &decoded,
            "del111222333",
            "Delayed",
            None,
            PlayOptions {
                delay_secs: 0.18,
                looping: true,
                ..Default::default()
            },
        );
        assert!(engine.find(delayed).unwrap().pending_delay > 0.05);
        std::thread::sleep(Duration::from_millis(220));
        engine.tick();
        assert_eq!(engine.find(delayed).unwrap().pending_delay, 0.0);

        let bed = engine.play_with_options(
            &decoded,
            "bed111222333",
            "Bed",
            None,
            PlayOptions {
                looping: true,
                duck_role: DuckRole::MusicBed,
                duck_depth: 0.2,
                ..Default::default()
            },
        );
        let sfx = engine.play_with_options(
            &decoded,
            "sfx111222333",
            "Voice",
            None,
            PlayOptions {
                looping: true,
                duck_role: DuckRole::DuckOthers,
                duck_depth: 0.2,
                ..Default::default()
            },
        );
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(20));
            engine.tick();
        }
        assert!(engine.find(bed).unwrap().duck_envelope < 0.4);
        engine.stop(sfx, 0.01);
        engine.stop(bed, 0.01);
        engine.stop(delayed, 0.01);
    }

    #[test]
    fn decoded_keeps_channel_layout() {
        let decoded = decode_audio(tiny_wav()).unwrap();
        assert_eq!(decoded.channels(), 1);
        assert!(decoded.duration_ms() >= 240 && decoded.duration_ms() <= 260);
    }
}
