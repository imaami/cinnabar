//! Sounds the client makes itself the moment something happens, without waiting for the server.

use actor_animation::consumables::{ConsumeAnimation, consume_animation};
use assets::{
    FloatRange, SoundEventTables,
    facts::{VanillaEntity, entity::NativeEntityClass},
    item_use::ItemConsumption,
};
use client_world::{ActorStatusNotice, WorldAuthority};
use protocol::{ActorKind, ActorStatusKind};

use crate::{EchoSubject, LocalCue, MotionSample, SoundRequest, route::SPLASH_EVENT};

/// Seconds between block hit sounds while mining (vanilla 200 ms).
pub const HIT_INTERVAL: f32 = 0.2;

const PLAYER: &str = VanillaEntity::Player.identifier();
/// Height fraction of an actor's box standing in for its head attach point.
const HEAD_HEIGHT_FRACTION: f32 = 0.9;

/// Sound `event`, such as `hit` or `break`, of a block of `material` in `cell`.
pub fn block_request(
    tables: &SoundEventTables,
    event: &str,
    material: &str,
    cell: [i32; 3],
) -> Option<SoundRequest> {
    let route = tables.block(material, event)?;
    Some(SoundRequest::from(route).at(center(cell)))
}

fn center(cell: [i32; 3]) -> [f32; 3] {
    cell.map(|axis| axis as f32 + 0.5)
}

/// What the player's own `cue` sounds like on ground of `material`.
pub fn motion_request(
    tables: &SoundEventTables,
    cue: LocalCue,
    sample: &MotionSample,
    material: Option<&str>,
) -> Option<SoundRequest> {
    let on_ground = |event| tables.interactive(PLAYER, event, material?);
    let in_water = |event, volume| {
        let mut route = tables.entity(PLAYER, event, None)?;
        route.volume = FloatRange {
            min: volume,
            max: volume,
        };
        Some(route)
    };
    let route = match cue {
        LocalCue::Step => on_ground("step"),
        LocalCue::Jump => on_ground("jump"),
        LocalCue::Land { .. } => on_ground("land"),
        LocalCue::Swim { volume } => in_water("swim", volume),
        LocalCue::Splash { volume } => in_water(SPLASH_EVENT, volume),
    }?;
    Some(SoundRequest::from(route).at(motion_position(cue, sample)))
}

/// Splashes originate at water sensing before travel; other cues use the completed position.
fn motion_position(cue: LocalCue, sample: &MotionSample) -> [f32; 3] {
    std::array::from_fn(|axis| {
        let previous = if matches!(cue, LocalCue::Splash { .. }) {
            f64::from(sample.movement[axis])
        } else {
            0.0
        };
        (sample.position[axis] - previous) as f32
    })
}

/// The player's sound for an attack `event`, such as `attack.strong`, at `position`.
pub fn attack_request(
    tables: &SoundEventTables,
    event: &str,
    position: [f32; 3],
) -> Option<SoundRequest> {
    let route = tables.entity(PLAYER, event, None)?;
    Some(SoundRequest::from(route).at(position))
}

/// What the player hears as their eyes go under water, or come up again.
pub fn submersion_request(underwater: bool) -> SoundRequest {
    SoundRequest::new(if underwater {
        "ambient.underwater.enter"
    } else {
        "ambient.underwater.exit"
    })
}

/// The player's sound for an item dropped from `position`.
pub fn drop_request(tables: &SoundEventTables, position: [f32; 3]) -> Option<SoundRequest> {
    let route = tables.individual("drop.slot")?.clone();
    Some(SoundRequest::from(route).at(position))
}

/// Selects the sound event from the same admitted consumption fact as first-person animation.
pub fn consume_event(consumption: ItemConsumption) -> Option<&'static str> {
    match consumption {
        ItemConsumption::Eat => Some("eat"),
        ItemConsumption::Drink => Some("drink"),
        ItemConsumption::Honey => Some("drink.honey"),
        ItemConsumption::Unresolved | ItemConsumption::None => None,
    }
}

/// Whether the admitted use scatters food crumbs through local eating cues.
pub fn predicts_bites(consumption: ItemConsumption) -> bool {
    matches!(consume_animation(consumption), Some(ConsumeAnimation::Eat))
}

/// The step's sound, then the burp of food it finishes.
pub fn consume_requests(
    tables: &SoundEventTables,
    consumption: ItemConsumption,
    finishes: bool,
    position: [f32; 3],
) -> Vec<SoundRequest> {
    let Some(event) = consume_event(consumption) else {
        return Vec::new();
    };
    let burp = (finishes && predicts_bites(consumption))
        .then(|| tables.individual("burp").cloned())
        .flatten();
    tables
        .entity(PLAYER, event, None)
        .into_iter()
        .chain(burp)
        .map(|route| SoundRequest::from(route).at(position))
        .collect()
}

