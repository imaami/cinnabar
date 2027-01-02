//! How the dimension, the time of day, the weather, the player's brightness and Night Vision light
//! the world.

use crate::gles::sky::Storm;
use protocol::{END_DIMENSION_ID, NETHER_DIMENSION_ID};
use render_model::{LightmapInputs, celestial};
use simulation_clock::TICKS_PER_SECOND;

/// The share of full light that reaches every corner of the Nether.
const NETHER_AMBIENT: f32 = 0.1;
/// The share of a change in light that the eye takes in each second, at first.
const EYE_ADAPTION: f32 = 4.0;

/// What the light of the world depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldLight {
    source: Source,
    /// Percent.
    brightness: u8,
    night_vision: bool,
}

/// What lights a world besides its blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Sky {
        /// Daylight changes too slowly to follow every tick.
        time_seconds: i64,
        /// So do the rain, its haze and the thunder, in 255ths.
        weather: [u8; 3],
        /// A bolt of lightning lights everything under the sky.
        flash: bool,
    },
    Nether,
    End,
}

impl WorldLight {
    /// The light in a dimension, where the Overworld's sky is clear.
    pub fn new(dimension: i32, time_ticks: i64, brightness: u8, night_vision: bool) -> Self {
        let source = match dimension {
            NETHER_DIMENSION_ID => Source::Nether,
            END_DIMENSION_ID => Source::End,
            _ => Source::Sky {
                time_seconds: time_ticks.div_euclid(i64::from(TICKS_PER_SECOND)),
                weather: [0; 3],
                flash: false,
            },
        };
        Self {
            source,
            brightness,
            night_vision,
        }
    }

    /// The same light in a `storm`, if there is a sky.
    pub fn under(mut self, storm: &Storm) -> Self {
        if let Source::Sky { weather, flash, .. } = &mut self.source {
            let levels = [storm.rain, storm.haze, storm.thunder];
            *weather = levels.map(|level| (level * 255.0).round() as u8);
            *flash = storm.flash > 0.0;
        }
        self
    }

    /// The light of the sky or of a dimension without one, with the dark lifted by the brightness.
    pub fn lightmap(self) -> LightmapInputs {
        let light = LightmapInputs {
            // Without vanilla's ambient stages, moonlight is all but black.
            ambient_adjustment: true,
            brightness: f32::from(self.brightness) / 100.0,
            night_vision: f32::from(u8::from(self.night_vision)),
            ..LightmapInputs::default()
        };
        match self.source {
            Source::Sky {
                time_seconds,
                weather,
                flash,
            } => {
                let time = time_seconds * i64::from(TICKS_PER_SECOND);
                let angle = celestial::celestial_angle(time as f64);
                let [rain, haze, thunder] = weather.map(|level| f32::from(level) / 255.0);
                LightmapInputs {
                    sky_darken: celestial::lightmap_sky_darken(angle, haze, thunder),
                    sunrise: celestial::sunrise_band(angle, rain),
                    lightning: flash,
                    ..light
                }
            }
            Source::Nether => LightmapInputs {
                ramp: light
                    .ramp
                    .map(|level| level + (1.0 - level) * NETHER_AMBIENT),
                ..light
            },
            // The End adds the same light everywhere. No sky adds to it.
            Source::End => LightmapInputs {
                dimension_tint: Some([0.0; 3]),
                ..light
            },
        }
    }

    /// How bright a place with these `(block, sky)` levels looks, from 0 to 1.
    pub fn brightness_at(self, (block, sky): (u8, u8)) -> f32 {
        let light = self.lightmap();
        let [block, sky] = [block, sky].map(|level| light.ramp[usize::from(level.min(15))]);
        let [r, g, b] = light.colour(block, sky);
        r.max(g).max(b).clamp(0.0, 1.0)
    }
}

/// The brightness around the eye. It changes gradually, though light changes from block to block.
#[derive(Clone, Copy, Debug, Default)]
pub struct EyeBrightness(Option<f32>);

