use super::*;
use protocol::{
    ActorEvent, ActorKind, ActorSpawnEvent, BiomeDefinitionEvent, BiomeDefinitionsEvent,
    LevelChunkEvent, LevelChunkMode, WorldBootstrap, WorldEvent,
};
use render_model::{OCCLUSION_BLOCKED, OCCLUSION_OPEN, PARTICLE_BOX};
use std::collections::BTreeSet;

const BIOME: u16 = 42;
/// The first Y above the only blocks, which fill the lowest section of the world.
const SURFACE: i32 = -48;
/// In the middle of the loaded columns, just above the ground.
const CAMERA: [f32; 3] = [8.5, SURFACE as f32 + 1.62, 8.5];
const WARM: (f32, f32) = (0.8, 0.4);
const COLD: (f32, f32) = (0.0, 0.5);
const DRY: (f32, f32) = (2.0, 0.0);
const HEAD: f32 = 1.8;

/// Lets `stream` take in `event`.
fn receive(stream: &mut WorldStream, event: WorldEvent) {
    let sequence = stream.committed_sequence() + 1;
    stream.submit(sequence, event).unwrap();
    test_time::eventually("the world to change", || {
        stream.poll(CAMERA, 0);
        stream.committed_sequence() == sequence
    });
}

/// A world without any loaded chunk.
fn unloaded() -> WorldStream {
    WorldStream::new(WorldBootstrap {
        dimension: 0,
        local_player_runtime_id: 1,
        local_player_unique_id: 1,
        player_position: CAMERA,
        world_spawn_position: [0; 3],
        air_network_id: protocol_ids::SEQUENTIAL_AIR_NETWORK_ID,
        block_network_ids_are_hashes: false,
    })
}

/// Flat ground in the nine chunks around the camera, in a biome of `(temperature, downfall)`.
fn ground((temperature, downfall): (f32, f32)) -> WorldStream {
    let mut stream = unloaded();
    let definition = BiomeDefinitionEvent {
        biome_id: Some(BIOME),
        name: "test:climate".into(),
        temperature,
        downfall,
        snow_foliage: 0.0,
        max_snow_accumulation: None,
        map_water_color: 0,
    };
    receive(
        &mut stream,
        WorldEvent::BiomeDefinitions(BiomeDefinitionsEvent {
            definitions: [definition].into(),
        }),
    );
    for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
        // One section of a single block, then one biome for the whole height.
        let mut payload = vec![8, 1, 1, 2, 1, 2 * BIOME as u8];
        let sections = protocol::vanilla_dimension_range(0)
            .unwrap()
            .sub_chunk_count;
        payload.extend(std::iter::repeat_n(0xff, sections - 1));
        payload.push(0);
        receive(
            &mut stream,
            WorldEvent::LevelChunk(LevelChunkEvent {
                dimension: 0,
                x,
                z,
                mode: LevelChunkMode::Inline { count: 1 },
                payload,
            }),
        );
    }
    stream
}

#[test]
fn rain_and_snow_land_on_loaded_ground_and_dry_ground_gets_neither() {
    for (climate, landing) in [
        (WARM, [SURFACE, OCCLUSION_BLOCKED]),
        (COLD, [OCCLUSION_BLOCKED, SURFACE]),
        (DRY, [OCCLUSION_BLOCKED; 2]),
    ] {
        let stream = ground(climate);
        let mut cadence = PrecipitationCadence::default();
        assert!(cadence.advance(&stream, CAMERA, 1.0, 100));
        for (x, z) in [(8, 8), (-16, 31)] {
            assert_eq!(cadence.grid().column(x, z), Some(landing), "{climate:?}");
        }
        let unloaded = cadence.grid().column(-17, 8);
        assert_eq!(unloaded, Some([OCCLUSION_OPEN; 2]), "{climate:?}");

        let [rain, snow] = [WARM, COLD].map(|falls| f32::from(u8::from(falls == climate)));
        assert_eq!(cadence.mix(), PrecipitationMix { rain, snow });
        let wet = if climate == DRY {
            0
        } else {
            PRECIPITATION_SAMPLE_OFFSETS.len()
        };
        assert_eq!(cadence.wet_samples(), wet, "{climate:?}");
        let intensity = cadence.sim().intensity();
        assert_eq!(
            [intensity[0] > 0.0, intensity[1] > 0.0],
            [rain > 0.0, snow > 0.0]
        );
        assert_eq!(cadence.splashes().is_empty(), climate != WARM);
        for [_, y, _] in cadence.splashes() {
            assert_eq!(*y, SURFACE as f32);
        }
    }
}

#[test]
fn light_rain_falls_thinner() {
    let stream = ground(WARM);
    let [light, heavy] = [0.25, 1.0].map(|level| {
        let mut cadence = PrecipitationCadence::default();
        cadence.advance(&stream, CAMERA, level, 1);
        assert_eq!(cadence.mix().rain, level);
        let all = PRECIPITATION_SAMPLE_OFFSETS.len();
        assert_eq!(cadence.wet_samples(), all, "drizzle falls everywhere too");
        cadence.sim().intensity()[0]
    });
    assert_eq!(light, heavy * 0.25);
}

