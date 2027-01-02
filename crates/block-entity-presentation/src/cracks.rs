//! Projects committed crack progress onto model surfaces.

use assets::facts::{BlockEntityFacts, BlockEntityRenderer};
use chunk_pipeline::WorldStream;
use client_world::ActiveBlockCrack;
use gameplay::movement::PhysicsCollisionRegistries;
use render_model::{CrackInstance, CrackShape, CrackShapeCache, bed_crack_shape};
use world::{ChunkStore, SUB_CHUNK_SIDE, SubChunkKey};

/// The block layers stored at a crack position.
pub type CrackLayers = [Option<u32>; world::MAX_STORAGE_COUNT];

/// The cracks of `entries` on the surfaces of the blocks they cover.
pub fn cracks_on_blocks(
    entries: &[ActiveBlockCrack],
    stream: &WorldStream,
    collisions: &PhysicsCollisionRegistries,
    shapes: &mut CrackShapeCache,
) -> Vec<CrackInstance> {
    let assets = stream.runtime_assets();
    let store = stream.collision_store();
    let mode = stream.network_id_mode();
    let dimension = stream.current_dimension();
    let entries = with_second_parts(entries, |entry| {
        second_part(collisions, store, mode, dimension, entry)
    });
    crack_instances(&entries, |entry| {
        let runtime_id = entry.layers.iter().flatten().next().copied();
        let template = runtime_id.and_then(|id| {
            assets.model_template_at(mode, id, entry.position, |position| {
                layers_at(store, dimension, position)?[0]
            })
        });
        let shape = shapes.shape(assets, mode, runtime_id, entry.position, template);
        // A bed has no terrain faces, so only its own mattress-height box fits it.
        match (shape, runtime_id) {
            (CrackShape::Cube, Some(id)) if is_bed(collisions, mode, id) => bed_crack_shape(),
            (shape, _) => shape,
        }
    })
}

/// The block layers at `position`, if its sub-chunk is loaded.
pub fn layers_at(store: &ChunkStore, dimension: i32, position: [i32; 3]) -> Option<CrackLayers> {
    let side = SUB_CHUNK_SIDE as i32;
    let [x, y, z] = position.map(|value| value.div_euclid(side));
    let sub_chunk = store.sub_chunk(SubChunkKey::new(dimension, x, y, z))?;
    let [x, y, z] = position.map(|value| value.rem_euclid(side) as u8);
    Some(std::array::from_fn(|layer| {
        sub_chunk.runtime_id(layer, x, y, z)
    }))
}

/// Whether `runtime_id` is a bed block, which a bed block entity draws.
fn is_bed(
    collisions: &PhysicsCollisionRegistries,
    mode: assets::NetworkIdMode,
    runtime_id: u32,
) -> bool {
    BlockEntityFacts::pinned()
        .for_registry(runtime_id, mode, collisions.breg_sha256())
        .is_some_and(|backing| backing.entity.renderer == BlockEntityRenderer::Bed)
}

/// The destroy stage (`0..=9`) for progress below completion.
fn stage_for_progress(progress: f32) -> u8 {
    ((progress * 10.0) as u8).min(9)
}

/// Each crack plus the other block of its two-block structure, as vanilla cracks both halves of
/// a door or bed together. `second_part` gives the other block's position and layers; a position
/// that already has its own crack keeps it.
fn with_second_parts(
    entries: &[ActiveBlockCrack],
    mut second_part: impl FnMut(&ActiveBlockCrack) -> Option<([i32; 3], CrackLayers)>,
) -> Vec<ActiveBlockCrack> {
    let mut expanded = entries.to_vec();
    for entry in entries {
        let Some((position, layers)) = second_part(entry) else {
            continue;
        };
        if expanded.iter().all(|other| other.position != position) {
            expanded.push(ActiveBlockCrack {
                position,
                layers,
                ..entry.clone()
            });
        }
    }
    expanded
}

/// The other block of `entry`'s two-block structure and its layers, while that block is still
/// the same kind (a lone door half has no partner to crack).
fn second_part(
    collisions: &PhysicsCollisionRegistries,
    store: &ChunkStore,
    mode: assets::NetworkIdMode,
    dimension: i32,
    entry: &ActiveBlockCrack,
) -> Option<([i32; 3], CrackLayers)> {
    let id = entry.layers[0]?;
    let offset = collisions.second_part_offset(mode, id)?;
    let position: [i32; 3] = std::array::from_fn(|axis| entry.position[axis] + offset[axis]);
    let layers = layers_at(store, dimension, position)?;
    let other = layers[0]?;
    (collisions.block_identifier(mode, other) == collisions.block_identifier(mode, id))
        .then_some((position, layers))
}

/// Draws positive committed progress without maintaining another crack lifecycle.
fn crack_instances(
    entries: &[ActiveBlockCrack],
    mut shape_of: impl FnMut(&ActiveBlockCrack) -> CrackShape,
) -> Vec<CrackInstance> {
    entries
        .iter()
        .filter(|entry| entry.progress > 0.0)
        .map(|entry| CrackInstance {
            block: entry.position,
            stage: stage_for_progress(entry.progress),
            shape: shape_of(entry),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds one committed entry at the requested visible progress.
    fn crack(progress: f32) -> ActiveBlockCrack {
        ActiveBlockCrack {
            position: [1, 2, 3],
            start_sequence: 7,
            server_value: 3_277,
            progress,
            layers: [None; world::MAX_STORAGE_COUNT],
        }
    }

    /// One layer-zero block id, as stored for a crack position.
    fn layers(id: u32) -> CrackLayers {
        std::array::from_fn(|layer| (layer == 0).then_some(id))
    }

    #[test]
    fn the_other_half_of_a_door_cracks_with_the_hit_half() {
        let lower = ActiveBlockCrack {
            layers: layers(7),
            ..crack(0.4)
        };
        let upper = [lower.position[0], lower.position[1] + 1, lower.position[2]];
        let expanded = with_second_parts(std::slice::from_ref(&lower), |entry| {
            (entry.layers[0] == Some(7)).then_some((upper, layers(8)))
        });
        assert_eq!(expanded.len(), 2);
        assert_eq!(expanded[1].position, upper);
        assert_eq!(
            expanded[1].progress, lower.progress,
            "both halves crack together"
        );
        assert_eq!(expanded[1].layers, layers(8));
        let both = with_second_parts(&[lower.clone(), expanded[1].clone()], |entry| {
            Some((
                if entry.position == upper {
                    lower.position
                } else {
                    upper
                },
                entry.layers,
            ))
        });
        assert_eq!(both.len(), 2, "a half with its own crack is not doubled");
    }

    /// Zero and negative progress have no overlay until progression becomes positive.
    #[test]
    fn only_positive_progress_draws_cracks() {
        assert!(crack_instances(&[crack(0.0), crack(-0.5)], |_| CrackShape::Cube).is_empty());
        let instances = crack_instances(&[crack(0.05)], |_| CrackShape::Cube);
        assert_eq!(instances[0].block, [1, 2, 3]);
        assert_eq!(instances[0].stage, 0);
    }

    /// Each tenth of committed progress selects its corresponding atlas stage.
    #[test]
    fn committed_progress_selects_destroy_stage() {
        for (progress, stage) in [(0.05, 0), (0.5, 5), (0.95, 9)] {
            assert_eq!(
                crack_instances(&[crack(progress)], |_| CrackShape::Cube)[0].stage,
                stage
            );
        }
    }
}
