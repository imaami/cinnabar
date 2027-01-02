//! Starts the particles of actor statuses, such as hearts and a fishing float's trail, and the
//! crumbs of food.

use chunk_pipeline::WorldStream;
use client_world::ActorStatusNotice;
use particles::{
    Fluid, ParticleSystem, ParticleView, ParticleWorld, burst_requests, eating_item_request,
    fish_tease_cell, fish_tease_request, fish_trail_requests, fishing_bite_requests,
    native_request, tiles::item_tile, totem_activation_request,
};
use protocol::ActorStatusKind;

use crate::route::Routing;

#[cfg(test)]
mod baby_age_tests;
#[cfg(test)]
mod bite_tests;
#[cfg(test)]
mod fishing_tests;
#[cfg(test)]
pub(crate) mod totem_tests;

/// Height fraction of an actor's box where head-level effects originate.
pub(crate) const HEAD_HEIGHT_FRACTION: f32 = 0.9;
/// Height fraction of an actor's box where body-centred effects originate.
const BODY_HEIGHT_FRACTION: f32 = 0.5;

fn burst(system: &mut ParticleSystem, effect: &str, origin: [f32; 3], pieces: u64, seed: u64) {
    for request in burst_requests(effect, origin, pieces, seed) {
        system.spawn(&request);
    }
}

/// Spawns what an actor's status asks for.
pub fn route_notice(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    notice: &ActorStatusNotice,
) {
    let height = notice.height.unwrap_or(1.0);
    let mut head = notice.position;
    head[1] += height * HEAD_HEIGHT_FRACTION;
    let seed = notice.runtime_id;
    // Piece counts follow the vanilla effects but need independent measurement.
    match notice.kind {
        ActorStatusKind::TamingSucceeded | ActorStatusKind::LoveHearts => {
            burst(
                system,
                assets::facts::ParticleEffect::HeartParticle.identifier(),
                head,
                7,
                seed,
            );
        }
        ActorStatusKind::TamingFailed => {
            burst(
                system,
                assets::facts::ParticleEffect::BasicSmokeParticle.identifier(),
                head,
                7,
                seed,
            );
        }
        ActorStatusKind::VillagerAngry => {
            burst(
                system,
                assets::facts::ParticleEffect::VillagerAngry.identifier(),
                head,
                3,
                seed,
            );
        }
        ActorStatusKind::VillagerHappy => {
            burst(
                system,
                assets::facts::ParticleEffect::VillagerHappy.identifier(),
                head,
                5,
                seed,
            );
        }
        ActorStatusKind::WitchHatMagic => {
            burst(
                system,
                assets::facts::ParticleEffect::WitchspellEmitter.identifier(),
                head,
                1,
                seed,
            );
        }
        // Provisional: pmmp's protocol definition describes event 60 as green particles like
        // bone meal on crops, so this reuses that effect; the native origin and count are unmeasured.
        ActorStatusKind::BabyAge => {
            let mut body = notice.position;
            body[1] += height * BODY_HEIGHT_FRACTION;
            system.spawn(&native_request(
                assets::facts::ParticleEffect::CropGrowthEmitter,
                body,
                None,
            ));
        }
        ActorStatusKind::TotemActivate => {
            if notice.runtime_id == routing.stream.authority().local_player_runtime_id()
                && let Some(actor) = routing.stream.authority().actor(notice.runtime_id)
            {
                system.spawn(&totem_activation_request(
                    actor.runtime_id,
                    actor.position,
                    actor.native_position(),
                ));
            }
        }
        ActorStatusKind::Feed => {
            let consumption = routing
                .stream
                .authority()
                .item_use_profile(notice.data >> 16)
                .consumption;
            if feed_scatters_crumbs(
                consumption,
                notice.runtime_id == routing.stream.local_player_runtime_id(),
            ) && let Some(identifier) = routing
                .stream
                .authority()
                .item_identifier(notice.data >> 16)
                && let Some(icons) = routing.icons
                && let Some(tile) = item_tile(icons, &identifier, (notice.data & 0xffff) as u32)
            {
                system.spawn(&eating_item_request(notice.eating_position, tile));
            }
        }
        ActorStatusKind::FishHookPosition
        | ActorStatusKind::FishHookBite
        | ActorStatusKind::FishHookTease => route_fishing(system, routing, notice),
        _ => {}
    }
}

/// Draws a fishing hook's effects for one of its events; other actors draw nothing for them.
fn route_fishing(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    notice: &ActorStatusNotice,
) {
    let Some(hook) = &notice.fishing else {
        return;
    };
    match notice.kind {
        ActorStatusKind::FishHookBite => {
            for request in fishing_bite_requests(notice.position, hook.bottom, hook.width) {
                system.spawn(&request);
            }
        }
        ActorStatusKind::FishHookPosition => {
            // The synced angle and offset change every event, so each event rolls afresh.
            let seed = notice.runtime_id
                ^ u64::from(hook.fish_angle.to_bits())
                ^ (u64::from(hook.fish_offset[0].to_bits()) << 32);
            for request in fish_trail_requests(
                notice.position,
                hook.bottom,
                hook.fish_offset,
                hook.fish_angle,
                seed,
            ) {
                system.spawn(&request);
            }
        }
        ActorStatusKind::FishHookTease => {
            if let Some(cell) = fish_tease_cell(notice.position, hook.bottom, hook.fish_offset)
                && routing.world.fluid(cell) == Fluid::Water
            {
                system.spawn(&fish_tease_request(cell));
            }
        }
        _ => {}
    }
}

/// Whether a `Feed` notice scatters crumbs of its item. Every fed item scatters, including animal
/// food players cannot eat, except drinks and the local player's own food, whose bites already
/// scatter from its predicted eating cues.
fn feed_scatters_crumbs(consumption: assets::item_use::ItemConsumption, local: bool) -> bool {
    let drink = actor_animation::consumables::consume_animation(consumption)
        == Some(actor_animation::consumables::ConsumeAnimation::Drink);
    !drink && !(local && sound_routing::predicts_bites(consumption))
}

/// How far ahead of and below the first-person camera the local player's crumbs scatter, so
/// they show around the raised food as they do in vanilla's first person. Provisional: no
/// version-matched witness of the native first-person spawn point is recorded yet.
const FIRST_PERSON_BITE_AHEAD: f32 = 0.45;
const FIRST_PERSON_BITE_BELOW: f32 = 0.15;

/// Scatters crumbs of the local player's food for one bite.
pub fn spawn_local_bite(
    system: &mut ParticleSystem,
    routing: &Routing<'_, '_>,
    view: &ParticleView,
    first_person: bool,
    identifier: &str,
    metadata: u32,
) {
    let Some(tile) = routing
        .icons
        .and_then(|icons| item_tile(icons, identifier, metadata))
    else {
        return;
    };
    if let Some(position) = local_bite_position(routing.stream, view, first_person) {
        system.spawn(&eating_item_request(position, tile));
    }
}

/// In view of the camera when it resolves to first person, else the local player's mouth as
/// other players see it; `None` without a local actor in third person.
fn local_bite_position(
    stream: &WorldStream,
    view: &ParticleView,
    first_person: bool,
) -> Option<[f32; 3]> {
    if first_person {
        return Some(std::array::from_fn(|axis| {
            view.position[axis] as f32 + view.forward[axis] * FIRST_PERSON_BITE_AHEAD
                - view.up[axis] * FIRST_PERSON_BITE_BELOW
        }));
    }
    let actor = stream.authority().actor(stream.local_player_runtime_id())?;
    Some(actor.eating_position())
}
