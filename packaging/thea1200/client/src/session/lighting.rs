//! How the time of day, the player's brightness and Night Vision light the world.

use render_model::{LightmapInputs, celestial};
use simulation_clock::TICKS_PER_SECOND;

/// What the light of the world depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldLight {
    /// Daylight changes too slowly to follow every tick.
    time_seconds: i64,
    /// Percent.
    brightness: u8,
    night_vision: bool,
}

impl WorldLight {
    pub fn new(time_ticks: i64, brightness: u8, night_vision: bool) -> Self {
        Self {
            time_seconds: time_ticks.div_euclid(i64::from(TICKS_PER_SECOND)),
            brightness,
            night_vision,
        }
    }

    /// The light of a clear sky, with the dark lifted by the brightness.
    pub fn lightmap(self) -> LightmapInputs {
        let time = self.time_seconds * i64::from(TICKS_PER_SECOND);
        let angle = celestial::celestial_angle(time as f64);
        LightmapInputs {
            // Without vanilla's ambient stages, moonlight is all but black.
            ambient_adjustment: true,
            sky_darken: celestial::lightmap_sky_darken(angle, 0.0, 0.0),
            sunrise: celestial::sunrise_band(angle, 0.0),
            brightness: f32::from(self.brightness) / 100.0,
            night_vision: f32::from(u8::from(self.night_vision)),
            ..LightmapInputs::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIDNIGHT: i64 = 18_000;
    const NOON: i64 = 6_000;
    const OPEN_SKY: usize = 0xf0;
    const UNLIT: usize = 0;

    fn darkest_channel(light: WorldLight, level: usize) -> f32 {
        let [r, g, b, _] = light.lightmap().build()[level];
        r.min(g).min(b)
    }

    /// Bedrock's default brightness leaves moonlit ground at about a third of full light.
    #[test]
    fn the_ground_is_visible_at_midnight() {
        let midnight = WorldLight::new(MIDNIGHT, 50, false);
        let ground = darkest_channel(midnight, OPEN_SKY);
        assert!((0.3..0.4).contains(&ground), "{ground}");
        assert!(darkest_channel(midnight, UNLIT) > 0.05);
    }

    #[test]
    fn brightness_lifts_the_dark_and_leaves_daylight_alone() {
        for level in [OPEN_SKY, UNLIT] {
            let [low, mid, high] = [0, 50, 100]
                .map(|percent| darkest_channel(WorldLight::new(MIDNIGHT, percent, false), level));
            assert!(low < mid && mid < high, "{low} {mid} {high}");
        }
        let noon = [0, 100]
            .map(|percent| darkest_channel(WorldLight::new(NOON, percent, false), OPEN_SKY));
        assert!(noon.iter().all(|light| *light > 0.95), "{noon:?}");
    }

    #[test]
    fn night_vision_lights_up_caves_and_the_night() {
        for level in [OPEN_SKY, UNLIT] {
            let light = darkest_channel(WorldLight::new(MIDNIGHT, 50, true), level);
            assert!(light > 0.7, "{light}");
        }
    }

    #[test]
    fn light_follows_the_time_once_a_second() {
        let at = |ticks| WorldLight::new(ticks, 50, false);
        assert_eq!(at(MIDNIGHT), at(MIDNIGHT + 19));
        assert_ne!(at(MIDNIGHT), at(MIDNIGHT + 20));
    }
}
