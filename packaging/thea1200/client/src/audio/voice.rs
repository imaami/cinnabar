//! One sound as it plays: its speed, and how loud it reaches each ear.

use super::clips::Clip;
use crate::sdl::AUDIO_SAMPLE_RATE;
use assets::audio_category::AudioCategory;
use sound_routing::{Listener, Rolloff};
use std::sync::Arc;

/// A sound with everything drawn and decided but its samples.
pub struct Sound {
    pub name: Arc<str>,
    /// The file that plays.
    pub path: Box<str>,
    pub category: AudioCategory,
    pub volume: f32,
    pub pitch: f32,
    /// Where it comes from, unless it is everywhere.
    pub position: Option<[f32; 3]>,
    pub rolloff: Rolloff,
    /// How often it starts over.
    pub repeats: u32,
}

impl Sound {
    /// How loud `listener` hears it and how far to the right, from -1 to 1.
    pub fn reaches(&self, listener: &Listener) -> (f32, f32) {
        let (gain, pan) = self.position.map_or((1.0, 0.0), |position| {
            listener.hears(position, self.rolloff)
        });
        (self.volume * gain, pan)
    }
}

/// A sound that plays.
pub struct Voice {
    pub sound: Sound,
    clip: Arc<Clip>,
    /// The frame it is at, and how far on the way to the next one.
    at: usize,
    fraction: f32,
    /// Frames of the clip per frame of the output.
    speed: f32,
    /// How loud each ear hears it.
    gains: [f32; 2],
}

impl Voice {
    pub fn new(sound: Sound, clip: Arc<Clip>, listener: &Listener) -> Self {
        let speed = sound.pitch * clip.rate as f32 / AUDIO_SAMPLE_RATE as f32;
        let gains = gains(&sound, &clip, listener);
        Self {
            sound,
            clip,
            at: 0,
            fraction: 0.0,
            speed,
            gains,
        }
    }

    /// How loud the louder ear hears it.
    pub fn loudness(&self) -> f32 {
        self.gains[0].max(self.gains[1])
    }

    /// Adds its next part to `out`, which holds frames of left and right, and follows the
    /// `listener` meanwhile. Returns whether any of it is left.
    pub fn add_to(&mut self, out: &mut [f32], listener: &Listener) -> bool {
        let clip = Arc::clone(&self.clip);
        let (frames, samples) = (clip.frames(), &*clip.samples);
        let target = gains(&self.sound, &clip, listener);
        let per_frame = 2.0 / out.len() as f32;
        let change = [0, 1].map(|ear| (target[ear] - self.gains[ear]) * per_frame);
        for both in out.as_chunks_mut::<2>().0 {
            if self.at >= frames && !self.start_over(frames) {
                return false;
            }
            let here = self.at * clip.channels;
            for (ear, out) in both.iter_mut().enumerate() {
                let side = ear.min(clip.channels - 1);
                let sample =
                    |index: usize| samples.get(index + side).copied().map_or(0.0, f32::from);
                let (now, next) = (sample(here), sample(here + clip.channels));
                *out += (now + (next - now) * self.fraction) * self.gains[ear];
                self.gains[ear] += change[ear];
            }
            let moved = self.fraction + self.speed;
            self.at += moved as usize;
            self.fraction = moved.fract();
        }
        self.gains = target;
        self.at < frames || self.sound.repeats > 0
    }

    /// Begins the next repeat, if there is one.
    fn start_over(&mut self, frames: usize) -> bool {
        if self.sound.repeats == 0 || frames == 0 {
            return false;
        }
        self.sound.repeats -= 1;
        self.at = 0;
        true
    }
}

