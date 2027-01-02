//! Piston heads at rest, drawn from the palette until the server reports their motion.

use block_entity_presentation::describe::{Template, piston_arm};
use render_model::{BlockEntityKind, PistonArmModel};

use super::{BlockEntityRuntime, PhysicsCollisionRegistries, block_info};

/// The actor data id of a piston head.
const ACTOR_ID: &str = "PistonArm";

/// A retracted head for a piston block, drawn from the palette until actor data arrives.
pub(super) fn resting(
    runtime: &mut BlockEntityRuntime,
    collisions: &PhysicsCollisionRegistries,
    mode: assets::NetworkIdMode,
    runtime_id: u32,
) -> Option<BlockEntityKind> {
    let info = block_info(runtime, collisions, mode, runtime_id)?;
    if info.backing?.entity.renderer != assets::facts::BlockEntityRenderer::PistonArm {
        return None;
    }
    let Template::PistonArm { facing, sticky, .. } = piston_arm(&info.name, &info.state, None)?
    else {
        return None;
    };
    Some(BlockEntityKind::PistonArm(PistonArmModel {
        facing,
        sticky,
        progress: 0.0,
    }))
}

/// Whether `block` of `chunk` holds the actor data that drives its piston head.
pub(super) fn has_actor(chunk: &world::Chunk, dimension: i32, [x, y, z]: [i32; 3]) -> bool {
    chunk
        .block_entity(world::BlockEntityKey::new(dimension, x, y, z))
        .is_some_and(|nbt| nbt.id() == Some(ACTOR_ID))
}
