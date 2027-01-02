//! How the time of day and the player's brightness light the world.

use render_model::{LightmapInputs, celestial};

/// The light of a clear sky at `time_ticks`, with the dark lifted by `brightness` percent.
pub fn world_lightmap(time_ticks: i64, brightness: u8) -> LightmapInputs {
    let angle = celestial::celestial_angle(time_ticks as f64);
    LightmapInputs {
        // Without vanilla's ambient stages, moonlight is all but black.
        ambient_adjustment: true,
        sky_darken: celestial::lightmap_sky_darken(angle, 0.0, 0.0),
        sunrise: celestial::sunrise_band(angle, 0.0),
        brightness: f32::from(brightness) / 100.0,
        ..LightmapInputs::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIDNIGHT: i64 = 18_000;
    const OPEN_SKY: usize = 0xf0;
    const UNLIT: usize = 0;

    fn darkest_channel(time: i64, brightness: u8, light: usize) -> f32 {
        let [r, g, b, _] = world_lightmap(time, brightness).build()[light];
        r.min(g).min(b)
    }

    /// Bedrock's default brightness leaves moonlit ground at about a third of full light.
    #[test]
    fn the_ground_is_visible_at_midnight() {
        let ground = darkest_channel(MIDNIGHT, 50, OPEN_SKY);
        assert!((0.3..0.4).contains(&ground), "{ground}");
        assert!(darkest_channel(MIDNIGHT, 50, UNLIT) > 0.05);
    }

    #[test]
    fn brightness_lifts_the_dark_and_leaves_daylight_alone() {
        for light in [OPEN_SKY, UNLIT] {
            let [low, mid, high] =
                [0, 50, 100].map(|percent| darkest_channel(MIDNIGHT, percent, light));
            assert!(low < mid && mid < high, "{low} {mid} {high}");
        }
        let noon = [0, 100].map(|percent| darkest_channel(6_000, percent, OPEN_SKY));
        assert!(noon.iter().all(|light| *light > 0.95), "{noon:?}");
    }
}
