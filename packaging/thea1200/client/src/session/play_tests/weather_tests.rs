//! Rain, snow and lightning around the player.

use super::*;
use crate::session::weather::Weather;
use protocol::{
    BiomeDefinitionEvent, BiomeDefinitionsEvent, ItemNbtEdit, WeatherChannel, WeatherUpdateEvent,
    edit_item_extra,
};
use protocol_ids::Enchantment;
use sha2::{Digest, Sha256};
use sound_routing::RAIN_SOUND;

const BIOME: u16 = 42;
/// Temperature and downfall.
const WARM: (f32, f32) = (0.8, 0.4);
const COLD: (f32, f32) = (0.0, 0.5);
const DRY: (f32, f32) = (2.0, 0.0);
/// The ticks in which a clear sky turns into full rain.
const TURN: u32 = 100;
const TRIDENT: &str = "minecraft:trident";

impl Play {
    /// A player on a floor in a biome of this climate.
    fn in_climate((temperature, downfall): (f32, f32)) -> Self {
        let mut play = Self::with_particles(PlayerGameMode::Survival);
        let definition = BiomeDefinitionEvent {
            biome_id: Some(BIOME),
            name: "test:climate".into(),
            temperature,
            downfall,
            snow_foliage: 0.0,
            max_snow_accumulation: None,
            map_water_color: 0,
        };
        play.receive(WorldEvent::BiomeDefinitions(BiomeDefinitionsEvent {
            definitions: [definition].into(),
        }));
        let WorldEvent::LevelChunk(mut column) = air_column(&play.world.stream) else {
            unreachable!();
        };
        // The biome of the lowest section is that of all others.
        let sections = protocol::vanilla_dimension_range(0).unwrap();
        column.payload.extend([1, 2 * BIOME as u8]);
        let same = std::iter::repeat_n(0xff, sections.sub_chunk_count - 1);
        column.payload.extend(same);
        column.payload.push(0);
        play.receive(WorldEvent::LevelChunk(column));
        play.lay_floor();
        play
    }

    /// The server lets it rain and thunder this hard from now on.
    fn announce(&mut self, rain: f32, thunder: f32) {
        for (channel, level) in [
            (WeatherChannel::Rain, rain),
            (WeatherChannel::Lightning, thunder),
        ] {
            let event = CommittedControlEvent::Weather {
                sequence: 1_000,
                update: WeatherUpdateEvent { channel, level },
            };
            assert!(!self.world.apply_control(event, &self.net));
        }
    }

    fn enter(&mut self, dimension: i32) {
        self.receive(WorldEvent::ChangeDimension(ChangeDimensionEvent {
            dimension,
            position: EYE,
            respawn: false,
            loading_screen_id: None,
        }));
    }

    /// What a frame right at the last tick shows of the weather.
    fn storm(&self) -> Storm {
        self.world.weather.storm(0.0)
    }

    fn hears_rain(&mut self) -> bool {
        self.heard().iter().any(|name| **name == *RAIN_SOUND)
    }

    /// Lets lightning strike beside the player.
    fn strike(&mut self, id: u64) {
        self.receive(WorldEvent::Actor(ActorEvent::Spawn(ActorSpawnEvent {
            dimension: 0,
            unique_id: id as i64,
            runtime_id: id,
            kind: ActorKind::Entity {
                identifier: "minecraft:lightning_bolt".into(),
            },
            position: [10.5, 1.0, 12.5],
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            head_yaw: 0.0,
            body_yaw: 0.0,
            held_item: Default::default(),
            metadata: [].into(),
            attributes: [].into(),
            properties: [].into(),
            links: [].into(),
        })));
    }
}

/// The console used to show a clear sky whatever the server said.
#[test]
fn rain_comes_slowly_splashes_sounds_and_goes() {
    let mut play = Play::in_climate(WARM);
    play.tick(10);
    assert_eq!(play.storm(), Storm::default());
    assert!(play.world.weather.falling().is_none());
    assert!(!play.hears_rain());

    play.announce(1.0, 0.5);
    play.tick(TURN / 4);
    let drizzle = play.storm();
    assert!((0.2..0.3).contains(&drizzle.rain), "{drizzle:?}");
    let soon = play.world.weather.storm(0.5);
    assert!(soon.rain > drizzle.rain, "{soon:?} between two ticks");
    play.tick(TURN);
    let storm = play.storm();
    assert_eq!((storm.rain, storm.thunder), (1.0, 0.5));
    assert!(storm.haze > drizzle.haze && drizzle.haze > 0.0);
    assert!(play.world.weather.falling().is_some());
    assert!(play.flying() > 0, "drops splash");
    assert!(play.hears_rain());
    play.show();
    assert!(!play.hears_rain(), "a frame without a tick adds no sounds");

    play.announce(0.0, 0.0);
    play.tick(TURN + 20);
    play.heard();
    play.tick(10);
    let clear = play.storm();
    assert_eq!((clear.rain, clear.thunder), (0.0, 0.0));
    assert!(clear.haze < storm.haze);
    assert!(play.world.weather.falling().is_none());
    assert_eq!(play.flying(), 0);
    assert!(!play.hears_rain());
}

