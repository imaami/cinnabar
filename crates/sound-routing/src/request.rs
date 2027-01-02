use std::sync::Arc;

use assets::{FloatRange, SoundRoute};

/// A request to play a named sound definition; ranges are sampled once at start.
#[derive(Clone, Debug)]
pub struct SoundRequest {
    pub name: Arc<str>,
    /// World position in blocks; `None` plays non-positionally.
    pub position: Option<[f32; 3]>,
    pub volume: FloatRange,
    pub pitch: FloatRange,
    pub looping: bool,
    /// Additional passes of a finite packet sound.
    pub repeats: u32,
    /// Jukebox cell that owns this record, so its stop silences only this voice.
    pub jukebox: Option<[i32; 3]>,
}

impl SoundRequest {
    pub fn new(name: impl Into<Arc<str>>) -> Self {
        Self {
            name: name.into(),
            position: None,
            volume: FloatRange::ONE,
            pitch: FloatRange::ONE,
            looping: false,
            repeats: 0,
            jukebox: None,
        }
    }

    pub fn at(mut self, position: [f32; 3]) -> Self {
        self.position = Some(position);
        self
    }

    pub fn with_ranges(mut self, volume: FloatRange, pitch: FloatRange) -> Self {
        self.volume = volume;
        self.pitch = pitch;
        self
    }

    pub fn scaled(mut self, volume: f32, pitch: f32) -> Self {
        self.volume = FloatRange {
            min: self.volume.min * volume,
            max: self.volume.max * volume,
        };
        self.pitch = FloatRange {
            min: self.pitch.min * pitch,
            max: self.pitch.max * pitch,
        };
        self
    }
}

/// The route's sound at its own volume and pitch, without a position.
impl From<SoundRoute> for SoundRequest {
    fn from(route: SoundRoute) -> Self {
        Self::new(route.sound).with_ranges(route.volume, route.pitch)
    }
}
