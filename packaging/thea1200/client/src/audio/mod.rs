//! Plays Minecraft's sounds, or made-up ones without its files, through SDL2's audio queue.

mod clips;
mod library;
mod stand_in;
mod voice;

use crate::loader::Loader;
use crate::sdl::{AUDIO_SAMPLE_RATE, Window};
use assets::SoundEventTables;
use assets::audio_category::AudioCategory;
use client_ui::sound_requests::UI_CLICK;
use clips::{Clips, Lookup};
use library::{Library, SoundFiles};
use sound_routing::{Listener, Pick, START_ROLLS, SoundRequest, priority};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use voice::{Sound, Voice};

/// Most sounds that play at once.
const MAX_VOICES: usize = 24;
/// Most sounds that wait for their files.
const MAX_WAITING: usize = 32;
/// A sound whose file takes longer comes too late to be played.
const MAX_WAIT: Duration = Duration::from_secs(1);
/// The real game leaves out some files where memory is this short.
const LOW_MEMORY: bool = true;
/// Stereo frames to keep queued, 100 ms, so that a slow frame is not heard.
const TARGET_QUEUE_FRAMES: usize = AUDIO_SAMPLE_RATE as usize / 10;
const CHUNK_FRAMES: usize = 512;

/// What to do about a sound.
#[derive(Debug)]
pub enum SoundOrder {
    Start(SoundRequest),
    /// Ends every sound of this name.
    Stop(Arc<str>),
    StopAll,
}

/// A sound whose file still loads, since when.
struct Waiting {
    sound: Sound,
    since: Option<Instant>,
}

/// Mixes what plays into SDL2's queue.
pub struct SoundMixer {
    library: Loader<Library>,
    clips: Clips,
    waiting: Vec<Waiting>,
    voices: Vec<Voice>,
    /// Where the player's ears are.
    pub listener: Listener,
    sum: Box<[f32]>,
    mixed: Box<[i16]>,
    random: u64,
}

impl SoundMixer {
    /// Starts to read which sounds `assets_dir` has. Until that is over, nothing plays.
    pub fn load(assets_dir: Option<&Path>) -> Self {
        let dir = assets_dir.map(Path::to_owned);
        Self::with(move || {
            dir.and_then(|dir| {
                library::open(&dir)
                    .inspect_err(|error| {
                        eprintln!("made-up sounds replace the real ones: {error:#}")
                    })
                    .ok()
            })
            .unwrap_or_else(|| (stand_in::library(), SoundFiles::MadeUp))
        })
    }

    /// Lets another thread `open` the sounds and then read their files.
    fn with(open: impl FnOnce() -> (Library, SoundFiles) + Send + 'static) -> Self {
        let (to_library, library) = Loader::pair();
        let (wanted, asked) = channel();
        let (answer, loaded) = channel();
        std::thread::spawn(move || {
            let (library, files) = open();
            drop(to_library.send(Box::new(library)));
            clips::serve(files, &asked, &answer);
        });
        Self {
            library,
            clips: Clips::new(wanted, loaded),
            waiting: Vec::new(),
            voices: Vec::new(),
            listener: Listener {
                position: [0.0; 3],
                right: [1.0, 0.0, 0.0],
            },
            sum: vec![0.0; CHUNK_FRAMES * 2].into(),
            mixed: vec![0; CHUNK_FRAMES * 2].into(),
            random: 0x1200_cafe,
        }
    }

    /// What events sound like. Nothing has a sound before the library is loaded.
    pub fn tables(&mut self) -> Arc<SoundEventTables> {
        self.library
            .loaded()
            .map(|library| Arc::clone(&library.tables))
            .unwrap_or_default()
    }

    /// The click of a menu.
    pub fn click(&mut self) {
        self.start(&SoundRequest::new(UI_CLICK));
    }

