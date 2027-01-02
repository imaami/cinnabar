//! From a sound's definition to the one file that plays, and what of it reaches the listener.

use assets::{AudioAlternative, AudioDefinition, audio_category::AudioCategory};

use crate::SoundRequest;

/// Radius within which a world sound at unit volume may start; louder requests scale it.
const START_RADIUS: f32 = 16.0;

/// Uniform rolls per start: one picks the alternative, and volume and pitch take two each
/// for their triangular spread.
pub const START_ROLLS: usize = 5;

/// What one request plays of a definition.
#[derive(Clone, Copy, Debug)]
pub struct Pick<'a> {
    pub file: &'a AudioAlternative,
    pub category: AudioCategory,
    /// Definition x alternative x request volume.
    pub volume: f32,
    pub pitch: f32,
    pub rolloff: Rolloff,
    start_radius: f32,
}

impl<'a> Pick<'a> {
    /// Draws the file, volume and pitch with `roll`. `None` when the definition has no file to
    /// play, which under `low_memory` leaves out those marked for more memory.
    pub fn new(
        definition: &'a AudioDefinition,
        request: &SoundRequest,
        low_memory: bool,
        roll: [f32; START_ROLLS],
    ) -> Option<Self> {
        let mut alternatives = definition
            .alternatives
            .iter()
            .filter(|alt| !(low_memory && alt.load_on_low_memory == Some(false)));
        let total: u64 = alternatives.clone().map(|alt| u64::from(alt.weight)).sum();
        if total == 0 {
            return None;
        }
        let mut pick = ((f64::from(roll[0]) * total as f64) as u64).min(total - 1);
        let file = alternatives
            .find(|alt| {
                let weight = u64::from(alt.weight);
                if pick < weight {
                    true
                } else {
                    pick -= weight;
                    false
                }
            })
            .expect("the draw is below the total eligible weight");
        let request_volume = request.volume.sample(roll[1], roll[2]);
        // Vanilla widens the start radius by the raw volume but clamps the playback gain to unity.
        let request_gain = if request_volume.is_finite() {
            request_volume.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Some(Self {
            file,
            category: AudioCategory::from_definition(definition.category.as_deref()),
            volume: definition.volume.unwrap_or(1.0) * file.volume.unwrap_or(1.0) * request_gain,
            pitch: (definition.pitch.unwrap_or(1.0)
                * file.pitch.unwrap_or(1.0)
                * request.pitch.sample(roll[3], roll[4]))
            .clamp(0.05, 8.0),
            rolloff: Rolloff::from_definition(definition.min_distance, definition.max_distance),
            start_radius: START_RADIUS * request_volume.max(1.0),
        })
    }

    /// Keeps `position` for sounds that come from a place. Music and interface sounds do not,
    /// unless their file says so.
    pub fn place(&self, position: Option<[f32; 3]>) -> Option<[f32; 3]> {
        let flat = matches!(self.category, AudioCategory::Music | AudioCategory::Ui);
        position.filter(|_| self.file.is_3d.unwrap_or(!flat))
    }

    /// Whether a fresh world sound may start `distance` blocks away.
    pub fn starts_at(&self, distance: f32) -> bool {
        distance < self.start_radius
    }
}

/// Which sounds keep playing when too many would: those of a higher number.
pub fn priority(category: AudioCategory) -> u8 {
    match category {
        AudioCategory::Ui => 4,
        AudioCategory::Music | AudioCategory::Records | AudioCategory::Weather => 3,
        AudioCategory::Ambient => 1,
        _ => 2,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    pub position: [f32; 3],
    pub right: [f32; 3],
}

impl Listener {
    /// Blocks from the listener to `position`.
    pub fn distance(&self, position: [f32; 3]) -> f32 {
        length(self.offset(position))
    }

    /// Gain and stereo pan of a sound at `position`.
    pub fn hears(&self, position: [f32; 3], rolloff: Rolloff) -> (f32, f32) {
        let offset = self.offset(position);
        (rolloff.gain(length(offset)), pan_for(offset, self.right))
    }

    fn offset(&self, position: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| position[axis] - self.position[axis])
    }
}

fn length([x, y, z]: [f32; 3]) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

/// Distance curve a sound definition selects, as the native mixer applies it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rolloff {
    /// Full volume within `min`, then `min / distance`, which stops falling at `max`.
    Inverse { min: f32, max: f32 },
    /// Full volume at the source, silent at `max`.
    Linear { max: f32 },
}

