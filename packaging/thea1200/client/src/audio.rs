//! Lightweight SDL2 queued-audio sound mixer backed by `vanilla-v1.mcbesnd` with synth fallbacks.

use crate::sdl::{AUDIO_SAMPLE_RATE, Window};
use assets::decode_sound;
use assets::sound_bank::{SoundBankIndex, sound_bank_prefix_len};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

const MAX_ACTIVE_VOICES: usize = 8;
const MAX_CACHED_CLIPS: usize = 32;
/// Target queued duration in stereo frames (~100 ms at 44.1 kHz) so brief ARM chunk uploads
/// never trigger ALSA underruns.
const TARGET_QUEUE_FRAMES: usize = (AUDIO_SAMPLE_RATE as usize) / 10;
const CHUNK_FRAMES: usize = 512;

/// High-level sound effect triggers for local interactions and server cues.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SoundEffect {
    BlockBreak,
    BlockPlace,
    Step,
    Swing,
    UiClick,
    Pickup,
    Splash,
    Bite,
    Gulp,
    Burp,
}

struct ActiveVoice {
    samples: Arc<[i16]>,
    cursor: usize,
    gain: f32,
}

struct SoundBankHandle {
    file: File,
    index: SoundBankIndex,
}

/// Mixes decoded Minecraft sound clips (or soft synthesized fallbacks) into SDL2's audio queue.
pub struct SoundMixer {
    bank: Option<SoundBankHandle>,
    cache: HashMap<String, Arc<[i16]>>,
    fallbacks: HashMap<SoundEffect, Arc<[i16]>>,
    voices: Vec<ActiveVoice>,
    mix_buf: Vec<i16>,
    rng: u32,
}

impl SoundMixer {
    /// Opens `vanilla-v1.mcbesnd` from `assets_dir` if present; always succeeds gracefully.
    pub fn load(assets_dir: Option<&Path>) -> Self {
        let bank = assets_dir.and_then(open_sound_bank);
        let mut fallbacks = HashMap::new();
        fallbacks.insert(SoundEffect::BlockBreak, synth_thud(155.0, 95, 0.30, true));
        fallbacks.insert(SoundEffect::BlockPlace, synth_thud(220.0, 70, 0.28, false));
        fallbacks.insert(SoundEffect::Step, synth_thud(130.0, 45, 0.14, true));
        fallbacks.insert(SoundEffect::Swing, synth_thud(320.0, 50, 0.10, true));
        fallbacks.insert(SoundEffect::UiClick, synth_thud(640.0, 28, 0.20, false));
        fallbacks.insert(SoundEffect::Pickup, synth_chime(580.0, 920.0, 80, 0.22));
        fallbacks.insert(SoundEffect::Splash, synth_thud(260.0, 120, 0.20, true));
        fallbacks.insert(SoundEffect::Bite, synth_thud(190.0, 60, 0.20, true));
        fallbacks.insert(SoundEffect::Gulp, synth_thud(240.0, 80, 0.20, false));
        fallbacks.insert(SoundEffect::Burp, synth_thud(90.0, 160, 0.20, true));
        Self {
            bank,
            cache: HashMap::new(),
            fallbacks,
            voices: Vec::with_capacity(MAX_ACTIVE_VOICES),
            mix_buf: vec![0; CHUNK_FRAMES * 2],
            rng: 0x1200_cafe,
        }
    }

    /// Triggers a server-sent `AudioEvent` by resolving its sound path in `vanilla-v1.mcbesnd`.
    pub fn play_server_event(&mut self, event: &protocol::AudioEvent) {
        let (name, volume) = match event {
            protocol::AudioEvent::Play(play) => (play.name.as_ref(), play.volume.clamp(0.1, 1.0)),
            protocol::AudioEvent::Level(level) => (level.sound_event.as_ref(), 0.7),
            _ => return,
        };
        self.play_named(name, volume);
    }