    pub fn follow(&mut self, order: &SoundOrder) {
        match order {
            SoundOrder::Start(request) => self.start(request),
            SoundOrder::Stop(name) => self.keep(|sound| sound.name != *name),
            SoundOrder::StopAll => self.keep(|_| false),
        }
    }

    /// Plays what `request` asks for, unless it is too far away.
    pub fn start(&mut self, request: &SoundRequest) {
        let roll: [f32; START_ROLLS] = std::array::from_fn(|_| self.roll());
        let Some(library) = self.library.loaded() else {
            return;
        };
        let definition = library.definitions.lookup(&request.name);
        let Some(pick) = definition.and_then(|found| Pick::new(found, request, LOW_MEMORY, roll))
        else {
            return;
        };
        let sound = Sound {
            name: Arc::clone(&request.name),
            path: pick.file.name.clone(),
            category: pick.category,
            volume: pick.volume,
            pitch: pick.pitch,
            position: pick.place(request.position),
            rolloff: pick.rolloff,
            repeats: request.repeats,
        };
        let in_reach = sound
            .position
            .is_none_or(|position| pick.starts_at(self.listener.distance(position)));
        let (loudness, _) = sound.reaches(&self.listener);
        if in_reach && loudness > 0.0 && self.waiting.len() < MAX_WAITING {
            self.waiting.push(Waiting { sound, since: None });
        }
    }

    /// Ends what the world sounds like. The click that left it plays on.
    pub fn leave_world(&mut self) {
        self.keep(|sound| sound.category == AudioCategory::Ui);
    }

    fn keep(&mut self, wanted: impl Fn(&Sound) -> bool) {
        self.waiting.retain(|waiting| wanted(&waiting.sound));
        self.voices.retain(|voice| wanted(&voice.sound));
    }

    /// A number from 0 to 1, without 1 itself.
    pub fn roll(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 40) as f32 / (1_u32 << 24) as f32
    }

    /// Starts what has loaded and keeps SDL2's queue filled while anything plays.
    pub fn pump(&mut self, window: &Window, now: Instant) {
        if !window.has_audio() {
            self.keep(|_| false);
            return;
        }
        self.start_loaded(now);
        let target = (TARGET_QUEUE_FRAMES * 2 * size_of::<i16>()) as u32;
        while !self.voices.is_empty() && window.queued_audio_bytes() < target {
            window.queue_audio(self.mix());
        }
    }

    fn start_loaded(&mut self, now: Instant) {
        for mut waiting in std::mem::take(&mut self.waiting) {
            match self.clips.get(&waiting.sound.path) {
                Lookup::Ready(clip) => {
                    self.give_voice(Voice::new(waiting.sound, clip, &self.listener));
                }
                Lookup::Loading => {
                    let since = *waiting.since.get_or_insert(now);
                    if now.saturating_duration_since(since) <= MAX_WAIT {
                        self.waiting.push(waiting);
                    }
                }
                Lookup::Silent => {}
            }
        }
    }

    /// Plays `voice`. Once too many play, it has to matter more than one of them.
    fn give_voice(&mut self, voice: Voice) {
        let weight = |voice: &Voice| (priority(voice.sound.category), voice.loudness());
        if self.voices.len() >= MAX_VOICES {
            let least = (0..self.voices.len())
                .min_by(|&a, &b| {
                    let [a, b] = [a, b].map(|index| weight(&self.voices[index]));
                    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
                })
                .filter(|&index| weight(&self.voices[index]) < weight(&voice));
            let Some(least) = least else { return };
            self.voices.remove(least);
        }
        self.voices.push(voice);
    }

    /// The next part of everything that plays.
    fn mix(&mut self) -> &[i16] {
        self.sum.fill(0.0);
        let (sum, listener) = (&mut self.sum, &self.listener);
        self.voices.retain_mut(|voice| voice.add_to(sum, listener));
        for (mixed, sum) in self.mixed.iter_mut().zip(&self.sum) {
            *mixed = *sum as i16;
        }
        &self.mixed
    }
}

#[cfg(test)]
mod tests;
