//! The block entities of a column that draw something.

use std::sync::Arc;

use assets::BlockEntityRouteKind;
use world::{BlockEntityKey, BlockEntityNbt, Chunk};

use crate::describe::Template;

/// One routed block entity and the template its NBT and block describe.
pub struct ColumnEntity {
    pub key: BlockEntityKey,
    pub nbt: Arc<BlockEntityNbt>,
    pub runtime_id: u32,
    pub template: Option<Template>,
}

/// `chunk`'s block entities that route to a model or text overlay, or are an overlay host's
/// cell overlays, and sit on a loaded block.
/// An entity whose NBT and block are unchanged keeps its template from `previous`;
/// `describe` builds the rest from `(id, runtime id, NBT, block position)`.
pub fn routed_entities(
    chunk: &Chunk,
    mut previous: Vec<ColumnEntity>,
    mut describe: impl FnMut(&str, u32, &BlockEntityNbt, [i32; 3]) -> Option<Template>,
) -> Vec<ColumnEntity> {
    let sub_chunks = chunk.shared_sub_chunks();
    let mut entities = Vec::new();
    for (key, nbt) in chunk.shared_block_entities().iter() {
        let Some(id) = nbt.id() else {
            continue;
        };
        if nbt.cell_overlays().is_none()
            && !matches!(
                assets::block_entity_route(id),
                Some(BlockEntityRouteKind::Model | BlockEntityRouteKind::TextOverlay)
            )
        {
            continue;
        }
        let [x, y, z] = key.position();
        let Some(runtime_id) = sub_chunks.get(&key.sub_chunk().y).and_then(|sub_chunk| {
            sub_chunk.runtime_id(0, (x & 15) as u8, (y & 15) as u8, (z & 15) as u8)
        }) else {
            continue;
        };
        let unchanged = previous
            .binary_search_by(|entity| entity.key.cmp(key))
            .ok()
            .filter(|&index| {
                Arc::ptr_eq(&previous[index].nbt, nbt) && previous[index].runtime_id == runtime_id
            });
        let template = match unchanged {
            Some(index) => previous[index].template.take(),
            None => describe(id, runtime_id, nbt, [x, y, z]),
        };
        entities.push(ColumnEntity {
            key: *key,
            nbt: Arc::clone(nbt),
            runtime_id,
            template,
        });
    }
    entities
}
