//! Client-predicted sounds tied to local interaction: block hit/break, eating and drinking,
//! the player's own attacks, actor hurt/death status events, and dropped-item pickup.

use std::sync::Arc;

use bevy::prelude::{Local, Message, MessageReader, MessageWriter, Res, ResMut, Time};
use client_world::{ConsumeStep, WorldAuthority};
use sim::PaletteWorld;
use sound_routing::{
    ACTOR_ECHO_SECONDS, BLOCK_ECHO_SECONDS, EchoOrigin, EchoSubject, HIT_INTERVAL, SoundRequest,
    attack_request, block_request, consume_requests, fishing_bite_request, predicts_bites,
    status_sound,
};

use super::{
    engine::AudioEngine,
    systems::{block_lookup, identifier_ref},
};

/// One bite of the local player's food, in step with its eating sound; particles scatter the
/// item's crumbs from it.
#[derive(Debug, Clone, PartialEq, Eq, Message)]
pub struct LocalEatingCue {
    pub identifier: Arc<str>,
    pub metadata: u32,
}

/// A local block interaction the audio runtime should voice before the server confirms it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Message)]
pub enum LocalBlockCue {
    /// A locally completed destroy; preserve its id before prediction replaces it with air.
    Break {
        position: [i32; 3],
        block_runtime_id: i32,
    },
}

/// The local player's attack sound, voiced on the frame the attack is sent. Servers send
/// it only to other players, so no server copy is expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Message)]
pub struct LocalAttackCue {
    /// The player's level sound event, such as `attack.strong`.
    pub event: &'static str,
}

#[derive(Debug, Default)]
pub struct MiningAudio {
    target: Option<([i32; 3], Option<String>, Option<String>)>,
    hit_timer: f32,
}

/// A predicted block sound with the material captured before the world changes.
struct BlockSoundCue {
    event: &'static str,
    identifier: Option<String>,
    component_material: Option<String>,
    cell: [i32; 3],
}

/// Plays mining hits and predicted breaks. Placement audio waits for the server's `place` event.
#[allow(clippy::too_many_arguments)]
pub fn drive_block_cues(
    mut cues: MessageReader<LocalBlockCue>,
    time: Res<Time>,
    world: crate::observations::WorldObservation<'_>,
    collisions: Option<&dyn crate::observations::CollisionLookup>,
    survival: Option<&dyn crate::observations::MiningObservation>,
    mut engine: ResMut<AudioEngine>,
    mut mining: Local<MiningAudio>,
) {
    let (Some(stream), Some(collisions)) = (world.stream.as_ref(), collisions) else {
        cues.clear();
        *mining = MiningAudio::default();
        return;
    };
    if !engine.has_bank() {
        cues.clear();
        return;
    }
    let mode = stream.network_id_mode();
    let lookup = block_lookup(Some(collisions), mode);
    let palette = PaletteWorld::new(
        stream.collision_store(),
        collisions.registry(mode),
        stream.current_dimension(),
        Default::default(),
    );
    let mut requests = Vec::new();
    for cue in cues.read() {
        let LocalBlockCue::Break {
            position,
            block_runtime_id,
        } = *cue;
        let event = "break";
        let runtime_id = block_runtime_id as u32;
        requests.push(BlockSoundCue {
            event,
            identifier: lookup(runtime_id),
            component_material: collisions
                .block_sound_material(mode, runtime_id)
                .map(str::to_owned),
            cell: position,
        });
    }
    let target = survival
        .and_then(|survival| survival.destroying_target())
        .map(|(cell, _face)| cell);
    let previous = mining.target.as_ref().map(|(cell, _, _)| *cell);
    if target != previous {
        mining.hit_timer = 0.0;
        mining.target = target.map(|cell| {
            let runtime_id = palette.primary_runtime_id(cell).ok();
            let identifier = identifier_ref(&palette, collisions, mode, cell).map(str::to_owned);
            let component_material = runtime_id
                .and_then(|runtime_id| collisions.block_sound_material(mode, runtime_id))
                .map(str::to_owned);
            (cell, identifier, component_material)
        });
    }
    if let Some(cell) = mining.target.as_ref().map(|(cell, _, _)| *cell) {
        mining.hit_timer -= time.delta_secs();
        if mining.hit_timer <= 0.0 {
            mining.hit_timer = HIT_INTERVAL;
            let (identifier, component_material) = mining
                .target
                .as_ref()
                .map(|(_, identifier, component_material)| {
                    (identifier.clone(), component_material.clone())
                })
                .unwrap_or_default();
            requests.push(BlockSoundCue {
                event: "hit",
                identifier,
                component_material,
                cell,
            });
        }
    }
    let built: Vec<(&'static str, [i32; 3], SoundRequest)> = {
        let Some(bank) = engine.bank() else { return };
        let tables = bank.tables();
        requests
            .into_iter()
            .filter_map(
                |BlockSoundCue {
                     event,
                     identifier,
                     component_material,
                     cell,
                 }| {
                    let identifier = identifier?;
                    let material = tables
                        .material_of_with_component(&identifier, component_material.as_deref());
                    Some((event, cell, block_request(tables, event, material, cell)?))
                },
            )
            .collect()
    };
    for (event, cell, request) in built {
        if event == "hit"
            || engine.admit_echo(
                EchoOrigin::Client,
                event,
                EchoSubject::Cell(cell),
                BLOCK_ECHO_SECONDS,
            )
        {
            engine.enqueue(request);
        }
    }
}

