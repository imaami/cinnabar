use chunk_pipeline::WorldStream;
use client_world::BlockEntityKind;

use crate::observations::CollisionLookup;

pub(super) fn block_entity_light_position(
    stream: &WorldStream,
    collisions: Option<&dyn CollisionLookup>,
    kind: &BlockEntityKind,
    center: [f32; 3],
) -> [f32; 3] {
    let (Some(collisions), BlockEntityKind::Falling { block_runtime_id }) = (collisions, kind)
    else {
        return center;
    };
    let mode = stream.network_id_mode();
    let id = stream.resolve_block_network_id(u32::from_ne_bytes(block_runtime_id.to_ne_bytes()));
    let Some(falling_type) = collisions.block_identifier(mode, id) else {
        return center;
    };
    let world = sim::PaletteWorld::new(
        stream.collision_store(),
        collisions.registry(mode),
        stream.current_dimension(),
        Default::default(),
    );
    render_model::dropped_item::falling_light_position(center, falling_type, |cell| {
        let id = world.primary_runtime_id(cell).ok()?;
        collisions.block_identifier(mode, id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tnt_light_keeps_its_center_without_falling_type_queries() {
        struct UnusedCollisionLookup;
        impl CollisionLookup for UnusedCollisionLookup {
            fn registry(&self, _: assets::NetworkIdMode) -> &sim::CollisionRegistry {
                panic!("TNT does not use a falling-type terrain probe")
            }
            fn bed_rotation_degrees(&self, _: assets::NetworkIdMode, _: u32) -> Option<f32> {
                panic!("TNT does not query a bed heading")
            }
            fn block_identifier(&self, _: assets::NetworkIdMode, _: u32) -> Option<&str> {
                panic!("TNT does not query a falling block type")
            }
        }
        let stream = WorldStream::new(protocol::WorldBootstrap {
            local_player_unique_id: 1,
            local_player_runtime_id: 1,
            dimension: 0,
            player_position: [0.0; 3],
            world_spawn_position: [0; 3],
            air_network_id: protocol_ids::SEQUENTIAL_AIR_NETWORK_ID,
            block_network_ids_are_hashes: false,
        });
        let kind = BlockEntityKind::PrimedTnt {
            visual: assets::ItemVisualRoute::BlockItem(assets::BlockVisualId(5)),
        };
        let center = [1.5, 8.25, 2.5];
        assert_eq!(
            block_entity_light_position(&stream, Some(&UnusedCollisionLookup), &kind, center),
            center
        );
    }
}
