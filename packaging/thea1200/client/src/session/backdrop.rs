//! The sky and the fog of each dimension, and those of water and lava.

use crate::gles::sky::{Backdrop, Sky, Storm};
use assets::facts::dimension_fallback_biome;
use assets::{FogDistance, FogMedium, ResolvedFog, RuntimeAtmosphereAssets};
use meshing::CameraMedium;
use protocol::{END_DIMENSION_ID, NETHER_DIMENSION_ID};
use render_model::celestial::{
    celestial_angle, fog_multipliers, lerp, rain_sky_colour, rgb_to_gamma, rgb_to_linear,
    storm_tint,
};
use render_model::lightning_flash_tint;

/// The fog of places that have no fog of their own, and then the one inside powder snow.
const COMMON_FOGS: [&str; 2] = ["minecraft:fog_default", "minecraft:fog_powder_snow"];

/// Where the eye is, as far as that decides what lies behind the blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub dimension: i32,
    pub medium: CameraMedium,
    /// How bright it is there, from 0 to 1. Water is dark at night.
    pub brightness: f32,
    /// Lets the eye see a little farther in lava.
    pub fire_resistant: bool,
    pub time_ticks: i64,
    /// The weather there.
    pub storm: Storm,
}

/// Returns what lies behind the blocks that an eye at `place` sees, in a world that ends after
/// `view_blocks`. Colors and distances come from the game's files. Without them, whatever has no
/// open sky is black.
pub fn behind(
    place: &Place,
    atmosphere: Option<&RuntimeAtmosphereAssets>,
    view_blocks: f32,
) -> Backdrop {
    let open = Backdrop::open(place.time_ticks, view_blocks);
    let fog = |medium| {
        let fog = atmosphere.and_then(|files| fog(files, place.dimension, medium))?;
        fog.resolve(view_blocks)
    };
    let medium = match place.medium {
        CameraMedium::Air => FogMedium::Air,
        CameraMedium::Water => FogMedium::Water,
        CameraMedium::Lava if place.fire_resistant => FogMedium::LavaResistance,
        CameraMedium::Lava => FogMedium::Lava,
        CameraMedium::PowderSnow => FogMedium::PowderSnow,
    };
    let sky = match (medium, place.dimension) {
        (FogMedium::Air, END_DIMENSION_ID) => Sky::End,
        (FogMedium::Air, NETHER_DIMENSION_ID) => Sky::Fog,
        (FogMedium::Air, _) => return cloud_over(open, place, fog(FogMedium::Weather)),
        _ => Sky::Fog,
    };
    let (color, [start, end]) = match fog(medium) {
        Some(fog) => (fog.rgb, [fog.start, fog.end]),
        None => ([0.0; 3], open.fog_range),
    };
    let color = match medium {
        FogMedium::Air => color,
        _ => color.map(|channel| channel * place.brightness),
    };
    Backdrop {
        sky,
        zenith: color,
        horizon: color,
        fog_range: [start, end.min(view_blocks)],
        storm: place.storm,
    }
}

/// An open sky in the storm of `place`. `fog` is what rain and snow fill the air with.
fn cloud_over(clear: Backdrop, place: &Place, fog: Option<ResolvedFog>) -> Backdrop {
    let storm @ Storm {
        rain,
        thunder,
        haze,
        flash,
    } = place.storm;
    let angle = celestial_angle(place.time_ticks as f64);
    let zenith = storm_tint(clear.zenith, 0.0, thunder);
    let zenith = rain_sky_colour(zenith, angle, rain, haze, thunder);
    let (horizon, [start, end]) = (clear.horizon, clear.fog_range);
    let (horizon, fog_range) = match fog {
        Some(fog) => {
            let light = fog_multipliers(angle);
            let gray = |channel: usize| fog.rgb[channel] * light[channel];
            (
                std::array::from_fn(|channel| lerp(horizon[channel], gray(channel), haze)),
                [lerp(start, fog.start, haze), lerp(end, fog.end, haze)],
            )
        }
        None => (storm_tint(horizon, haze, 0.0), [start, end]),
    };
    let lit = |color| rgb_to_gamma(lightning_flash_tint(rgb_to_linear(color), flash));
    Backdrop {
        zenith: lit(zenith),
        horizon: lit(horizon),
        fog_range,
        storm,
        ..clear
    }
}

