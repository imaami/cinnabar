//! Portal surfaces, resting piston heads and bed heads in the default colour follow the primary
//! block palette, including chunks without NBT. Block entities then replace or recolour the heads.

use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

use assets::facts::BlockEntityRenderer;
use render_model::{BedModel, BlockEntityKind, PistonArmModel, bed_color};
use world::{BLOCKS_PER_SUB_CHUNK, BlockEntityKey, ChunkKey, ChunkStore, SUB_CHUNK_SIDE, SubChunk};

use crate::{
    describe::{Template, bed, piston_arm},
    state::BlockInfo,
};

/// The actor data id of a piston head.
const PISTON_ARM_ID: &str = "PistonArm";

/// One block and the model its palette entry draws.
pub type PaletteCell = ([i32; 3], BlockEntityKind);

/// What a block draws before, or without, its block entity: a portal surface, a retracted piston
/// head, or the pillow half of a bed in the default colour. The foot half draws nothing.
pub fn resting(info: &BlockInfo) -> Option<BlockEntityKind> {
    match info.backing?.entity.renderer {
        BlockEntityRenderer::EndPortal => Some(BlockEntityKind::EndPortal),
        BlockEntityRenderer::EndGateway => Some(BlockEntityKind::EndGateway),
        BlockEntityRenderer::PistonArm => {
            let Template::PistonArm { facing, sticky, .. } =
                piston_arm(&info.name, &info.state, None)?
            else {
                return None;
            };
            Some(BlockEntityKind::PistonArm(PistonArmModel {
                facing,
                sticky,
                progress: 0.0,
            }))
        }
        BlockEntityRenderer::Bed => bed(&info.state, None)
            .filter(|model| model.head)
            .map(BlockEntityKind::Bed),
        _ => None,
    }
}

/// Settles the cells of the column `key` against the block entities in `store`, which draw the
/// heads of pistons and of beds that they colour.
pub fn settle(cells: &mut Vec<PaletteCell>, key: ChunkKey, store: &ChunkStore) {
    let entity =
        |[x, y, z]: [i32; 3]| store.block_entity(BlockEntityKey::new(key.dimension, x, y, z));
    settle_beds(cells, |block| entity(block)?.parsed()?.integer("color"));
    cells.retain(|(block, kind)| {
        !matches!(kind, BlockEntityKind::PistonArm(_))
            || entity(*block).is_none_or(|nbt| nbt.id() != Some(PISTON_ARM_ID))
    });
}

/// Settles beds against their block entities, read through `dye_at`. A head whose own entity
/// names a drawable dye is left to the entity path; any other head takes the dye of the foot's
/// entity, else keeps the default.
fn settle_beds(cells: &mut Vec<PaletteCell>, dye_at: impl Fn([i32; 3]) -> Option<i64>) {
    cells.retain_mut(|(block, kind)| {
        let BlockEntityKind::Bed(model) = kind else {
            return true;
        };
        if dye_at(*block).is_some_and(|dye| bed_color(dye).is_some()) {
            return false;
        }
        let offset = model.other_half_offset();
        let partner = std::array::from_fn(|axis| block[axis] + offset[axis]);
        if let Some(color) = dye_at(partner).and_then(bed_color) {
            *model = BedModel { color, ..*model };
        }
        true
    });
}

/// A section's cells, before and after the block entities settled them.
struct SectionScan {
    source: Weak<SubChunk>,
    defaults: Option<Vec<PaletteCell>>,
    cells: Vec<PaletteCell>,
}

/// A column's cells, read again only in the sections that change.
#[derive(Default)]
pub struct PaletteCells {
    sections: BTreeMap<i32, SectionScan>,
    drawn: bool,
}

impl PaletteCells {
    /// Updates only replaced sections and returns the highest changed section, including
    /// removals. `classify` tells what a runtime id draws; `settle` may remove or change cells
    /// that depend on block entities.
    pub fn refresh(
        &mut self,
        key: ChunkKey,
        sections: &BTreeMap<i32, Arc<SubChunk>>,
        mut classify: impl FnMut(u32) -> Option<BlockEntityKind>,
        mut settle: impl FnMut(&mut Vec<PaletteCell>),
    ) -> Option<i32> {
        let mut highest = None;
        self.sections.retain(|&y, _| {
            if sections.contains_key(&y) {
                return true;
            }
            highest = Some(y);
            false
        });
        for (&y, section) in sections {
            if let Some(scan) = self.sections.get_mut(&y)
                && std::ptr::eq(scan.source.as_ptr(), Arc::as_ptr(section))
            {
                if let Some(defaults) = &scan.defaults {
                    scan.cells.clone_from(defaults);
                    settle(&mut scan.cells);
                }
                continue;
            }
            highest = highest.max(Some(y));
            let mut cells = sub_chunk_cells([key.x, y, key.z], section, &mut classify);
            let defaults = cells
                .iter()
                .any(|(_, kind)| {
                    matches!(
                        kind,
                        BlockEntityKind::Bed(_) | BlockEntityKind::PistonArm(_)
                    )
                })
                .then(|| cells.clone());
            if defaults.is_some() {
                settle(&mut cells);
            }
            self.sections.insert(
                y,
                SectionScan {
                    source: Arc::downgrade(section),
                    defaults,
                    cells,
                },
            );
        }
        self.drawn = self
            .sections
            .values()
            .any(|section| !section.cells.is_empty());
        highest
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.drawn
    }