    /// Plays the sound that game data calls `name`, if the bank has it.
    pub fn play_named(&mut self, name: &str, volume: f32) {
        let slash = name.replace('.', "/");
        let direct = format!("sounds/{slash}");
        let numbered = format!("sounds/{slash}1");
        if let Some(samples) = self
            .load_bank_path(&direct)
            .or_else(|| self.load_bank_path(&numbered))
        {
            self.push_voice(samples, volume);
        }
    }

    fn push_voice(&mut self, samples: Arc<[i16]>, volume: f32) {
        if self.voices.len() >= MAX_ACTIVE_VOICES {
            self.voices.remove(0);
        }
        self.voices.push(ActiveVoice {
            samples,
            cursor: 0,
            gain: volume.clamp(0.0, 1.0),
        });
    }

    /// Triggers one sound effect at `volume` (`0.0..=1.0`).
    pub fn play(&mut self, effect: SoundEffect, volume: f32) {
        let clip = self
            .load_bank_clip(effect)
            .or_else(|| self.fallbacks.get(&effect).cloned());
        if let Some(samples) = clip {
            self.push_voice(samples, volume);
        }
    }

    /// Pumps mixed stereo PCM16 audio into SDL2 while keeping latency around 45–60 ms.
    pub fn pump(&mut self, window: &Window) {
        if !window.has_audio() || self.voices.is_empty() {
            return;
        }
        let target_bytes = (TARGET_QUEUE_FRAMES * 4) as u32;
        while window.queued_audio_bytes() < target_bytes && !self.voices.is_empty() {
            self.mix_chunk();
            window.queue_audio(&self.mix_buf);
        }
    }

    fn mix_chunk(&mut self) {
        self.mix_buf.fill(0);
        for i in 0..CHUNK_FRAMES {
            let mut l = 0.0f32;
            let mut r = 0.0f32;
            for voice in &mut self.voices {
                if voice.cursor + 1 < voice.samples.len() {
                    l += f32::from(voice.samples[voice.cursor]) * voice.gain;
                    r += f32::from(voice.samples[voice.cursor + 1]) * voice.gain;
                    voice.cursor += 2;
                }
            }
            self.mix_buf[i * 2] = l.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            self.mix_buf[i * 2 + 1] = r.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        }
        self.voices.retain(|v| v.cursor + 1 < v.samples.len());
    }

    fn next_pick(&mut self, len: usize) -> usize {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.rng as usize) % len.max(1)
    }

    fn load_bank_clip(&mut self, effect: SoundEffect) -> Option<Arc<[i16]>> {
        let candidates: &[&'static str] = match effect {
            SoundEffect::BlockBreak => {
                &["sounds/dig/stone1", "sounds/dig/grass1", "sounds/dig/wood1"]
            }
            SoundEffect::BlockPlace => {
                &["sounds/dig/wood2", "sounds/dig/stone2", "sounds/dig/grass2"]
            }
            SoundEffect::Step => &[
                "sounds/step/grass1",
                "sounds/step/grass2",
                "sounds/step/stone1",
            ],
            SoundEffect::Swing => &["sounds/damage/hit1"],
            SoundEffect::UiClick => &["sounds/random/click"],
            SoundEffect::Pickup => &["sounds/random/pop"],
            SoundEffect::Splash => &["sounds/liquid/splash", "sounds/liquid/swim1"],
            SoundEffect::Bite => &[
                "sounds/random/eat1",
                "sounds/random/eat2",
                "sounds/random/eat3",
            ],
            SoundEffect::Gulp => &["sounds/random/drink"],
            SoundEffect::Burp => &["sounds/random/burp"],
        };
        let path = candidates[self.next_pick(candidates.len())];
        self.load_bank_path(path)
    }

    fn load_bank_path(&mut self, path: &str) -> Option<Arc<[i16]>> {
        if let Some(cached) = self.cache.get(path) {
            return Some(Arc::clone(cached));
        }
        let bank = self.bank.as_mut()?;
        let entry = bank.index.entry(path)?;
        if bank.file.seek(SeekFrom::Start(entry.offset)).is_err() {
            return None;
        }
        let mut raw = vec![0u8; entry.len as usize];
        if bank.file.read_exact(&mut raw).is_err() {
            return None;
        }
        let decoded = decode_sound(&raw).ok()?;
        let stereo =
            resample_to_stereo_44100(&decoded.samples, decoded.channels, decoded.sample_rate);
        let arc: Arc<[i16]> = stereo.into();
        if self.cache.len() >= MAX_CACHED_CLIPS {
            self.cache.clear();
        }
        self.cache.insert(path.to_owned(), Arc::clone(&arc));
        Some(arc)
    }
}