/// The fog of `medium` in a dimension's usual biome.
fn fog(
    atmosphere: &RuntimeAtmosphereAssets,
    dimension: i32,
    medium: FogMedium,
) -> Option<FogDistance> {
    let biome = dimension_fallback_biome(dimension);
    let biome = biome.and_then(|biome| atmosphere.biome_profile(biome));
    let fogs = biome.map(|biome| biome.fog_identifier.as_ref()).into_iter();
    fogs.chain(COMMON_FOGS)
        .find_map(|fog| atmosphere.fog_profile(fog)?.distance(medium))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gles::sky::SkyArtwork;
    use crate::screens::tests::local_assets;
    use protocol::OVERWORLD_DIMENSION_ID;

    const VIEW: f32 = 96.0;
    const NOON: i64 = 6_000;
    const MEDIA: [CameraMedium; 3] = [
        CameraMedium::Water,
        CameraMedium::Lava,
        CameraMedium::PowderSnow,
    ];

    fn place(dimension: i32, medium: CameraMedium) -> Place {
        Place {
            dimension,
            medium,
            brightness: 1.0,
            fire_resistant: false,
            time_ticks: NOON,
            storm: Storm::default(),
        }
    }

    /// The atmosphere of the local game files.
    fn atmosphere() -> Option<RuntimeAtmosphereAssets> {
        let atmosphere = SkyArtwork::load(Some(&local_assets()?)).atmosphere;
        Some(atmosphere.expect("the atmosphere file decodes"))
    }

    fn hex([r, g, b]: [f32; 3]) -> String {
        let byte = |channel: f32| (channel * 255.0).round() as u8;
        format!("{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
    }

    #[test]
    fn only_the_air_of_the_overworld_has_an_open_sky() {
        let atmosphere = atmosphere();
        for files in [None, atmosphere.as_ref()] {
            let sky = |dimension, medium| behind(&place(dimension, medium), files, VIEW).sky;
            assert_eq!(sky(OVERWORLD_DIMENSION_ID, CameraMedium::Air), Sky::Open);
            assert_eq!(sky(NETHER_DIMENSION_ID, CameraMedium::Air), Sky::Fog);
            assert_eq!(sky(END_DIMENSION_ID, CameraMedium::Air), Sky::End);
            for medium in MEDIA {
                for dimension in [
                    OVERWORLD_DIMENSION_ID,
                    NETHER_DIMENSION_ID,
                    END_DIMENSION_ID,
                ] {
                    assert_eq!(
                        sky(dimension, medium),
                        Sky::Fog,
                        "{medium:?} in {dimension}"
                    );
                }
            }
        }
    }

    /// The colors and distances are those of the game's `fogs` folder.
    #[test]
    fn fog_looks_as_in_the_games_files() {
        let Some(atmosphere) = atmosphere() else {
            return;
        };
        let fog = |place: Place| {
            let backdrop = behind(&place, Some(&atmosphere), VIEW);
            assert_eq!(backdrop.zenith, backdrop.horizon, "{place:?}");
            (hex(backdrop.horizon), backdrop.fog_range)
        };
        let nether = place(NETHER_DIMENSION_ID, CameraMedium::Air);
        assert_eq!(fog(nether), ("330808".into(), [10.0, 96.0]));
        let end = place(END_DIMENSION_ID, CameraMedium::Air);
        assert_eq!(fog(end), ("0b080c".into(), [0.92 * VIEW, VIEW]));
        let water = place(OVERWORLD_DIMENSION_ID, CameraMedium::Water);
        assert_eq!(fog(water), ("44aff5".into(), [0.0, 60.0]));
        let snow = place(OVERWORLD_DIMENSION_ID, CameraMedium::PowderSnow);
        assert_eq!(fog(snow), ("9fbbc8".into(), [0.0, 2.0]));
        let mut lava = place(NETHER_DIMENSION_ID, CameraMedium::Lava);
        assert_eq!(fog(lava), ("991a00".into(), [0.0, 0.64]));
        lava.fire_resistant = true;
        assert_eq!(fog(lava), ("991a00".into(), [2.0, 4.0]));
    }

    #[test]
    fn water_lava_and_snow_are_as_dark_as_their_surroundings() {
        let Some(atmosphere) = atmosphere() else {
            return;
        };
        let color = |place: &Place| behind(place, Some(&atmosphere), VIEW).horizon;
        for dimension in [OVERWORLD_DIMENSION_ID, NETHER_DIMENSION_ID] {
            for medium in MEDIA {
                let lit = place(dimension, medium);
                let dim = Place {
                    brightness: 0.25,
                    ..lit
                };
                let quarter = color(&lit).map(|channel| channel * 0.25);
                assert_eq!(color(&dim), quarter, "{medium:?} in {dimension}");
            }
        }
        let nether = place(NETHER_DIMENSION_ID, CameraMedium::Air);
        let corner = Place {
            brightness: 0.0,
            ..nether
        };
        assert_eq!(color(&corner), color(&nether), "fog has a color of its own");
    }

    #[test]
    fn nothing_shows_beyond_the_loaded_world() {
        let atmosphere = atmosphere();
        for files in [None, atmosphere.as_ref()] {
            for view_blocks in [48.0, 64.0, 160.0] {
                for dimension in [
                    OVERWORLD_DIMENSION_ID,
                    NETHER_DIMENSION_ID,
                    END_DIMENSION_ID,
                ] {
                    for medium in [CameraMedium::Air].into_iter().chain(MEDIA) {
                        let place = place(dimension, medium);
                        let [start, end] = behind(&place, files, view_blocks).fog_range;
                        assert!(
                            start < end && end <= view_blocks,
                            "{place:?}: {start}..{end}"
                        );
                    }
                }
            }
        }
    }

    /// How far a color is from gray.
    fn hue([r, g, b]: [f32; 3]) -> f32 {
        r.max(g).max(b) - r.min(g).min(b)
    }

    const RAIN: Storm = Storm {
        rain: 1.0,
        thunder: 0.0,
        haze: 1.0,
        flash: 0.0,
    };

    #[test]
    fn rain_grays_the_sky_and_thunder_darkens_it() {
        let atmosphere = atmosphere();
        for files in [None, atmosphere.as_ref()] {
            let sky = |storm: Storm| {
                let open = place(OVERWORLD_DIMENSION_ID, CameraMedium::Air);
                behind(&Place { storm, ..open }, files, VIEW)
            };
            let (clear, rain) = (sky(Storm::default()), sky(RAIN));
            let thunder = Storm {
                thunder: 1.0,
                ..RAIN
            };
            let thunder = sky(thunder);
            for color in [|sky: &Backdrop| sky.zenith, |sky: &Backdrop| sky.horizon] {
                assert!(hue(color(&rain)) < 0.5 * hue(color(&clear)), "{rain:?}");
            }
            assert!(hue(rain.zenith) < 1.0e-3 && thunder.zenith[2] < 0.7 * rain.zenith[2]);
            let soon = Storm { haze: 0.1, ..RAIN };
            let half = sky(soon);
            assert!(hue(half.zenith) < hue(clear.zenith) && hue(half.zenith) > hue(rain.zenith));
            let thunder = Storm {
                thunder: 1.0,
                ..soon
            };
            let thunder = sky(thunder);
            assert!(thunder.zenith[2] < 0.7 * half.zenith[2], "{thunder:?}");
            assert_eq!(rain.storm, RAIN, "the sun and the stars hide too");
        }
    }

    /// The color and the distances are those of the game's `fogs` folder.
    #[test]
    fn rain_fills_the_air_with_fog() {
        let Some(atmosphere) = atmosphere() else {
            return;
        };
        let sky = |dimension, medium, storm| {
            let place = place(dimension, medium);
            behind(&Place { storm, ..place }, Some(&atmosphere), VIEW)
        };
        let air = |storm| sky(OVERWORLD_DIMENSION_ID, CameraMedium::Air, storm);
        let rain = air(RAIN);
        assert_eq!(hex(rain.horizon), "666666");
        assert_eq!(rain.fog_range, [0.23 * VIEW, 0.7 * VIEW]);
        let bolt = Storm { flash: 1.0, ..RAIN };
        for (lit, dark) in [
            (air(bolt).zenith, rain.zenith),
            (air(bolt).horizon, rain.horizon),
        ] {
            assert!(lit[2] > dark[2] + 0.2, "{lit:?} over {dark:?}");
        }
        for (dimension, medium) in [
            (OVERWORLD_DIMENSION_ID, CameraMedium::Water),
            (NETHER_DIMENSION_ID, CameraMedium::Air),
            (END_DIMENSION_ID, CameraMedium::Air),
        ] {
            let [clear, rain] = [Storm::default(), RAIN].map(|storm| sky(dimension, medium, storm));
            assert_eq!(rain.horizon, clear.horizon, "{medium:?} in {dimension}");
            assert_eq!(rain.fog_range, clear.fog_range, "{medium:?} in {dimension}");
        }
    }

    #[test]
    fn night_falls_only_in_the_overworld() {
        let atmosphere = atmosphere();
        for (dimension, has_nights) in [
            (OVERWORLD_DIMENSION_ID, true),
            (NETHER_DIMENSION_ID, false),
            (END_DIMENSION_ID, false),
        ] {
            let day = place(dimension, CameraMedium::Air);
            let night = Place {
                time_ticks: 18_000,
                ..day
            };
            let [day, night] =
                [day, night].map(|place| behind(&place, atmosphere.as_ref(), VIEW).horizon);
            assert_eq!(day != night, has_nights, "{dimension}");
        }
    }
}