    /// Every cell, without a walk over the sections of an empty column.
    pub fn iter(&self) -> impl Iterator<Item = &PaletteCell> {
        self.drawn
            .then(|| self.sections.values())
            .into_iter()
            .flatten()
            .flat_map(|section| &section.cells)
    }
}

/// The cells of the sub-chunk at `grid`, read from its primary palette.
fn sub_chunk_cells(
    grid: [i32; 3],
    sub_chunk: &SubChunk,
    classify: &mut impl FnMut(u32) -> Option<BlockEntityKind>,
) -> Vec<PaletteCell> {
    let side = SUB_CHUNK_SIDE as i32;
    let [Some(bx), Some(by), Some(bz)] = grid.map(|value| value.checked_mul(side)) else {
        return Vec::new();
    };
    let Some(primary) = sub_chunk.storages().first() else {
        return Vec::new();
    };
    // Ordinary sub-chunks never need a per-block scan. Resolve just their small palette.
    let mut kinds = Vec::new();
    let mut slots = Vec::new();
    for (index, &id) in primary.palette().values().iter().enumerate() {
        if let Some(kind) = classify(id) {
            slots.resize(index + 1, None);
            slots[index] = Some(kinds.len());
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        return Vec::new();
    }
    let mut indices = [0; BLOCKS_PER_SUB_CHUNK];
    primary.palette_indices(&mut indices);
    let mut cells = Vec::new();
    for (linear, &index) in indices.iter().enumerate() {
        if let Some(&Some(slot)) = slots.get(index as usize) {
            let x = linear / (SUB_CHUNK_SIDE * SUB_CHUNK_SIDE);
            let z = linear / SUB_CHUNK_SIDE % SUB_CHUNK_SIDE;
            let y = linear % SUB_CHUNK_SIDE;
            cells.push((
                [bx + x as i32, by + y as i32, bz + z as i32],
                kinds[slot].clone(),
            ));
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BlockState;
    use assets::facts::BlockEntityFacts;
    use world::{BlockEntityNbt, RawBlockIds, SubChunkKey};

    const ORDINARY: u32 = 1;
    const SPECIAL: u32 = 7;
    /// The sub-chunk every section test reads, and the block of it that is special.
    const SECTION: SubChunkKey = SubChunkKey::new(0, -1, 1, -1);
    const BLOCK: [i32; 3] = [-14, 19, -12];

    /// A sub-chunk of ordinary blocks that are special at `position`, and throughout its second
    /// layer if `beneath` says so.
    fn sub_chunk(position: Option<[i32; 3]>, beneath: bool) -> SubChunk {
        let mut bytes = vec![8, if beneath { 2 } else { 1 }, 3];
        let mut words = [0_u32; BLOCKS_PER_SUB_CHUNK / u32::BITS as usize];
        if let Some([x, y, z]) = position.map(|block| block.map(|axis| axis as usize & 15)) {
            let linear = (x * SUB_CHUNK_SIDE + z) * SUB_CHUNK_SIDE + y;
            words[linear / u32::BITS as usize] |= 1 << (linear % u32::BITS as usize);
        }
        bytes.extend(words.into_iter().flat_map(u32::to_le_bytes));
        // Both stay in the palette, whether or not a block uses them.
        bytes.extend([4, (ORDINARY * 2) as u8, (SPECIAL * 2) as u8]);
        if beneath {
            bytes.extend([1, (SPECIAL * 2) as u8]);
        }
        SubChunk::decode(&bytes, &RawBlockIds { air: 0 })
    }

    fn head(direction: u8) -> PaletteCell {
        (
            [4, 64, 4],
            BlockEntityKind::Bed(BedModel {
                color: "red",
                head: true,
                direction,
            }),
        )
    }

    /// Regression: a bed block with no block entity was never drawn.
    #[test]
    fn a_bed_without_a_block_entity_keeps_the_default_colour() {
        let mut cells = vec![head(0)];
        settle_beds(&mut cells, |_| None);
        assert_eq!(cells, [head(0)]);
    }

    #[test]
    fn a_bed_whose_entity_names_a_dye_is_drawn_by_the_entity() {
        let mut cells = vec![head(0)];
        settle_beds(&mut cells, |block| (block == [4, 64, 4]).then_some(11));
        assert!(cells.is_empty());
    }

    #[test]
    fn a_bed_takes_the_colour_of_its_foot_entity_and_ignores_unknown_dyes() {
        // Direction 0 points the head south, so the foot lies at -z.
        let mut cells = vec![head(0)];
        settle_beds(&mut cells, |block| (block == [4, 64, 3]).then_some(11));
        let BlockEntityKind::Bed(model) = &cells[0].1 else {
            panic!("bed expected");
        };
        assert_eq!(model.color, "blue");
        let mut cells = vec![head(0)];
        settle_beds(&mut cells, |block| (block == [4, 64, 4]).then_some(99));
        assert_eq!(cells, [head(0)]);
    }

    #[test]
    fn only_blocks_of_the_first_layer_draw_cells() {
        let cells = |sub_chunk| {
            let mut cells = PaletteCells::default();
            let highest = cells.refresh(
                SECTION.chunk(),
                &BTreeMap::from([(SECTION.y, Arc::new(sub_chunk))]),
                |id| (id == SPECIAL).then_some(BlockEntityKind::EndPortal),
                |_| panic!("no portal depends on a block entity"),
            );
            assert_eq!(highest, Some(SECTION.y));
            assert_eq!(cells.is_empty(), cells.iter().next().is_none());
            cells.iter().cloned().collect::<Vec<_>>()
        };
        assert_eq!(
            cells(sub_chunk(Some(BLOCK), false)),
            [(BLOCK, BlockEntityKind::EndPortal)]
        );
        for beneath in [false, true] {
            assert_eq!(cells(sub_chunk(None, beneath)), []);
        }
    }

    /// The block of a bed or piston stays the same when the server sends or removes its entity.
    #[test]
    fn a_new_block_entity_settles_the_cells_of_unchanged_blocks() {
        let mut store = ChunkStore::new();
        store
            .commit_sub_chunk(SECTION, sub_chunk(Some(BLOCK), false))
            .unwrap();
        let arm = BlockEntityKind::PistonArm(PistonArmModel {
            facing: 1,
            sticky: false,
            progress: 0.0,
        });
        let mut cells = PaletteCells::default();
        let mut refresh = |store: &ChunkStore| {
            let key = SECTION.chunk();
            let highest = cells.refresh(
                key,
                &store.chunk(key).unwrap().shared_sub_chunks(),
                |id| (id == SPECIAL).then(|| arm.clone()),
                |cells| settle(cells, key, store),
            );
            (highest, cells.iter().cloned().collect::<Vec<_>>())
        };
        let resting = vec![(BLOCK, arm.clone())];
        assert_eq!(refresh(&store), (Some(SECTION.y), resting.clone()));
        let [x, y, z] = BLOCK;
        let entity = |id: &str| {
            let mut nbt = vec![10, 0, 8, 2, b'i', b'd', id.len() as u8];
            nbt.extend(id.bytes().chain([0]));
            BlockEntityNbt::decode_prefix(&nbt).unwrap().0
        };
        for (id, drawn) in [("Chest", resting.clone()), (PISTON_ARM_ID, Vec::new())] {
            store
                .commit_block_entity_update(BlockEntityKey::new(0, x, y, z), entity(id))
                .unwrap();
            assert_eq!(refresh(&store), (None, drawn), "{id}");
        }
    }

    /// Every state of a block rests the same way, except for the two halves of a bed.
    #[test]
    fn portals_piston_heads_and_pillows_need_no_block_entity() {
        let records = assets::read_registry_for_protocol(
            assets::pinned_block_registry_bytes(),
            assets::active_content_registry_protocol(),
        )
        .unwrap();
        let drawn = |name: &str| {
            let states = records.iter().filter(|record| record.name.as_ref() == name);
            let kinds: Vec<_> = states
                .map(|record| {
                    resting(&BlockInfo {
                        name: record.name.as_ref().into(),
                        state: BlockState::parse(&record.canonical_state),
                        backing: BlockEntityFacts::pinned().get(record.sequential_id),
                    })
                })
                .collect();
            assert!(!kinds.is_empty(), "{name}");
            kinds
        };
        for (name, kind) in [
            ("minecraft:end_portal", Some(BlockEntityKind::EndPortal)),
            ("minecraft:end_gateway", Some(BlockEntityKind::EndGateway)),
            ("minecraft:chest", None),
            ("minecraft:stone", None),
        ] {
            assert!(drawn(name).iter().all(|drawn| *drawn == kind), "{name}");
        }
        for (name, sticks) in [
            ("minecraft:piston", false),
            ("minecraft:sticky_piston", true),
        ] {
            let heads = drawn(name).into_iter().flatten().collect::<Vec<_>>();
            assert_eq!(heads.len(), assets::block_shapes::PISTON_DIRECTIONS.len());
            assert!(heads.iter().all(|head| matches!(
                head,
                BlockEntityKind::PistonArm(arm) if arm.sticky == sticks && arm.progress == 0.0
            )));
        }
        let beds = drawn("minecraft:bed");
        let pillows = beds.iter().flatten().count();
        assert_eq!(pillows * 2, beds.len(), "one half of each bed draws it");
    }
}
