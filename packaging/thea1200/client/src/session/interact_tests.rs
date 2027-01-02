//! Looks at blocks the way the crosshair does.

use super::*;
use crate::session::test_world::TestWorld;
use player_state::PlayerState;
use std::time::Instant;

const EYE: [f32; 3] = [8.5, 5.0, 8.5];
const BELOW: [i32; 3] = [8, 2, 8];

/// How high the frame around the block below the eye reaches, or `None` without a frame.
fn outline_height(block: &str) -> Option<f64> {
    let mut world = TestWorld::new(EYE);
    world.set_block(BELOW, block);
    let items = PlayerItems::new(PlayerState::new(1), Instant::now());
    let aim = Aim {
        origin: EYE,
        direction: [0.0, -1.0, 0.0],
        position: EYE,
        input_mode: PlayerInputMode::Mouse,
    };
    let authority = world.stream.authority();
    let AimTarget::Block(hit) = aim.resolve(authority, &world.registries, &items) else {
        panic!("{block} is not in the crosshair");
    };
    assert_eq!(hit.block_pos, BELOW);
    let outline = aim.outline(authority, &world.registries, &items, &hit)?;
    Some(outline.max.y - f64::from(BELOW[1]))
}

#[test]
fn a_frame_has_the_shape_of_its_block() {
    for (block, height) in [
        ("minecraft:stone", 1.0),
        ("minecraft:bed", 0.5625),
        ("minecraft:chest", 0.95),
        ("minecraft:white_carpet", 0.0625),
    ] {
        let drawn = outline_height(block).expect("the frame of a solid block");
        assert!((drawn - height).abs() < 0.001, "{block}: {drawn}");
    }
}
