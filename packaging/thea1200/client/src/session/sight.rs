//! Which land lies open before the player. What goes on in caves below the ground and behind walls
//! would otherwise cost the GPU as much time and memory as the land in view.

use chunk_pipeline::{CaveVisibilityRebuild, CaveVisibilityScratch, CaveVisibleSet, WorldStream};
use glam::Vec3;
use world::{SUB_CHUNK_SIDE, SubChunkKey};

/// Finds the sub-chunks that a straight line from the eye can reach through air.
pub struct Sight {
    open: CaveVisibleSet,
    /// Room for the next result.
    next: CaveVisibleSet,
    scratch: CaveVisibilityScratch,
    rebuild: CaveVisibilityRebuild,
    /// Where the eye was for `open`, and which state the land was in.
    found: Option<(SubChunkKey, u64)>,
}

impl Default for Sight {
    fn default() -> Self {
        let mut scratch = CaveVisibilityScratch::default();
        scratch.set_outward_only(true);
        Self {
            open: CaveVisibleSet::default(),
            next: CaveVisibleSet::default(),
            scratch,
            // The few columns around the player take less time than a thread takes to wake up.
            rebuild: CaveVisibilityRebuild::synchronous(),
            found: None,
        }
    }
}

impl Sight {
    /// Returns what lies open before an eye at `eye`.
    pub fn before(&mut self, stream: &WorldStream, eye: Vec3) -> &CaveVisibleSet {
        let [x, y, z] = eye
            .to_array()
            .map(|at| (at.floor() as i32).div_euclid(SUB_CHUNK_SIDE as i32));
        let eye = SubChunkKey::new(stream.current_dimension(), x, y, z);
        let found = Some((eye, stream.connectivity_generation()));
        if self.found != found || !self.scratch.is_exact() {
            let Self {
                open,
                next,
                scratch,
                rebuild,
                ..
            } = self;
            if stream.update_cave_visible_sub_chunks(eye, rebuild, scratch, open, next) {
                std::mem::swap(open, next);
            }
            self.found = found;
        }
        &self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offline::offline_assets;
    use crate::session::test_world::{TestWorld, column_of};
    use std::sync::Arc;
    use test_time::eventually;

    /// The heights of the sub-chunks above ground, of the ground and of a cave below it.
    const ABOVE: i32 = 0;
    const GROUND: i32 = -1;
    const CAVE: i32 = -3;
    const EYE: Vec3 = Vec3::new(8.0, 8.0, 8.0);

    fn key(x: i32, y: i32, z: i32) -> SubChunkKey {
        SubChunkKey::new(0, x, y, z)
    }

    /// Lets the world work until `done`.
    fn work(world: &mut TestWorld, mut done: impl FnMut(&WorldStream) -> bool) {
        let stream = &mut world.stream;
        eventually("the land to be searched through", || {
            stream.poll(world.eye, 64);
            while stream.pop_mesh_change().is_some() {}
            done(stream)
        });
    }

    /// Land that reaches two columns away from the eye, with closed ground.
    fn land() -> TestWorld {
        let looks = Arc::new(offline_assets().unwrap());
        let mut world = TestWorld::with_assets(EYE.to_array(), looks);
        for x in -2..=2 {
            for z in -2..=2 {
                let column = column_of(&world.stream, [x, z], &[GROUND]);
                world.receive(column);
            }
        }
        work(&mut world, |stream| {
            let mut ground = (-2..=2).flat_map(|x| (-2..=2).map(move |z| key(x, GROUND, z)));
            ground.all(|key| stream.has_sub_chunk_connectivity(key))
        });
        world
    }

    #[test]
    fn caves_below_closed_ground_are_out_of_sight() {
        let world = land();
        let mut sight = Sight::default();
        let open = sight.before(&world.stream, EYE);
        for (x, z) in [(0, 0), (2, 1), (-2, -2)] {
            assert!(open.contains(&key(x, ABOVE, z)));
            assert!(open.contains(&key(x, GROUND, z)));
            assert!(!open.contains(&key(x, CAVE, z)), "{x} {z}");
        }
        // The same place from inside the cave.
        let open = sight.before(&world.stream, EYE - Vec3::Y * 48.0);
        assert!(open.contains(&key(2, CAVE, 1)));
        assert!(!open.contains(&key(2, ABOVE, 1)));
    }

    #[test]
    fn a_new_hole_in_the_ground_shows_what_lies_behind_it() {
        let mut world = land();
        let mut sight = Sight::default();
        assert!(!sight.before(&world.stream, EYE).contains(&key(1, CAVE, 0)));
        let hole = column_of(&world.stream, [1, 0], &[]);
        world.receive(hole);
        work(&mut world, |stream| {
            sight.before(stream, EYE).contains(&key(1, CAVE, 0))
        });
        let open = sight.before(&world.stream, EYE);
        assert!(
            open.contains(&key(2, CAVE, 0)),
            "a slanting line leads there"
        );
        assert!(!open.contains(&key(-1, CAVE, 0)), "no line leads back");
    }
}
