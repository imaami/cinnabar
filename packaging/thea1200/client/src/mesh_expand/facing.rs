//! Which way quads face. The GPU leaves out those that show their back, but only after it has
//! worked on their corners and kept them in memory.

use crate::gles::terrain::{CubeVertex, TerrainVertex};
use glam::Vec3;

/// Positions are whole numbers of this fraction of a block.
pub const UNITS_PER_BLOCK: i32 = 256;

/// Quads whose fronts look along the same axis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Facing {
    axis: usize,
    /// Whether the fronts look toward larger coordinates.
    ahead: bool,
    /// The hindmost of the planes that the quads lie in, in the units of their sub-chunk.
    plane: i32,
}

impl Facing {
    /// Returns where a quad looks whose `corners` go around its front counterclockwise. One that
    /// lies askew has no facing.
    pub fn of(corners: [[i32; 3]; 4]) -> Option<Self> {
        let [first, second, third, fourth] = corners;
        let axis = (0..3).find(|&axis| corners.iter().all(|at| at[axis] == first[axis]))?;
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        // Twice the area of a triangle as seen from in front of it, and negative from behind.
        let area = |to: [i32; 3], then: [i32; 3]| {
            (to[u] - first[u]) * (then[v] - first[v]) - (to[v] - first[v]) * (then[u] - first[u])
        };
        let areas = [area(second, third), area(third, fourth)];
        let ahead = areas.iter().any(|area| *area > 0);
        let back = areas.iter().any(|area| *area < 0);
        (ahead != back).then_some(Self {
            axis,
            ahead,
            plane: first[axis],
        })
    }

    /// Whether an eye there, in blocks of the sub-chunk, is in front of any of the quads.
    pub fn seen_from(self, eye: Vec3) -> bool {
        let (eye, plane) = (eye[self.axis] * UNITS_PER_BLOCK as f32, self.plane as f32);
        if self.ahead { eye > plane } else { eye < plane }
    }

    /// Takes in the quads of `other`, which look the same way.
    pub fn join(&mut self, other: Self) {
        self.plane = if self.ahead {
            self.plane.min(other.plane)
        } else {
            self.plane.max(other.plane)
        };
    }

    /// The place of these quads in a sub-chunk. An eye above the ground usually sees the top, one
    /// side along x and one along z. This order makes neighbors of those in three of four cases.
    pub fn order(facing: Option<Self>) -> u8 {
        match facing.map(|facing| (facing.axis, facing.ahead)) {
            Some((0, false)) => 0,
            Some((2, false)) => 1,
            Some((1, true)) => 2,
            None => 3,
            Some((0, true)) => 4,
            Some((2, true)) => 5,
            Some(_) => 6,
        }
    }
}

/// A corner of a quad.
pub trait Corner: Copy {
    /// Where it is in its sub-chunk.
    fn place(&self) -> [i32; 3];
}

impl Corner for CubeVertex {
    fn place(&self) -> [i32; 3] {
        self.position.map(|at| i32::from(at) * UNITS_PER_BLOCK)
    }
}

impl Corner for TerrainVertex {
    fn place(&self) -> [i32; 3] {
        self.position.map(i32::from)
    }
}