impl Rolloff {
    const DEFAULT_MIN: f32 = 1.0;
    const DEFAULT_MAX: f32 = 10_000.0;

    /// Reads a definition's optional distances; absent, zero and negative pairs get the default.
    pub fn from_definition(min: Option<f32>, max: Option<f32>) -> Self {
        let (min, max) = (min.unwrap_or(0.0), max.unwrap_or(0.0));
        if min > 0.0 {
            let max = if max > 0.0 { max } else { Self::DEFAULT_MAX };
            Self::Inverse { min, max }
        } else if min == 0.0 && max > 0.0 {
            Self::Linear { max }
        } else {
            Self::Inverse {
                min: Self::DEFAULT_MIN,
                max: Self::DEFAULT_MAX,
            }
        }
    }

    /// Gain at `distance` blocks from the listener.
    pub fn gain(self, distance: f32) -> f32 {
        if !distance.is_finite() {
            return 0.0;
        }
        match self {
            Self::Inverse { min, max } => {
                if distance <= min {
                    1.0
                } else {
                    min / distance.min(max.max(min))
                }
            }
            Self::Linear { max } => ((max - distance) / max).clamp(0.0, 1.0),
        }
    }
}

/// Stereo pan in `[-1, 1]` for a source at `delta` from the listener, `right` the listener's right axis.
pub fn pan_for(delta: [f32; 3], right: [f32; 3]) -> f32 {
    let distance = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    if distance < 1.0e-3 {
        return 0.0;
    }
    let across = (delta[0] * right[0] + delta[1] * right[1] + delta[2] * right[2]) / distance;
    across * (distance / 2.0).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolloff_follows_the_definitions_distances() {
        let default = Rolloff::from_definition(None, None);
        assert_eq!(default.gain(0.5), 1.0);
        assert!((default.gain(8.0) - 0.125).abs() < 1e-6);
        assert_eq!(default, Rolloff::from_definition(Some(-1.0), Some(16.0)));
        assert_eq!(default, Rolloff::from_definition(Some(f32::NAN), None));

        let linear = Rolloff::from_definition(None, Some(16.0));
        assert_eq!(linear.gain(0.0), 1.0);
        assert!((linear.gain(8.0) - 0.5).abs() < 1e-6);
        assert_eq!(linear.gain(40.0), 0.0);

        let inverse = Rolloff::from_definition(Some(5.0), Some(20.0));
        assert_eq!(inverse.gain(5.0), 1.0);
        assert!((inverse.gain(10.0) - 0.5).abs() < 1e-6);
        assert!(
            (inverse.gain(40.0) - 0.25).abs() < 1e-6,
            "stops falling at max"
        );
        assert_eq!(inverse.gain(f32::NAN), 0.0);
    }

    #[test]
    fn pan_follows_the_listener_right_axis() {
        assert!(pan_for([4.0, 0.0, 0.0], [1.0, 0.0, 0.0]) > 0.9);
        assert!(pan_for([-4.0, 0.0, 0.0], [1.0, 0.0, 0.0]) < -0.9);
        assert_eq!(pan_for([0.0; 3], [1.0, 0.0, 0.0]), 0.0);
        assert!(pan_for([0.2, 0.0, 0.0], [1.0, 0.0, 0.0]) < 0.2);
    }
}