/// An actor's cry, and how to tell the server's copy of it.
pub struct StatusSound {
    pub event: &'static str,
    pub subject: EchoSubject,
    pub request: SoundRequest,
}

/// Hurt or death sound of the actor in `notice`, from its head.
pub fn status_sound(
    tables: &SoundEventTables,
    world: &WorldAuthority,
    notice: &ActorStatusNotice,
) -> Option<StatusSound> {
    let (identifier, unique_id, class) = if notice.runtime_id == world.local_player_runtime_id() {
        let player = world.local_player_unique_id();
        (PLAYER, player, NativeEntityClass::Player)
    } else {
        let actor = world.actor(notice.runtime_id)?;
        let identifier = match &actor.kind {
            ActorKind::Player { .. } => PLAYER,
            ActorKind::Entity { identifier } => identifier.as_ref(),
        };
        (identifier, actor.unique_id, actor.entity_fact.native_class)
    };
    let (event, request) = status_request(tables, identifier, class, notice)?;
    Some(StatusSound {
        event,
        subject: EchoSubject::Actor(unique_id),
        request,
    })
}

/// Hurt or death sound of `identifier` for a status `notice`, from the actor's head.
fn status_request(
    tables: &SoundEventTables,
    identifier: &str,
    class: NativeEntityClass,
    notice: &ActorStatusNotice,
) -> Option<(&'static str, SoundRequest)> {
    let event = match notice.kind {
        ActorStatusKind::Hurt | ActorStatusKind::HurtWithoutDamage => "hurt",
        ActorStatusKind::Death if class == NativeEntityClass::EnderDragon => {
            return None;
        }
        ActorStatusKind::Death => "death",
        _ => return None,
    };
    let route = tables.entity(identifier, event, None)?;
    let mut head = notice.position;
    head[1] += notice.height.unwrap_or(0.0).max(0.0) * HEAD_HEIGHT_FRACTION;
    Some((event, SoundRequest::from(route).at(head)))
}

