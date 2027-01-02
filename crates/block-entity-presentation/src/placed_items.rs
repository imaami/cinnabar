//! Items and plants that blocks show on themselves, each at its fixed pose.

use std::sync::Arc;

use assets::{ItemVisualRoute, NetworkIdMode, facts};
use chunk_pipeline::WorldStream;
use gameplay::movement::PhysicsCollisionRegistries;
use glam::{Mat4, Vec3};
use render_model::{
    ItemFrameModel, StaticItemPlacement, block_matrix, dropped_item_transform,
    item_frame_block_transform, item_frame_item_transform, matrix_rows,
};

use crate::describe::{HeldItem, PlantBlock};

/// Item offsets over the grill, in block-center pixels; provisional.
const CAMPFIRE_SLOTS: [[f32; 2]; 4] = [[-4.0, -4.0], [4.0, -4.0], [4.0, 4.0], [-4.0, 4.0]];
const CAMPFIRE_ITEM_HEIGHT: f32 = 7.5;
const CAMPFIRE_ITEM_SCALE: f32 = 0.375;

/// The item in the frame at `block`. A filled map has none, because its picture covers the frame.
pub fn framed(
    item: &HeldItem,
    block: [i32; 3],
    frame: &ItemFrameModel,
    rotation_degrees: f32,
    stream: &WorldStream,
) -> Option<StaticItemPlacement> {
    (item.identifier.as_ref() != facts::FILLED_MAP_IDENTIFIER).then(|| StaticItemPlacement {
        world_from_block: Some(item_frame_block_transform(
            block,
            frame.outward,
            rotation_degrees,
        )),
        ..held(
            item,
            item_frame_item_transform(block, frame.outward, rotation_degrees),
            frame.glow.then_some((15, 15)),
            Some(stream),
        )
    })
}

/// The plant in the flower pot at `block`, or `None` for a plant that `registries` don't know.
pub fn potted(
    plant: &PlantBlock,
    block: [i32; 3],
    registries: &PhysicsCollisionRegistries,
) -> Option<StaticItemPlacement> {
    let id = registries.block_state_runtime_id(
        NetworkIdMode::Sequential,
        facts::BlockStateIdentity::Named(&plant.identifier),
        &plant.states,
    )?;
    Some(StaticItemPlacement {
        shield_pattern: None,
        trim: None,
        allow_block_models: false,
        identifier: Arc::clone(&plant.identifier),
        metadata: 0,
        potted_block: Some(id),
        carried_block: None,
        world_from_item: dropped_item_transform(block.map(|axis| axis as f32 + 0.5), 0.0, 1.0),
        world_from_block: None,
        light: None,
    })
}

/// The food on the campfire at `block`, flat on the grill with the sprites facing up.
pub fn cooking(
    items: &[Option<HeldItem>; 4],
    block: [i32; 3],
    yaw_degrees: f32,
) -> impl Iterator<Item = StaticItemPlacement> {
    let base = block_matrix(block, [0.5, 0.0, 0.5], yaw_degrees);
    items
        .iter()
        .zip(CAMPFIRE_SLOTS)
        .filter_map(move |(item, [x, z])| {
            let pose = base
                * Mat4::from_translation(Vec3::new(x, CAMPFIRE_ITEM_HEIGHT, z))
                * Mat4::from_scale(Vec3::splat(CAMPFIRE_ITEM_SCALE * 16.0))
                * Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2);
            Some(held(item.as_ref()?, matrix_rows(pose), None, None))
        })
}

/// The item overlays at `block`: each item flat on its face as an inventory slot shows it, at
/// full brightness. An item on a face past east is left out.
pub fn overlaid<'a>(
    items: &'a [(u8, world::OverlayItem)],
    block: [i32; 3],
    stream: &'a WorldStream,
) -> impl Iterator<Item = StaticItemPlacement> + 'a {
    items.iter().filter_map(move |(face, item)| {
        let stack = HeldItem {
            shield_pattern: None,
            trim: None,
            identifier: Arc::clone(&item.name),
            metadata: u32::from(item.damage.max(0).unsigned_abs()),
        };
        let mut placement = held(&stack, [[0.0; 4]; 3], Some((15, 15)), Some(stream));
        placement.world_from_item = render_model::overlay_item_transform(
            block,
            *face,
            item.size,
            item.x,
            item.y,
            placement.carried_block.is_some(),
        )?;
        Some(placement)
    })
}

/// `item` at a fixed pose. Only a holder that passes its stream may show blocks as models.
fn held(
    item: &HeldItem,
    world_from_item: [[f32; 4]; 3],
    light: Option<(u8, u8)>,
    block_models: Option<&WorldStream>,
) -> StaticItemPlacement {
    StaticItemPlacement {
        identifier: Arc::clone(&item.identifier),
        metadata: item.metadata,
        shield_pattern: item.shield_pattern.clone(),
        trim: item.trim.clone(),
        potted_block: None,
        allow_block_models: block_models.is_some(),
        carried_block: block_models.and_then(|stream| {
            match stream
                .authority()
                .named_item_visual(&item.identifier, item.metadata)
            {
                ItemVisualRoute::BlockItem(visual) => Some(visual),
                _ => None,
            }
        }),
        world_from_item,
        world_from_block: None,
        light,
    }
}