/// The drops move once per tick however often the caller looks, and a stall does not make the
/// caller pay for all of it.
#[test]
fn each_tick_passes_once_and_a_stall_passes_a_few() {
    let stream = ground(WARM);
    let layers = |cadence: &PrecipitationCadence| {
        let mut layers = Vec::new();
        cadence.sim().frame([0.0; 3], [0.0; 3], 1.0, &mut layers);
        layers
    };
    let fell_between = |first: u64, second: u64| {
        let mut cadence = PrecipitationCadence::default();
        assert!(cadence.advance(&stream, CAMERA, 1.0, first));
        let before = layers(&cadence);
        assert!(cadence.advance(&stream, CAMERA, 1.0, second));
        let after = layers(&cadence);
        assert!(!cadence.advance(&stream, CAMERA, 1.0, second));
        assert_eq!(layers(&cadence), after);
        let ticks = before.iter().zip(&after).map(|(before, after)| {
            let fell = (before.base_offset[1] - after.base_offset[1]).rem_euclid(PARTICLE_BOX);
            (fell / -after.velocity[1]).round() as u64
        });
        ticks.collect::<BTreeSet<_>>()
    };
    for (first, second, ticks) in [
        (100, 101, 1),
        (100, 104, 4),
        (100, 110, 10),
        (100, 5_000, 10),
    ] {
        let fell = fell_between(first, second);
        assert_eq!(fell, BTreeSet::from([ticks]), "{first} to {second}");
    }
}

/// Ground that changes while it rains is found within a second.
#[test]
fn rain_finds_new_ground() {
    let mut cadence = PrecipitationCadence::default();
    cadence.advance(&unloaded(), CAMERA, 1.0, 1);
    assert_eq!(cadence.grid().column(8, 8), Some([OCCLUSION_OPEN; 2]));
    let ground = ground(WARM);
    for tick in 2..=20 {
        cadence.advance(&ground, CAMERA, 1.0, tick);
    }
    let landing = Some([SURFACE, OCCLUSION_BLOCKED]);
    assert_eq!(cadence.grid().column(8, 8), landing);
    assert_eq!(cadence.grid().column(-16, -16), landing);
}

fn strike(stream: &mut WorldStream, id: u64) {
    receive(
        stream,
        WorldEvent::Actor(ActorEvent::Spawn(ActorSpawnEvent {
            dimension: 0,
            unique_id: id as i64,
            runtime_id: id,
            kind: ActorKind::Entity {
                identifier: "minecraft:lightning_bolt".into(),
            },
            position: [8.0, SURFACE as f32, 8.0],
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
        })),
    );
}

#[test]
fn a_bolt_strikes_once_flickers_and_fades() {
    let mut stream = ground(WARM);
    let mut bolts = LightningBolts::default();
    let mut ribbons = Vec::new();
    assert!(!bolts.show(&stream, &mut ribbons));
    assert!(ribbons.is_empty());

    strike(&mut stream, 7);
    assert!(bolts.show(&stream, &mut ribbons), "it strikes");
    let mut brightness = BTreeSet::new();
    for tick in 0..BOLT_VISIBLE_TICKS {
        assert!(!ribbons.is_empty(), "{tick}");
        brightness.insert(ribbons[0].intensity.to_bits());
        let ends = ribbons.iter().map(|ribbon| ribbon.end);
        assert!(
            ends.into_iter()
                .any(|end| end == [8.0, SURFACE as f32, 8.0])
        );
        stream.advance_actor_interpolation_ticks(1);
        assert!(!bolts.show(&stream, &mut ribbons), "{tick}: it struck once");
    }
    assert_eq!(brightness.len(), 2);
    assert!(ribbons.is_empty(), "it is over");

    strike(&mut stream, 8);
    assert!(bolts.show(&stream, &mut ribbons), "another one strikes");
}

/// Feet at 64 leave the head just under a roof at 66, which rain still passes.
#[test]
fn a_roof_on_the_head_leaves_a_riptide_in_the_rain() {
    let feet = 64.0;
    let position = [8.5, feet + protocol::PLAYER_NETWORK_OFFSET, -3.5];
    assert_eq!(exposed_cell(position, HEAD), [8.0, 67.0, -4.0]);
    assert_eq!(exposed_cell(position, 0.6), [8.0, 66.0, -4.0]);
}

#[test]
fn rain_wets_only_those_it_falls_on() {
    let warm = ground(WARM);
    let on_ground = [8.5, SURFACE as f32 + protocol::PLAYER_NETWORK_OFFSET, 8.5];
    assert!(in_rain(&warm, on_ground, HEAD, 1.0));
    for (place, rain) in [
        (on_ground, 0.0),
        (on_ground, 0.2),
        (on_ground, f32::NAN),
        ([8.5, SURFACE as f32 - 4.0, 8.5], 1.0),
        ([40.5, on_ground[1], 8.5], 1.0),
    ] {
        assert!(!in_rain(&warm, place, HEAD, rain), "{place:?} {rain}");
    }
    for climate in [COLD, DRY] {
        assert!(!in_rain(&ground(climate), on_ground, HEAD, 1.0));
    }
}