/// How loud each ear hears `sound`. Only a clip with one channel moves between the ears.
fn gains(sound: &Sound, clip: &Clip, listener: &Listener) -> [f32; 2] {
    let (loudness, pan) = sound.reaches(listener);
    let pan = if clip.channels == 1 { pan } else { 0.0 };
    [1.0 - pan.max(0.0), 1.0 + pan.min(0.0)].map(|side| side * loudness)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Listener = Listener {
        position: [0.0; 3],
        right: [1.0, 0.0, 0.0],
    };

    fn sound(position: Option<[f32; 3]>) -> Sound {
        Sound {
            name: "test".into(),
            path: "test".into(),
            category: AudioCategory::Sound,
            volume: 0.5,
            pitch: 1.0,
            position,
            rolloff: Rolloff::from_definition(None, None),
            repeats: 0,
        }
    }

    fn clip(channels: usize, rate: u32, samples: &[i16]) -> Arc<Clip> {
        Arc::new(Clip {
            channels,
            rate,
            samples: samples.into(),
        })
    }

    /// Everything `voice` has to play, in parts of four frames.
    fn all_of(mut voice: Voice) -> Vec<f32> {
        let mut heard = Vec::new();
        loop {
            let mut part = [0.0; 8];
            let more = voice.add_to(&mut part, &HERE);
            heard.extend(part);
            if !more {
                return heard;
            }
        }
    }

    #[test]
    fn a_clip_plays_at_its_own_rate_and_pitch() {
        let ramp = clip(1, AUDIO_SAMPLE_RATE, &[100, 200, 300, 400]);
        let as_is = all_of(Voice::new(sound(None), Arc::clone(&ramp), &HERE));
        assert_eq!(
            as_is[..8],
            [50.0, 50.0, 100.0, 100.0, 150.0, 150.0, 200.0, 200.0]
        );
        // Half the rate takes twice as long, with the frames between filled in.
        let slow = clip(1, AUDIO_SAMPLE_RATE / 2, &[100, 200]);
        let slow = all_of(Voice::new(sound(None), slow, &HERE));
        assert_eq!(slow[..6], [50.0, 50.0, 75.0, 75.0, 100.0, 100.0]);
        // Twice the pitch takes half as long.
        let high = Sound {
            pitch: 2.0,
            ..sound(None)
        };
        let high = all_of(Voice::new(high, ramp, &HERE));
        assert_eq!(high[..6], [50.0, 50.0, 150.0, 150.0, 0.0, 0.0]);
    }

    #[test]
    fn distance_fades_a_sound_and_its_side_moves_it() {
        let tone = clip(1, AUDIO_SAMPLE_RATE, &[1000; 64]);
        let hear = |position| {
            let voice = Voice::new(sound(Some(position)), Arc::clone(&tone), &HERE);
            voice.gains
        };
        assert_eq!(hear([0.0; 3]), [0.5, 0.5]);
        assert_eq!(hear([4.0, 0.0, 0.0]), [0.0, 0.125]);
        assert_eq!(hear([-4.0, 0.0, 0.0]), [0.125, 0.0]);
        assert_eq!(hear([0.0, 0.0, 4.0]), [0.125, 0.125]);
        // Two channels already have their sides.
        let stereo = clip(2, AUDIO_SAMPLE_RATE, &[100, 300]);
        let voice = Voice::new(sound(Some([4.0, 0.0, 0.0])), stereo, &HERE);
        assert_eq!(all_of(voice)[..2], [12.5, 37.5]);
    }

    #[test]
    fn a_turning_head_moves_a_sound_without_a_jump() {
        let tone = clip(1, AUDIO_SAMPLE_RATE, &[1000; 64]);
        let mut voice = Voice::new(sound(Some([4.0, 0.0, 0.0])), tone, &HERE);
        let turned = Listener {
            right: [-1.0, 0.0, 0.0],
            ..HERE
        };
        let mut part = [0.0; 32];
        assert!(voice.add_to(&mut part, &turned));
        let left: Vec<_> = part.iter().step_by(2).collect();
        assert_eq!(*left[0], 0.0);
        assert!(left.windows(2).all(|pair| {
            let step = pair[1] - pair[0];
            step > 0.0 && step < 20.0
        }));
        assert_eq!(voice.gains, [0.125, 0.0]);
    }

    #[test]
    fn a_repeated_sound_ends_after_its_last_repeat() {
        let blip = clip(1, AUDIO_SAMPLE_RATE, &[100, 100]);
        let twice_more = Sound {
            repeats: 2,
            ..sound(None)
        };
        let heard = all_of(Voice::new(twice_more, blip, &HERE));
        assert_eq!(heard.iter().filter(|sample| **sample != 0.0).count(), 12);
        // Nothing to play ends at once, however often it should repeat.
        let empty = Sound {
            repeats: 9,
            ..sound(None)
        };
        assert!(!Voice::new(empty, clip(1, 44_100, &[]), &HERE).add_to(&mut [0.0; 8], &HERE));
    }
}