/// Splash a fishing hook plays from itself when a fish bites; a silent hook stays quiet.
pub fn fishing_bite_request(
    tables: &SoundEventTables,
    notice: &ActorStatusNotice,
) -> Option<SoundRequest> {
    let hook = notice.fishing.as_ref()?;
    if notice.kind != ActorStatusKind::FishHookBite || hook.silent {
        return None;
    }
    let route = tables.entity(&hook.identifier, SPLASH_EVENT, None)?;
    Some(SoundRequest::from(route).at(notice.position))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolves an original compatibility fixture before checking its consumption sound.
    fn fixture_consume_event(identifier: &str) -> Option<&'static str> {
        let profile = assets::item_use::diagnostic_profile(identifier);
        consume_event(client_world::resolve_item_use(&profile, Some(32), None).consumption)
    }

    #[test]
    fn consumables_are_classified() {
        assert_eq!(fixture_consume_event("minecraft:bread"), Some("eat"));
        assert_eq!(fixture_consume_event("minecraft:potion"), Some("drink"));
        assert_eq!(
            fixture_consume_event("minecraft:honey_bottle"),
            Some("drink.honey")
        );
        assert_eq!(
            fixture_consume_event("minecraft:experience_bottle"),
            None,
            "thrown"
        );
        assert_eq!(fixture_consume_event("minecraft:stone"), None);
    }

    #[test]
    fn only_admitted_eating_uses_predict_local_bites() {
        assert!(predicts_bites(ItemConsumption::Eat));
        for consumption in [
            ItemConsumption::Drink,
            ItemConsumption::Honey,
            ItemConsumption::None,
            ItemConsumption::Unresolved,
        ] {
            assert!(!predicts_bites(consumption));
        }
    }

    /// Every step sounds as its item is consumed; only food burps, on the step that finishes it.
    #[test]
    fn steps_voice_their_consumption_and_only_finished_food_burps() {
        let tables = SoundEventTables::from_json(
            &serde_json::json!({
                "entity_sounds": {"entities": {"player": {"events": {
                    "eat": "random.eat", "drink": "random.drink",
                    "drink.honey": "random.drink_honey"}}}},
                "individual_event_sounds": {"events": {"burp": "random.burp"}}}),
            &serde_json::json!({}),
        );
        for (consumption, finishes, expected) in [
            (ItemConsumption::Eat, false, vec!["random.eat"]),
            (
                ItemConsumption::Eat,
                true,
                vec!["random.eat", "random.burp"],
            ),
            (ItemConsumption::Drink, false, vec!["random.drink"]),
            (ItemConsumption::Drink, true, vec!["random.drink"]),
            (ItemConsumption::Honey, true, vec!["random.drink_honey"]),
            (ItemConsumption::None, true, vec![]),
        ] {
            let requests = consume_requests(&tables, consumption, finishes, [1.0, 65.62, 1.0]);
            let names: Vec<_> = requests.iter().map(|request| &*request.name).collect();
            assert_eq!(names, expected, "{consumption:?}, finishes: {finishes}");
        }
    }

    // Only the local player's status was voiced; remote players and mobs stayed silent.
    #[test]
    fn remote_actor_status_voices_its_own_hurt_sound_from_the_head() {
        let tables = SoundEventTables::from_json(
            &serde_json::json!({"entity_sounds": {
                "defaults": {"events": {"hurt": "game.hurt", "death": "game.death"}},
                "entities": {"zombie": {"events": {"hurt": "mob.zombie.hurt"}},
                    "armor_stand": {"events": {"hurt": ""}}}}}),
            &serde_json::json!({}),
        );
        let notice = |kind| ActorStatusNotice {
            runtime_id: 9,
            kind,
            data: 0,
            position: [1.0, 64.0, 1.0],
            height: Some(2.0),
            eating_position: [0.0; 3],
            fishing: None,
        };
        let (event, hurt) = status_request(
            &tables,
            "minecraft:zombie",
            assets::facts::entity::EntityFacts::pinned()
                .get("minecraft:zombie")
                .native_class,
            &notice(ActorStatusKind::Hurt),
        )
        .unwrap();
        assert_eq!((event, &*hurt.name), ("hurt", "mob.zombie.hurt"));
        assert_eq!(hurt.position, Some([1.0, 65.8, 1.0]));
        let (_, death) = status_request(
            &tables,
            "minecraft:zombie",
            assets::facts::entity::EntityFacts::pinned()
                .get("minecraft:zombie")
                .native_class,
            &notice(ActorStatusKind::Death),
        )
        .unwrap();
        assert_eq!(&*death.name, "game.death");
        let silent = status_request(
            &tables,
            "minecraft:armor_stand",
            assets::facts::entity::EntityFacts::pinned()
                .get("minecraft:armor_stand")
                .native_class,
            &notice(ActorStatusKind::Hurt),
        );
        assert!(silent.is_none());
    }

    #[test]
    fn the_local_player_cries_as_a_player_and_strangers_stay_silent() {
        let tables = SoundEventTables::from_json(
            &serde_json::json!({"entity_sounds": {
                "defaults": {"events": {"hurt": "game.hurt"}},
                "entities": {"player": {"events": {"hurt": "game.player.hurt"}}}}}),
            &serde_json::json!({}),
        );
        let bootstrap = protocol::WorldBootstrap {
            dimension: 0,
            local_player_runtime_id: 1,
            local_player_unique_id: -7,
            player_position: [0.0; 3],
            world_spawn_position: [0; 3],
            air_network_id: 0,
            block_network_ids_are_hashes: false,
        };
        let assets = std::sync::Arc::new(assets::RuntimeAssets::diagnostic());
        let world = WorldAuthority::new(bootstrap, assets, None, [0.0; 3], None);
        let notice = |runtime_id| ActorStatusNotice {
            runtime_id,
            kind: ActorStatusKind::Hurt,
            data: 0,
            position: [1.0, 64.0, 1.0],
            height: Some(1.8),
            eating_position: [0.0; 3],
            fishing: None,
        };
        let own = status_sound(&tables, &world, &notice(1)).unwrap();
        assert_eq!(
            (own.event, &*own.request.name),
            ("hurt", "game.player.hurt")
        );
        assert_eq!(own.subject, EchoSubject::Actor(-7));
        assert!(status_sound(&tables, &world, &notice(9)).is_none());
    }

    #[test]
    fn a_fish_bite_splashes_from_the_hook_unless_it_is_silent() {
        let tables = SoundEventTables::from_json(
            &serde_json::json!({"entity_sounds": {"entities": {"fishing_hook": {
                "volume": 0.25, "pitch": [0.6, 1.4], "events": {"splash": "random.splash"}
            }}}}),
            &serde_json::json!({}),
        );
        let hook = client_world::FishingHookPose {
            identifier: "minecraft:fishing_hook".into(),
            bottom: 62.75,
            width: 0.25,
            fish_offset: [0.0; 2],
            fish_angle: 0.0,
            silent: false,
        };
        let notice = ActorStatusNotice {
            runtime_id: 9,
            kind: ActorStatusKind::FishHookBite,
            data: 0,
            position: [4.25, 62.75, -3.5],
            height: Some(0.25),
            eating_position: [4.25, 62.75, -3.5],
            fishing: Some(hook.clone()),
        };
        // The notice alone routes the splash, so a hook removed in the same batch still sounds.
        let splash = fishing_bite_request(&tables, &notice).unwrap();
        assert_eq!(&*splash.name, "random.splash");
        assert_eq!(splash.position, Some([4.25, 62.75, -3.5]));
        assert_eq!((splash.volume.min, splash.volume.max), (0.25, 0.25));
        assert_eq!((splash.pitch.min, splash.pitch.max), (0.6, 1.4));
        for quiet in [
            ActorStatusNotice {
                fishing: Some(client_world::FishingHookPose {
                    silent: true,
                    ..hook.clone()
                }),
                ..notice.clone()
            },
            ActorStatusNotice {
                kind: ActorStatusKind::FishHookPosition,
                ..notice.clone()
            },
            ActorStatusNotice {
                fishing: None,
                ..notice.clone()
            },
        ] {
            assert!(fishing_bite_request(&tables, &quiet).is_none());
        }
    }

    #[test]
    fn dragon_death_audio_waits_for_the_server_sound_event() {
        let tables = SoundEventTables::from_json(
            &serde_json::json!({"entity_sounds": {"entities": {
                "ender_dragon": {"volume": 80.0, "pitch": [0.8, 1.2], "events": {
                    "death": "mob.enderdragon.death", "hurt": "mob.enderdragon.hit"
                }}
            }}}),
            &serde_json::json!({}),
        );
        let notice = ActorStatusNotice {
            runtime_id: 9,
            kind: ActorStatusKind::Death,
            data: 0,
            position: [1.0, 64.0, 1.0],
            height: Some(4.0),
            eating_position: [0.0; 3],
            fishing: None,
        };
        assert!(
            status_request(
                &tables,
                "minecraft:ender_dragon",
                assets::facts::entity::EntityFacts::pinned()
                    .get("minecraft:ender_dragon")
                    .native_class,
                &notice
            )
            .is_none(),
            "the death status starts the visual sequence without an early voice"
        );
        let hurt = ActorStatusNotice {
            kind: ActorStatusKind::Hurt,
            ..notice
        };
        assert!(
            status_request(
                &tables,
                "minecraft:ender_dragon",
                assets::facts::entity::EntityFacts::pinned()
                    .get("minecraft:ender_dragon")
                    .native_class,
                &hurt
            )
            .is_some()
        );
        let event = protocol::LevelAudioEvent {
            sound_event: "death".into(),
            position: [1.0, 64.2, 1.0],
            data: -1,
            actor_identifier: "minecraft:ender_dragon".into(),
            is_baby: false,
            is_global: false,
            actor_unique_id: -1,
            fire_at_position: None,
        };
        let request = crate::level_sound_request(&tables, &event, &|_| None, None)
            .expect("the explicit server event owns the death voice");
        assert_eq!(&*request.name, "mob.enderdragon.death");
        assert_eq!(request.position, Some(event.position));
        assert_eq!(
            request.volume,
            FloatRange {
                min: 80.0,
                max: 80.0
            }
        );
        assert_eq!(request.pitch, FloatRange { min: 0.8, max: 1.2 });
    }

    /// Vanilla spaces mining hit sounds 200 ms apart.
    #[test]
    fn mining_hits_follow_the_reference_interval() {
        assert_eq!(HIT_INTERVAL, 0.2);
    }

    #[test]
    fn cell_centers_offset_by_half_a_block() {
        assert_eq!(center([1, -2, 3]), [1.5, -1.5, 3.5]);
    }

    #[test]
    fn attack_cues_voice_the_player_attack_sound_at_the_player() {
        let tables = SoundEventTables::from_json(
            &serde_json::json!({"entity_sounds": {"entities": {"player": {
                "volume": 1.0, "pitch": [0.8, 1.2], "events": {
                    "attack.critical": "game.player.attack.critical",
                    "attack.strong": "game.player.attack.strong"}}}}}),
            &serde_json::json!({}),
        );
        let request = attack_request(&tables, "attack.critical", [1.0, 65.62, 1.0]).unwrap();
        assert_eq!(&*request.name, "game.player.attack.critical");
        assert_eq!(request.position, Some([1.0, 65.62, 1.0]));
        assert!(attack_request(&tables, "attack.nodamage", [0.0; 3]).is_none());
    }

    #[test]
    fn splash_position_precedes_water_travel_and_other_cues_use_completed_feet() {
        let sample = MotionSample {
            position: [3.0, -2.0, 5.0],
            velocity_y: -1.6,
            entry_velocity: [0.0, -2.0, 0.0],
            movement: [0.5, -1.5, 0.25],
            on_ground: false,
            sneaking: false,
            in_water: true,
        };
        assert_eq!(
            motion_position(LocalCue::Splash { volume: 0.4 }, &sample),
            [2.5, -0.5, 4.75]
        );
        for cue in [
            LocalCue::Step,
            LocalCue::Jump,
            LocalCue::Land { speed: 2.0 },
            LocalCue::Swim { volume: 0.4 },
        ] {
            assert_eq!(motion_position(cue, &sample), [3.0, -2.0, 5.0]);
        }
    }
}
