use block_entity_presentation::describe::bed;
use render_model::{BedModel, BlockEntityKind, bed_color};
use world::{BlockEntityKey, ChunkStore};

use super::{BlockEntityRuntime, PhysicsCollisionRegistries, block_info, portals::PortalCell};

/// The pillow half of a bed block in the default colour, drawn from the palette until a block
/// entity colours it. The foot half draws nothing.
pub(super) fn resting(
    runtime: &mut BlockEntityRuntime,
    collisions: &PhysicsCollisionRegistries,
    mode: assets::NetworkIdMode,
    runtime_id: u32,
) -> Option<BlockEntityKind> {
    let info = block_info(runtime, collisions, mode, runtime_id)?;
    if info.backing?.entity.renderer != assets::facts::BlockEntityRenderer::Bed {
        return None;
    }
    bed(&info.state, None)
        .filter(|model| model.head)
        .map(BlockEntityKind::Bed)
}

/// The dye a bed block entity names at `block`, if there is one.
pub(super) fn entity_dye(store: &ChunkStore, dimension: i32, [x, y, z]: [i32; 3]) -> Option<i64> {
    store
        .block_entity(BlockEntityKey::new(dimension, x, y, z))?
        .parsed()?
        .integer("color")
}

/// Settles palette-drawn beds against their block entities, read through `dye_at`. A head whose
/// own entity names a drawable dye is left to the entity path; any other head takes the dye of
/// the foot's entity, else keeps the default.
pub(super) fn settle(cells: &mut Vec<PortalCell>, dye_at: impl Fn([i32; 3]) -> Option<i64>) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn head(direction: u8) -> PortalCell {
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
        settle(&mut cells, |_| None);
        assert_eq!(cells, [head(0)]);
    }

    #[test]
    fn a_bed_whose_entity_names_a_dye_is_drawn_by_the_entity() {
        let mut cells = vec![head(0)];
        settle(&mut cells, |block| (block == [4, 64, 4]).then_some(11));
        assert!(cells.is_empty());
    }

    #[test]
    fn a_bed_takes_the_colour_of_its_foot_entity_and_ignores_unknown_dyes() {
        // Direction 0 points the head south, so the foot lies at -z.
        let mut cells = vec![head(0)];
        settle(&mut cells, |block| (block == [4, 64, 3]).then_some(11));
        let BlockEntityKind::Bed(model) = &cells[0].1 else {
            panic!("bed expected");
        };
        assert_eq!(model.color, "blue");
        let mut cells = vec![head(0)];
        settle(&mut cells, |block| (block == [4, 64, 4]).then_some(99));
        assert_eq!(cells, [head(0)]);
    }
}
