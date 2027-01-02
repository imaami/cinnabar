//! Where a block entity reads the world's light.

use render_model::{BedModel, BlockEntityKind, BlockEntityLight};

/// The light `kind` draws with at `block`. `sample` reads the block and sky light around a
/// world position.
pub fn light(
    kind: &BlockEntityKind,
    block: [i32; 3],
    mut sample: impl FnMut([f32; 3]) -> (u8, u8),
) -> BlockEntityLight {
    let (block, sky) = match kind {
        // Portal surfaces are drawn unlit.
        BlockEntityKind::EndPortal | BlockEntityKind::EndGateway => return 1.0.into(),
        BlockEntityKind::Bed(model) => brightest_half(*model, block, sample),
        BlockEntityKind::PistonArm(model) => sample(model.plate_center(block)),
        _ => sample(center(block)),
    };
    // Every other world block entity samples the shared environment lightmap, so
    // night vision, brightness, darkness and colored light reach it like terrain.
    BlockEntityLight::Actor { block, sky }
}

fn center(block: [i32; 3]) -> [f32; 3] {
    block.map(|axis| axis as f32 + 0.5)
}

/// The brightest block and sky light of the bed's two halves.
fn brightest_half(
    model: BedModel,
    block: [i32; 3],
    mut sample: impl FnMut([f32; 3]) -> (u8, u8),
) -> (u8, u8) {
    let center = center(block);
    let offset = model.other_half_offset();
    let other = std::array::from_fn(|axis| center[axis] + offset[axis] as f32);
    let (block, sky) = sample(center);
    let (other_block, other_sky) = sample(other);
    (block.max(other_block), sky.max(other_sky))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_and_other_world_block_entities_use_the_environment_lightmap() {
        let chest = BlockEntityKind::Chest(render_model::ChestModel {
            variant: render_model::ChestVariant::Normal,
            facing: render_model::Facing::South,
            pair: render_model::ChestPair::Single,
            lid: 0.0,
        });
        let shulker = BlockEntityKind::Shulker(render_model::ShulkerModel {
            color: "undyed",
            facing: 1,
            open: 0.0,
        });
        let sign = BlockEntityKind::Sign(render_model::SignModel {
            mount: render_model::SignMount::Standing {
                rotation_degrees: 0.0,
            },
            front: None,
            back: None,
        });
        let bell = BlockEntityKind::Bell(render_model::BellModel {
            attachment: render_model::BellAttachment::Standing,
            ring_direction: 0,
            seconds_since_ring: f32::MAX,
        });
        let conduit = BlockEntityKind::Conduit(render_model::ConduitModel {
            active: false,
            hunting: false,
            viewer_yaw_degrees: 0.0,
        });
        for kind in [chest, shulker, sign, bell, conduit] {
            for (block, sky) in [(0, 0), (0, 15), (12, 4), (15, 15)] {
                assert_eq!(
                    light(&kind, [0; 3], |_| (block, sky)),
                    BlockEntityLight::Actor { block, sky },
                    "{kind:?}"
                );
            }
        }
    }

    #[test]
    fn placed_player_skulls_keep_native_light_coordinates_for_the_environment_shader() {
        let kind = BlockEntityKind::Skull(render_model::SkullModel {
            kind: render_model::SkullKind::Player,
            mount: render_model::SkullMount::Floor {
                rotation_degrees: 0.0,
            },
        });
        for (block, sky) in [(0, 0), (0, 15), (12, 0)] {
            assert_eq!(
                light(&kind, [0; 3], |_| (block, sky)),
                BlockEntityLight::Actor { block, sky }
            );
        }
    }

    #[test]
    fn portal_surfaces_stay_unlit() {
        for kind in [BlockEntityKind::EndPortal, BlockEntityKind::EndGateway] {
            assert_eq!(light(&kind, [0; 3], |_| (0, 15)), 1.0.into());
        }
    }

    #[test]
    fn bed_lighting_keeps_the_brightest_block_and_sky_channel_from_both_halves() {
        for (direction, offset) in [
            (0, [0.0, 0.0, -1.0]),
            (1, [1.0, 0.0, 0.0]),
            (2, [0.0, 0.0, 1.0]),
            (3, [-1.0, 0.0, 0.0]),
        ] {
            let head = [10.5, 64.5, -9.5];
            let foot = std::array::from_fn(|axis| head[axis] + offset[axis]);
            let mut sampled = Vec::new();
            let result = light(
                &BlockEntityKind::Bed(BedModel {
                    color: "red",
                    head: true,
                    direction,
                }),
                [10, 64, -10],
                |position| {
                    sampled.push(position);
                    if position == head { (2, 15) } else { (12, 4) }
                },
            );
            assert_eq!(sampled, [head, foot]);
            assert_eq!(result, BlockEntityLight::Actor { block: 12, sky: 15 });
        }
    }
}