impl EyeBrightness {
    /// Moves toward `brightness` for `seconds` and returns where it got.
    pub fn follow(&mut self, brightness: f32, seconds: f32) -> f32 {
        let last = self.0.unwrap_or(brightness);
        let now = last + (brightness - last) * (seconds * EYE_ADAPTION).clamp(0.0, 1.0);
        *self.0.insert(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::OVERWORLD_DIMENSION_ID;

    const MIDNIGHT: i64 = 18_000;
    const NOON: i64 = 6_000;
    const OPEN_SKY: usize = 0xf0;
    const TORCH: usize = 0x0e;
    const UNLIT: usize = 0;

    fn overworld(time_ticks: i64, brightness: u8) -> WorldLight {
        WorldLight::new(OVERWORLD_DIMENSION_ID, time_ticks, brightness, false)
    }

    fn darkest_channel(light: WorldLight, level: usize) -> f32 {
        let [r, g, b, _] = light.lightmap().build()[level];
        r.min(g).min(b)
    }

    /// Bedrock's default brightness leaves moonlit ground at about a third of full light.
    #[test]
    fn the_ground_is_visible_at_midnight() {
        let midnight = overworld(MIDNIGHT, 50);
        let ground = darkest_channel(midnight, OPEN_SKY);
        assert!((0.3..0.4).contains(&ground), "{ground}");
        assert!(darkest_channel(midnight, UNLIT) > 0.05);
    }

    #[test]
    fn brightness_lifts_the_dark_and_leaves_daylight_alone() {
        for level in [OPEN_SKY, UNLIT] {
            let [low, mid, high] =
                [0, 50, 100].map(|percent| darkest_channel(overworld(MIDNIGHT, percent), level));
            assert!(low < mid && mid < high, "{low} {mid} {high}");
        }
        let noon = [0, 100].map(|percent| darkest_channel(overworld(NOON, percent), OPEN_SKY));
        assert!(noon.iter().all(|light| *light > 0.95), "{noon:?}");
    }

    #[test]
    fn night_vision_lights_up_caves_and_the_night() {
        for level in [OPEN_SKY, UNLIT] {
            let light = WorldLight::new(OVERWORLD_DIMENSION_ID, MIDNIGHT, 50, true);
            let light = darkest_channel(light, level);
            assert!(light > 0.7, "{light}");
        }
    }

    #[test]
    fn a_place_is_as_bright_as_the_blocks_in_it() {
        for light in [overworld(MIDNIGHT, 50), overworld(NOON, 0)] {
            for (levels, texel) in [((0, 15), OPEN_SKY), ((14, 0), TORCH), ((0, 0), UNLIT)] {
                let [r, g, b, _] = light.lightmap().build()[texel];
                let brightness = light.brightness_at(levels);
                assert_eq!(brightness, r.max(g).max(b).min(1.0), "{levels:?}");
            }
        }
        let [night, day] = [MIDNIGHT, NOON].map(|time| overworld(time, 50).brightness_at((0, 15)));
        assert!(night < 0.5 && day > 0.95, "{night} {day}");
    }

    #[test]
    fn the_eye_gets_used_to_other_light_within_a_second_or_two() {
        let mut eye = EyeBrightness::default();
        assert_eq!(
            eye.follow(0.8, 0.02),
            0.8,
            "there is nothing to get used to yet"
        );
        let mut last = 0.8;
        for _ in 0..50 {
            let now = eye.follow(0.2, 0.02);
            assert!(now < last && last - now < 0.06 && now > 0.2, "{last} {now}");
            last = now;
        }
        assert!(last < 0.25, "{last}");
        assert_eq!(
            eye.follow(0.5, 10.0),
            0.5,
            "a long frame goes no farther than the light"
        );
    }

    #[test]
    fn storms_darken_the_day_and_lightning_lights_up_the_night() {
        let rain = Storm {
            rain: 1.0,
            haze: 1.0,
            ..Storm::default()
        };
        let thunder = Storm {
            thunder: 1.0,
            ..rain
        };
        let bolt = Storm {
            flash: 0.5,
            ..Storm::default()
        };
        let noon = overworld(NOON, 50);
        assert_eq!(noon.under(&Storm::default()), noon);
        let lights = [noon, noon.under(&rain), noon.under(&thunder)];
        let [clear, rainy, stormy] = lights.map(|light| darkest_channel(light, OPEN_SKY));
        assert!(stormy < rainy - 0.05 && rainy < clear - 0.05);
        assert!(stormy > 0.5, "{stormy} is still day");
        for light in lights {
            let cave = darkest_channel(light, UNLIT);
            assert_eq!(cave, darkest_channel(noon, UNLIT));
        }
        let night = overworld(MIDNIGHT, 50);
        let [dark, lit] = [night, night.under(&bolt)].map(|light| darkest_channel(light, OPEN_SKY));
        assert!(lit > dark + 0.3, "{lit} over {dark}");
        for dimension in [NETHER_DIMENSION_ID, END_DIMENSION_ID] {
            let light = WorldLight::new(dimension, NOON, 50, false);
            assert_eq!(light.under(&thunder).under(&bolt), light);
        }
    }

    #[test]
    fn light_follows_the_time_once_a_second() {
        let at = |ticks| overworld(ticks, 50);
        assert_eq!(at(MIDNIGHT), at(MIDNIGHT + 19));
        assert_ne!(at(MIDNIGHT), at(MIDNIGHT + 20));
    }

    /// No sky lights the Nether and the End, yet they are brighter than caves, and torches still
    /// make a difference.
    #[test]
    fn unlit_ground_is_visible_in_the_nether_and_the_end() {
        for dimension in [NETHER_DIMENSION_ID, END_DIMENSION_ID] {
            let light = WorldLight::new(dimension, MIDNIGHT, 50, false);
            let unlit = darkest_channel(light, UNLIT);
            assert!((0.2..0.5).contains(&unlit), "{dimension}: {unlit}");
            let torch = darkest_channel(light, TORCH);
            assert!(torch > unlit + 0.25, "{dimension}: {torch} over {unlit}");
            assert_eq!(light, WorldLight::new(dimension, NOON, 50, false));
        }
    }
}
