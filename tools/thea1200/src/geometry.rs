//! CPU expansion for a vertex buffer on devices without shader storage buffers.

use bytemuck::{Pod, Zeroable};
use meshing::{Face, PackedQuad};

// Leave 0xffff free for implementations with fixed-index primitive restart.
pub const BATCH: usize = u16::MAX as usize / 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Vertex {
    pub position: [i16; 3],
    pub uv: [u8; 2],
    pub color: [u8; 4],
}

/// Expand a solid opaque quad in section-local coordinates. The caller supplies
/// a nearby section origin relative to the view and a resolved diagnostic tint.
pub fn expand(quad: PackedQuad, section: [i16; 3], tint: [u8; 4]) -> [Vertex; 4] {
    use Face::*;
    // normal axis, width axis, height axis, positive face, reversed winding
    let (n, u, v, positive, reverse) = match quad.face() {
        NegativeX => (0, 2, 1, false, false),
        PositiveX => (0, 2, 1, true, true),
        NegativeY => (1, 0, 2, false, false),
        PositiveY => (1, 0, 2, true, true),
        NegativeZ => (2, 0, 1, false, true),
        PositiveZ => (2, 0, 1, true, false),
    };
    let origin = quad.origin();
    let mut base: [i16; 3] = std::array::from_fn(|i| section[i] + i16::from(origin[i]));
    base[n] += i16::from(positive);
    let (w, h) = (quad.width(), quad.height());
    let mut corners = [[0, 0], [w, 0], [w, h], [0, h]];
    if reverse {
        corners.swap(1, 3);
    }
    corners.map(|uv| {
        let mut position = base;
        position[u] += i16::from(uv[0]);
        position[v] += i16::from(uv[1]);
        Vertex {
            position,
            uv,
            color: tint,
        }
    })
}

/// The same 16-bit index buffer serves each batch, including a partial tail.
pub fn indices(count: usize) -> Vec<u16> {
    (0..count.min(BATCH))
        .flat_map(|i| {
            let b = (4 * i) as u16;
            [b, b + 1, b + 2, b, b + 2, b + 3]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn all_faces_preserve_extent_and_outward_winding() {
        let normals = [
            Vec3::NEG_X,
            Vec3::X,
            Vec3::NEG_Y,
            Vec3::Y,
            Vec3::NEG_Z,
            Vec3::Z,
        ];
        for (face, normal) in Face::ALL.into_iter().zip(normals) {
            let q = PackedQuad::new([0, 0, 0], face, 16, 3, 5);
            let section = [-16, 0, 32];
            let v = expand(q, section, [31; 4]);
            let [a, b, c, d] = v.map(|p| Vec3::from_array(p.position.map(f32::from)));
            assert_eq!(a, Vec3::new(-16., 0., 32.) + normal.max(Vec3::ZERO));
            assert_eq!((b - a).cross(c - a), normal * 48.);
            assert_eq!((c - a).cross(d - a), normal * 48.);
            assert_eq!(v[2].uv, [16, 3]);
            assert_eq!(v[2].color, [31; 4]);
        }
    }

    #[test]
    fn batch_boundaries_do_not_wrap_or_reference_restart() {
        assert!(indices(0).is_empty());
        assert_eq!(indices(1), [0, 1, 2, 0, 2, 3]);
        let idx = indices(BATCH + 1);
        assert_eq!(idx.len(), BATCH * 6);
        assert_eq!(idx.into_iter().max(), Some((4 * BATCH - 1) as u16));
        assert_eq!(size_of::<Vertex>(), 12);
    }
}