#[test]
fn snow_falls_silently_and_a_desert_stays_dry() {
    for (climate, snows) in [(COLD, true), (DRY, false)] {
        let mut play = Play::in_climate(climate);
        play.announce(1.0, 0.0);
        play.tick(TURN + 20);
        let falling = play.world.weather.falling().unwrap();
        let [rain, snow] = falling.sim().intensity();
        assert!(rain == 0.0 && (snow > 0.0) == snows, "{rain} {snow}");
        assert_eq!(play.storm().haze > 0.0, snows);
        assert_eq!(play.flying(), 0);
        assert!(!play.hears_rain());
    }
}

#[test]
fn whoever_joins_or_comes_back_finds_the_weather_as_it_is() {
    let mut play = Play::in_climate(WARM);
    play.world.weather = Weather::new(&WorldEnvironmentBootstrap {
        initial_time: 6_000,
        day_cycle_lock_time: 0,
        daylight_cycle_enabled: true,
        weather_cycle_enabled: true,
        rain_level: 1.0,
        lightning_level: 1.0,
    });
    play.tick(1);
    assert_eq!((play.storm().rain, play.storm().thunder), (1.0, 1.0));

    play.enter(NETHER_DIMENSION_ID);
    play.tick(4);
    play.heard();
    // Servers stop the weather for whoever leaves it.
    play.announce(0.0, 0.0);
    play.tick(20);
    assert_eq!(play.storm(), Storm::default(), "no sky, no weather");
    assert!(play.world.weather.falling().is_none());
    assert!(!play.hears_rain());

    play.enter(OVERWORLD_DIMENSION_ID);
    play.announce(1.0, 1.0);
    play.tick(1);
    assert_eq!((play.storm().rain, play.storm().thunder), (1.0, 1.0));
}

#[test]
fn lightning_lights_up_the_sky_for_a_moment() {
    let mut play = Play::in_climate(WARM);
    play.strike(70);
    play.tick(1);
    assert_eq!(play.storm().flash, 1.0);
    assert!(!play.world.weather.bolts().is_empty());
    let between = play.world.weather.storm(0.5).flash;
    play.tick(1);
    let fading = play.storm().flash;
    assert!(fading < between && between < 1.0, "{fading} {between}");
    play.tick(10);
    assert_eq!(play.storm().flash, 0.0, "the same bolt strikes once");
    assert!(play.world.weather.bolts().is_empty());
}

/// Only water used to count as wet, though the real game lets Riptide work in the rain too.
#[test]
fn riptide_pulls_its_thrower_along_in_the_rain() {
    for (climate, rain, flies) in [(WARM, 1.0, true), (WARM, 0.0, false), (DRY, 1.0, false)] {
        let mut play = Play::in_climate(climate);
        play.announce(rain, 0.0);
        play.give(&[(TRIDENT, 1)]);
        let trident = play.world.items.player.selected_backing_stack().unwrap();
        let riptide = (i16::from(Enchantment::Riptide.wire_value()), 3);
        let mut slots = vec![NetworkItemStack::empty(); PLAYER_INVENTORY_SLOTS.into()];
        slots[0] = enchanted(trident, riptide);
        play.receive_slots(PLAYER_INVENTORY_WINDOW_ID, slots);
        play.face(UP);
        play.tick(TURN);
        play.press(Action::Use);
        play.tick(20);
        play.release(Action::Use);
        play.tick(5);
        let risen = play.world.current_eye().y - EYE[1];
        assert_eq!(risen > 2.0, flies, "{risen} blocks up");
    }
}

/// The same item with an enchantment, given by its number and its level.
fn enchanted(stack: &NetworkItemStack, enchantment: (i16, i16)) -> NetworkItemStack {
    let edit = ItemNbtEdit {
        enchantments: Some(vec![enchantment]),
        ..Default::default()
    };
    let extra_data = edit_item_extra(&stack.extra_data, &edit).unwrap();
    NetworkItemStack {
        nbt_digest: Sha256::digest(&extra_data).into(),
        extra_data,
        ..stack.clone()
    }
}
