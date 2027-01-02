//! Beacon beams: whether a beacon is lit, and what the blocks above it make of its light.

use assets::{NetworkIdMode, beacon::BeaconMedium, block_presentation_state};
use render_model::BeaconModel;
use world::{ChunkStore, SubChunk, SubChunkKey};

/// The sub-chunk around a world position, or `None` while it is not loaded.
fn section_at(store: &ChunkStore, dimension: i32, [x, y, z]: [i32; 3]) -> Option<&SubChunk> {
    store.sub_chunk_ref(SubChunkKey::new(dimension, x >> 4, y >> 4, z >> 4))
}

/// The runtime id that `section` stores at a world position inside it.
fn runtime_id_in(section: &SubChunk, position: [i32; 3]) -> Option<u32> {
    let [x, y, z] = position.map(|axis| (axis & 15) as u8);
    section.runtime_id(0, x, y, z)
}

/// Whether a complete first layer of base blocks sits under a beacon. Servers that never report
/// the beacon's `Levels` leave the client to decide from the loaded blocks. A beam needs only a
/// level of one, so higher layers, which may reach into unloaded columns, are not read; an
/// unloaded first-layer cell keeps the beam off until it can be read.
#[must_use]
pub fn pyramid_is_built(
    store: &ChunkStore,
    dimension: i32,
    mode: NetworkIdMode,
    [x, y, z]: [i32; 3],
) -> bool {
    let states = block_presentation_state::pinned_block_presentation_states();
    (-1..=1).all(|dx| {
        (-1..=1).all(|dz| {
            let base = [x + dx, y - 1, z + dz];
            section_at(store, dimension, base)
                .and_then(|section| runtime_id_in(section, base))
                .is_some_and(|id| states.get(mode, id).beacon_base)
        })
    })
}

/// The beam of a lit beacon at `position` in a world whose blocks end below `top`. `medium` gets
/// the height and runtime id of each block above the beacon, or no id where none is loaded, and
/// tells what the block makes of the beam.
#[must_use]
pub fn beam(
    store: &ChunkStore,
    dimension: i32,
    [x, beacon_y, z]: [i32; 3],
    top: i32,
    mut medium: impl FnMut(i32, Option<u32>) -> BeaconMedium,
) -> BeaconModel {
    let mut section_y = None;
    let mut section = None;
    let sections = assets::beacon::beacon_sections(beacon_y + 1, top, |y| {
        let position = [x, y, z];
        if section_y != Some(y >> 4) {
            section_y = Some(y >> 4);
            section = section_at(store, dimension, position);
        }
        medium(
            y,
            section.and_then(|section| runtime_id_in(section, position)),
        )
    });
    BeaconModel {
        sections: sections.into(),
    }
}