/// Voices the local player's due eating or drinking step at `eye`; each bite of food is also an
/// `eating` cue.
pub fn drive_consume_audio(
    step: Option<ConsumeStep>,
    world: crate::observations::WorldObservation<'_>,
    eye: bevy::prelude::Vec3,
    mut engine: ResMut<AudioEngine>,
    mut eating: MessageWriter<LocalEatingCue>,
) {
    let Some((step, stream)) = step.zip(world.stream) else {
        return;
    };
    let authority = stream.authority();
    if let Some(cue) = eating_cue(authority, step) {
        eating.write(cue);
    }
    let consumption = authority.item_use_profile(step.network_id).consumption;
    let requests = engine.bank().map_or_else(Vec::new, |bank| {
        consume_requests(bank.tables(), consumption, step.finishes, eye.into())
    });
    for request in requests {
        engine.enqueue(request);
    }
}

/// The step's crumbs, for food only.
fn eating_cue(authority: &WorldAuthority, step: ConsumeStep) -> Option<LocalEatingCue> {
    if !predicts_bites(authority.item_use_profile(step.network_id).consumption) {
        return None;
    }
    Some(LocalEatingCue {
        identifier: authority.item_identifier(step.network_id)?,
        metadata: step.metadata,
    })
}

/// Voices the local player's attack cues at `position`, unless the player is silent.
pub fn drive_attack_cues(
    mut cues: MessageReader<LocalAttackCue>,
    world: crate::observations::WorldObservation<'_>,
    position: bevy::prelude::Vec3,
    mut engine: ResMut<AudioEngine>,
) {
    use actor_animation::AnimatedActor;
    let silent = world.stream.as_ref().is_none_or(|stream| {
        stream
            .authority()
            .actor(stream.local_player_runtime_id())
            .is_some_and(|actor| actor.flag(protocol_ids::ActorFlag::Silent.wire_value()))
    });
    let requests: Vec<SoundRequest> = match engine.bank() {
        Some(bank) if !silent => cues
            .read()
            .filter_map(|cue| attack_request(bank.tables(), cue.event, position.into()))
            .collect(),
        _ => {
            cues.clear();
            return;
        }
    };
    for request in requests {
        engine.enqueue(request);
    }
}

/// Voices every actor's hurt/death status and a fishing hook's bite.
pub fn drive_actor_audio(
    world: crate::observations::WorldObservation<'_>,
    inbox: Option<&mut dyn crate::observations::ParticleAudioObservation>,
    mut engine: ResMut<AudioEngine>,
) {
    let Some(stream) = world.stream.as_ref() else {
        if let Some(inbox) = inbox {
            inbox.take_status_audio();
        }
        return;
    };
    let notices = inbox
        .map(|inbox| inbox.take_status_audio())
        .unwrap_or_default();
    if !engine.has_bank() {
        return;
    }
    for notice in &notices {
        // Native plays the bite locally with no server copy to pair, so it bypasses the echo
        // ledger. The notice carries the hook's identifier, so a hook removed in the same batch
        // still splashes.
        if let Some(request) = engine
            .bank()
            .and_then(|bank| fishing_bite_request(bank.tables(), notice))
        {
            engine.enqueue(request);
            continue;
        }
        let Some(sound) = engine
            .bank()
            .and_then(|bank| status_sound(bank.tables(), stream.authority(), notice))
        else {
            continue;
        };
        if engine.admit_echo(
            EchoOrigin::Client,
            sound.event,
            sound.subject,
            ACTOR_ECHO_SECONDS,
        ) {
            engine.enqueue(sound.request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_food_overridden_to_drink_emits_no_crumbs() {
        use assets::item_use::ItemConsumption;
        use chunk_pipeline::WorldStream;

        for server_override in [false, true] {
            let mut stream = WorldStream::new(protocol::WorldBootstrap {
                dimension: 0,
                local_player_runtime_id: 1,
                local_player_unique_id: 1,
                player_position: [0.0; 3],
                world_spawn_position: [0; 3],
                air_network_id: protocol_ids::SEQUENTIAL_AIR_NETWORK_ID,
                block_network_ids_are_hashes: false,
            });
            let identifier: Arc<str> = "minecraft:bread".into();
            let network_id = 15000;
            assert!(stream.seed_item_registry(protocol::ItemRegistryEvent {
                entries: Arc::from([protocol::ItemRegistryEntry {
                    identifier: Arc::clone(&identifier),
                    network_id,
                    component_based: true,
                    version: protocol::ItemRegistryVersion::DataDriven,
                    component_digest: [0; 32],
                    components: Some(Arc::new(protocol::ItemComponents {
                        use_duration_ticks: Some(32),
                        use_animation: server_override.then(|| "drink".into()),
                        ..Default::default()
                    })),
                    negotiated_max_stack_size: None,
                    canonical_empty_component_data: false,
                    item_tags: Arc::from([]),
                }]),
            }));
            let step = ConsumeStep {
                network_id,
                metadata: 0,
                finishes: false,
            };
            let consumption =
                |stream: &WorldStream| stream.authority().item_use_profile(network_id).consumption;
            if !server_override {
                assert_eq!(consumption(&stream), ItemConsumption::Eat);
                assert!(eating_cue(stream.authority(), step).is_some());
                stream.set_item_use_overlays(Arc::new(std::collections::BTreeMap::from([(
                    identifier.as_ref().into(),
                    assets::equipment::CompiledItemUseOverlay {
                        identifier: identifier.as_ref().into(),
                        consumption: Some(ItemConsumption::Drink),
                        ..Default::default()
                    },
                )])));
            }
            assert_eq!(consumption(&stream), ItemConsumption::Drink);
            assert!(eating_cue(stream.authority(), step).is_none());
        }
    }
}
