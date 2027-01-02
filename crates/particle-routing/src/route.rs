//! Starts the particles that server events and the player's own digging ask for.

use assets::{NetworkIdMode, RuntimeIconCatalog};
use chunk_pipeline::WorldStream;
use client_world::{ActorParticleOrigin, CommittedParticleEvent};
use particles::{
    ITEM_ICON_PARTICLES, LevelParticle, ParticleSystem, SpawnRequest, block_break_request,
    block_crack_request, classify_level_event, critical_hit_request, dragon_egg_teleport_requests,
    face_toward, item_icon_request, native_request, parse_molang_variables, terrain_request,
    tiles::item_tile,
};
use protocol::{ParticleEvent, SpawnParticleEffectEvent};
use sound_routing::{EchoLedger, EchoOrigin, EchoSubject};

use crate::{
    notices::HEAD_HEIGHT_FRACTION,
    tiles::{BlockTile, block_tile},
    world::StreamParticleWorld,
};

#[cfg(test)]
mod bound_tests;
#[cfg(test)]
mod break_tests;
#[cfg(test)]
mod crack_tests;
#[cfg(test)]
mod snowball_tests;

const MAX_CRACKING_BLOCKS: usize = 8;
const IDENTITY_BASIS: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
/// The effect that scatters pieces of a block.
pub const BLOCK_BREAK_EFFECT: &str = assets::facts::ParticleEffect::BlockDestruct.identifier();
/// Item pieces per icon-crack event.
const ITEM_ICON_PIECES: f32 = ITEM_ICON_PARTICLES as f32;

fn floor_cell(position: [f32; 3]) -> [i32; 3] {
    position.map(|c| c.floor() as i32)
}

/// Routes either a wire spawn or a client-generated spawn from a completed actor tick.
fn route_spawn(
    system: &mut ParticleSystem,
    stream: &WorldStream,
    event: &SpawnParticleEffectEvent,
    origin: Option<ActorParticleOrigin>,
) {
    let mut position = event.position;
    let mut bound = None;
    if let Some(unique_id) = event.actor_unique_id {
        // The position is relative to the attached actor, which the emitter then follows.
        let Some(actor) = stream.authority().actor_by_unique_id(unique_id) else {
            return;
        };
        bound = Some((actor.runtime_id, event.position));
        for (component, base) in position.iter_mut().zip(actor.position) {
            *component += base;
        }
    }
    let variables = event
        .molang_variables
        .as_deref()
        .map(parse_molang_variables)
        .unwrap_or_default();
    let request = SpawnRequest {
        effect: event.effect.to_string(),
        position,
        position_remainder: origin.map_or([0.0; 3], |origin| origin.position_remainder),
        variables,
        bound,
        ..SpawnRequest::default()
    };
    if let Some(origin) = origin {
        system.spawn_actor_tick(
            &request,
            origin.actor.runtime_id,
            origin.actor.spawn_revision,
        );
    } else {
        system.spawn(&request);
    }
}

/// Everything a trigger needs to resolve blocks and items.
pub struct Routing<'a, 'w> {
    pub world: &'a StreamParticleWorld<'w>,
    pub stream: &'a WorldStream,
    pub mode: NetworkIdMode,
    /// Without them nothing scatters pieces of an item.
    pub icons: Option<&'a RuntimeIconCatalog>,
}

/// Spawns what a committed event asks for. `break_echoes` knows the blocks whose pieces the
/// player's own digging has already scattered.
pub fn route_event(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    break_echoes: &mut EchoLedger,
    committed: &CommittedParticleEvent,
    now: f64,
) {
    match &committed.event {
        ParticleEvent::Level(level) => {
            route_level_event(
                system,
                routing,
                break_echoes,
                level,
                now,
                committed.sequence,
            );
        }
        ParticleEvent::Spawn(spawn) => {
            route_spawn(system, routing.stream, spawn, committed.actor_origin);
        }
        ParticleEvent::ActorCritical {
            actor_runtime_id,
            magic,
            particle_count,
        } => route_critical(
            system,
            routing.stream,
            *actor_runtime_id,
            *magic,
            *particle_count,
        ),
    }
}

/// Emits destruction particles using an already-resolved block tile.
fn spawn_block_break(system: &mut ParticleSystem, block: [i32; 3], found: BlockTile) {
    system.spawn_terrain(&block_break_request(
        BLOCK_BREAK_EFFECT,
        block,
        found.tile,
        found.tint,
    ));
}

/// Records a break echo only after its texture has been resolved for rendering.
///
/// A local break can be predicted before the server's `LevelEventPacket` arrives. If its
/// texture is unavailable, the local particle spawn is skipped and the packet must remain
/// eligible to provide the authoritative effect.
pub fn route_block_break(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    echoes: &mut EchoLedger,
    origin: EchoOrigin,
    runtime_id: i32,
    block: [i32; 3],
    now: f64,
) {
    let found = block_tile(
        system,
        routing.stream,
        routing.mode,
        runtime_id as u32,
        block,
    );
    if !admit_break_echo(echoes, origin, block, now, found.is_some()) {
        return;
    }
    spawn_block_break(
        system,
        block,
        found.expect("renderable break echo has a resolved block tile"),
    );
}

/// Pairs only destruction effects that have a renderable texture with their server echo.
fn admit_break_echo(
    echoes: &mut EchoLedger,
    origin: EchoOrigin,
    block: [i32; 3],
    now: f64,
    renderable: bool,
) -> bool {
    renderable
        && echoes.admit(
            origin,
            "break",
            EchoSubject::Cell(block),
            sound_routing::BLOCK_ECHO_SECONDS,
            now,
        )
}