fn open_sound_bank(assets_dir: &Path) -> Option<SoundBankHandle> {
    let path = assets_dir.join(assets::carriers::AUDIO_BANK.output);
    let mut file = File::open(path).ok()?;
    let mut header = [0u8; assets::sound_bank::HEADER_BYTES];
    file.read_exact(&mut header).ok()?;
    let prefix_len = sound_bank_prefix_len(&header).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut prefix = vec![0u8; prefix_len];
    file.read_exact(&mut prefix).ok()?;
    let index = SoundBankIndex::decode_prefix(&prefix).ok()?;
    Some(SoundBankHandle { file, index })
}

fn resample_to_stereo_44100(samples: &[i16], channels: u8, src_rate: u32) -> Vec<i16> {
    let ch = usize::from(channels.max(1));
    let src_frames = samples.len() / ch;
    if src_frames == 0 {
        return Vec::new();
    }
    let ratio = src_rate as f64 / AUDIO_SAMPLE_RATE as f64;
    let dst_frames = ((src_frames as f64 / ratio).ceil() as usize).max(1);
    let mut out = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let src_f = (i as f64 * ratio).min((src_frames - 1) as f64);
        let idx = src_f as usize;
        let l = samples[idx * ch];
        let r = if ch >= 2 { samples[idx * ch + 1] } else { l };
        out.push(l);
        out.push(r);
    }
    out
}

fn synth_thud(freq_hz: f32, ms: usize, amp: f32, noisy: bool) -> Arc<[i16]> {
    let frames = (AUDIO_SAMPLE_RATE as usize * ms) / 1000;
    let mut out = Vec::with_capacity(frames * 2);
    let mut state = 0x51a7_3c11u32;
    for i in 0..frames {
        let t = i as f32 / AUDIO_SAMPLE_RATE as f32;
        let env = (1.0 - i as f32 / frames as f32).powi(2);
        let tone =
            (t * freq_hz * std::f32::consts::TAU * (1.0 - 0.35 * (i as f32 / frames as f32))).sin();
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = if noisy {
            ((state >> 16) as f32 / 32768.0 - 1.0) * 0.45
        } else {
            0.0
        };
        let s = ((tone * 0.65 + noise) * env * amp * 32000.0) as i16;
        out.push(s);
        out.push(s);
    }
    out.into()
}

fn synth_chime(start_hz: f32, end_hz: f32, ms: usize, amp: f32) -> Arc<[i16]> {
    let frames = (AUDIO_SAMPLE_RATE as usize * ms) / 1000;
    let mut out = Vec::with_capacity(frames * 2);
    let mut phase = 0.0f32;
    for i in 0..frames {
        let frac = i as f32 / frames as f32;
        let freq = start_hz + (end_hz - start_hz) * frac;
        phase += freq * std::f32::consts::TAU / AUDIO_SAMPLE_RATE as f32;
        let env = (1.0 - frac).powf(1.5);
        let s = (phase.sin() * env * amp * 32000.0) as i16;
        out.push(s);
        out.push(s);
    }
    out.into()
}
