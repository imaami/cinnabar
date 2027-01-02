//! Beacon beams, cached until a block they pass changes.

use std::collections::BTreeMap;

use block_entity_presentation::beacon_beams::{beam, pyramid_is_built};
use client_interaction::movement::PhysicsCollisionRegistries;
use render_model::{BeaconModel, BlockEntityKind};
use world::{BlockEntityKey, SubChunk};

use super::{BlockEntityRuntime, block_info};

/// Only the first section can change below the beacon without affecting the beam.
pub(super) struct CachedBeam {
    pub(super) model: BeaconModel,
    pub(super) above: Vec<Option<u32>>,
}

impl CachedBeam {
    /// Compares just the sampled cells above the beacon in its own section.
    pub(super) fn unchanged_above(&self, key: BlockEntityKey, section: &SubChunk) -> bool {
        let [x, y, z] = key.position().map(|v| (v & 15) as u8);
        self.above
            .iter()
            .enumerate()
            .all(|(offset, &old)| section.runtime_id(0, x, y + 1 + offset as u8, z) == old)
    }
}

/// The beam an admitted beacon draws this frame, or `None` when it is unlit or the dimension has
/// no height range. A server that reports `Levels` decides whether it is lit; otherwise the first
/// pyramid layer does. The beam's sections are built once per column scan in `cache`.
#[allow(clippy::too_many_arguments)]
pub(super) fn kind(
    cache: &mut BTreeMap<BlockEntityKey, CachedBeam>,
    key: BlockEntityKey,
    levels_reported: bool,
    top: Option<i32>,
    runtime: &mut BlockEntityRuntime,
    collisions: &PhysicsCollisionRegistries,
    assets: &assets::RuntimeAssets,
    store: &world::ChunkStore,
    dimension: i32,
    mode: assets::NetworkIdMode,
    position: [i32; 3],
) -> Option<BlockEntityKind> {
    let top = top?;
    if !levels_reported && !pyramid_is_built(store, dimension, mode, position) {
        cache.remove(&key);
        return None;
    }
    let beam = cache.entry(key).or_insert_with(|| {
        model(
            runtime, collisions, assets, store, dimension, mode, position, top,
        )
    });
    Some(BlockEntityKind::Beacon(beam.model.clone()))
}

/// Builds an admitted beacon's sections for caching in its owning column scan.
#[allow(clippy::too_many_arguments)]
fn model(
    runtime: &mut BlockEntityRuntime,
    collisions: &PhysicsCollisionRegistries,
    assets: &assets::RuntimeAssets,
    store: &world::ChunkStore,
    dimension: i32,
    mode: assets::NetworkIdMode,
    position: [i32; 3],
    top: i32,
) -> CachedBeam {
    let mut above = Vec::new();
    let model = beam(store, dimension, position, top, |y, id| {
        if y >> 4 == position[1] >> 4 {
            above.push(id);
        }
        let Some(id) = id else {
            return assets::beacon::BeaconMedium::Clear;
        };
        let tint = runtime.beacon_tints.get(mode, id);
        let info = block_info(runtime, collisions, mode, id);
        assets::beacon::beacon_medium(
            info.as_ref().map_or("", |info| &info.name),
            tint,
            assets.resolve(mode, id).light_properties().filter(),
        )
    });
    CachedBeam { model, above }
}