/// Emits a local mining crack using the block currently in the world.
fn spawn_crack(system: &mut ParticleSystem, routing: &Routing<'_, '_>, block: [i32; 3], face: u8) {
    let Some(runtime_id) = routing.world.block_runtime_id(block) else {
        return;
    };
    spawn_block_crack(system, routing, block, runtime_id, face);
}

/// Emits a crack for the supplied block identity, even if the world cell has since changed.
fn spawn_block_crack(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    block: [i32; 3],
    runtime_id: u32,
    face: u8,
) {
    if let Some(found) = block_tile(system, routing.stream, routing.mode, runtime_id, block) {
        system.spawn_terrain(&block_crack_request(
            BLOCK_BREAK_EFFECT,
            block,
            face,
            found.tile,
            found.tint,
        ));
    }
}

fn spawn_item_icon(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    identifier: &str,
    aux: i32,
    position: [f32; 3],
    count: f32,
) {
    let Some(icons) = routing.icons else {
        return;
    };
    if let Some(tile) = item_tile(icons, identifier, aux.max(0) as u32) {
        system.spawn(&item_icon_request(position, tile, count));
    }
}

fn spawn_item_icon_by_id(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    network_id: i32,
    aux: i32,
    position: [f32; 3],
) {
    if let Some(identifier) = routing.stream.authority().item_identifier(network_id) {
        spawn_item_icon(
            system,
            routing,
            &identifier,
            aux,
            position,
            ITEM_ICON_PIECES,
        );
    }
}

fn route_level_event(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    break_echoes: &mut EchoLedger,
    event: &protocol::LevelParticleEvent,
    now: f64,
    sequence: u64,
) {
    let protocol::LevelParticleEvent {
        event_id,
        position,
        data,
    } = *event;
    match classify_level_event(event_id, data) {
        Some(LevelParticle::DragonEggTeleport { displacement }) => {
            for request in dragon_egg_teleport_requests(position, displacement, sequence) {
                system.spawn(&request);
            }
        }
        Some(LevelParticle::Named {
            effect,
            spell_color,
        }) => {
            system.spawn(&native_request(effect, position, spell_color));
        }
        Some(LevelParticle::Note { color }) => {
            let mut request =
                native_request(assets::facts::ParticleEffect::NoteParticle, position, None);
            request.variables = vec![
                ("note_color.r".into(), color[0]),
                ("note_color.g".into(), color[1]),
                ("note_color.b".into(), color[2]),
            ];
            system.spawn(&request);
        }
        Some(LevelParticle::BlockBreak { runtime_id }) => {
            route_block_break(
                system,
                routing,
                break_echoes,
                EchoOrigin::Packet,
                runtime_id,
                floor_cell(position),
                now,
            );
        }
        Some(LevelParticle::Terrain { runtime_id }) => {
            let block = floor_cell(position);
            if let Some(found) = block_tile(
                system,
                routing.stream,
                routing.mode,
                runtime_id as u32,
                block,
            ) {
                system.spawn(&terrain_request(
                    BLOCK_BREAK_EFFECT,
                    block,
                    found.tile,
                    found.tint,
                ));
            }
        }
        Some(LevelParticle::BlockCrack { runtime_id, face }) => {
            spawn_block_crack(
                system,
                routing,
                floor_cell(position),
                runtime_id as u32,
                face,
            );
        }
        Some(LevelParticle::ItemIcon { network_id, aux }) => {
            spawn_item_icon_by_id(system, routing, network_id, aux, position);
        }
        Some(LevelParticle::FixedItemIcon { identifier, count }) => {
            spawn_item_icon(system, routing, identifier, 0, position, count as f32);
        }
        None => {}
    }
}

/// Hit pieces on the local player's target and on the nearest server-reported cracks.
pub fn spawn_mining_cracks(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    local_target: Option<([i32; 3], u8)>,
    camera: [f32; 3],
) {
    if let Some((block, face)) = local_target {
        spawn_crack(system, routing, block, face);
    }
    let snapshot = routing.stream.block_crack_snapshot();
    let mut blocks: Vec<[i32; 3]> = snapshot
        .entries
        .iter()
        .map(|crack| crack.position)
        .filter(|block| local_target.is_none_or(|(local, _)| local != *block))
        .collect();
    let distance = |block: &[i32; 3]| -> f32 {
        (0..3)
            .map(|i| (block[i] as f32 + 0.5 - camera[i]).powi(2))
            .sum()
    };
    blocks.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    for block in blocks.into_iter().take(MAX_CRACKING_BLOCKS) {
        spawn_crack(system, routing, block, face_toward(block, camera));
    }
}

/// Moves actor-bound emitters with their actors; an emitter whose actor vanished stops.
pub fn follow_bound_emitters(system: &mut ParticleSystem, stream: &WorldStream) {
    system.update_bound_emitters(|runtime_id| {
        let actor = stream.authority().actor(runtime_id)?;
        Some((actor.position, IDENTITY_BASIS))
    });
}

fn route_critical(
    system: &mut ParticleSystem,
    stream: &WorldStream,
    runtime_id: u64,
    magic: bool,
    particle_count: f32,
) {
    let Some(actor) = stream.authority().actor(runtime_id) else {
        return;
    };
    let height = actor
        .bounding_box()
        .map_or(1.8, |(min, max)| max[1] - min[1]);
    let mut position = actor.position;
    position[1] += height * HEAD_HEIGHT_FRACTION;
    system.spawn(&critical_hit_request(magic, position, particle_count));
}
