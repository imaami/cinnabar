//! Submission of the cells the block palette draws: portal surfaces, piston heads and beds.

use bevy::prelude::Vec3;
use block_entity_presentation::cells::PaletteCell;
use render_model::{BlockEntityKind, BlockEntitySubmission};

/// Submits the nearby cells `admit` accepts, with world lighting for beds and piston heads, up to
/// the submission limit.
pub(super) fn submit<'a>(
    submissions: &mut Vec<BlockEntitySubmission>,
    cells: impl IntoIterator<Item = &'a PaletteCell>,
    eye: Vec3,
    mut admit: impl FnMut(&BlockEntityKind, [i32; 3]) -> bool,
    mut sample: impl FnMut([f32; 3]) -> (u8, u8),
) {
    for (block, kind) in cells {
        if submissions.len() >= super::MAX_SUBMISSIONS {
            return;
        }
        let center = Vec3::from_array(block.map(|value| value as f32 + 0.5));
        if center.distance_squared(eye) <= super::SCAN_RADIUS_BLOCKS * super::SCAN_RADIUS_BLOCKS
            && admit(kind, *block)
        {
            submissions.push(BlockEntitySubmission {
                block: *block,
                light: super::light(kind, *block, &mut sample),
                kind: kind.clone(),
            });
        }
    }
}

#[cfg(test)]
#[path = "portals_tests.rs"]
mod tests;
