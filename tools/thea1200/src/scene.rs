//! Original stress fixture. No packs, accounts or world files.
use crate::geometry::{Vertex, expand};
use assets::{
    BlockFlags, BlockOverlay, BlockVisual, ContributorRole, LightProperties, Material,
    NetworkIdMode, RuntimeAssets, TextureRef, VisualKind, VisualSupport,
};
use glam::{Mat4, Vec3};
use meshing::{
    BlockClassifier, FullBrightLightSampler, MeshScratch,
    mesh_sub_chunk_in_neighbourhood_with_scratch,
};
use std::collections::BTreeMap;
use world::{MeshNeighbourhood, SUB_CHUNK_SIDE as SIDE, SubChunk};

/// The mesher sees a single opaque material. The GLES pass colors it by elevation.
pub fn palette() -> Result<RuntimeAssets, String> {
    let base = RuntimeAssets::diagnostic();
    let mut cube = BlockVisual::diagnostic(
        BlockFlags::CUBE_GEOMETRY | BlockFlags::OCCLUDES_FULL_FACE,
        ContributorRole::Primary,
    );
    cube.kind = VisualKind::Cube;
    cube.support = VisualSupport::VanillaFallback;
    let overlay = BlockOverlay {
        visuals: vec![cube],
        light_properties: vec![LightProperties::OPAQUE_DARK],
        materials: vec![Material {
            texture: TextureRef::new(1, 0).map_err(|e| e.to_string())?,
            ..Material::unvaried()
        }],
        textures: vec![base.texture_array().clone()],
        ..Default::default()
    };
    base.with_block_overlay(1, &overlay)
        .map_err(|e| e.to_string())
}

/// Produce a synthetic height field in the client's palette-packed x,z,y order.
fn section(x: i16, z: i16) -> SubChunk {
    let mut cells = [0; world::BLOCKS_PER_SUB_CHUNK];
    for (i, column) in cells.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
        let x = f32::from(x) + (i / SIDE) as f32;
        let z = f32::from(z) + (i % SIDE) as f32;
        let wave = (x * 0.19).sin() * (z * 0.17).cos() + 0.6 * ((x + z) * 0.31).sin();
        column[..(7.5 + 4.0 * wave).round() as usize].fill(1);
    }
    SubChunk::from_runtime_ids(&cells)
}

/// Build and discard one section mesh at a time, keeping only the GPU input.
pub fn relief(palette: &RuntimeAssets, radius: i16) -> Vec<Vertex> {
    let mut sections = BTreeMap::new();
    let coord = |i: i16| i * SIDE as i16 - SIDE as i16 / 2;
    for z in -radius..=radius {
        for x in -radius..=radius {
            sections.insert((x, z), section(coord(x), coord(z)));
        }
    }
    let mut scratch = MeshScratch::default();
    let mut out = Vec::with_capacity(sections.len() * SIDE * SIDE * 8);
    for (&(x, z), center) in &sections {
        let offset = [coord(x), 0, coord(z)];
        let mut neighbours =
            MeshNeighbourhood::new(center).with_block_origin(offset.map(i32::from));
        for dz in -1i8..=1 {
            for dx in -1i8..=1 {
                if let Some(other) = sections.get(&(x + i16::from(dx), z + i16::from(dz))) {
                    neighbours.insert([dx, 0, dz], other);
                }
            }
        }
        let mesh = mesh_sub_chunk_in_neighbourhood_with_scratch(
            &BlockClassifier::new(0),
            palette,
            NetworkIdMode::Sequential,
            &neighbours,
            &FullBrightLightSampler,
            Default::default(),
            &mut scratch,
        );
        for &q in &mesh.cube_quads()[..mesh.cube_layout().solid_len() as usize] {
            let light = [180, 123, 80, 255, 104, 201][q.face() as usize];
            out.extend(expand(q, offset, tint(u32::from(q.origin()[1]) + 1, light)));
        }
    }
    out
}

/// The palette encodes elevation, with directional light baked into the VBO.
fn tint(level: u32, light: u16) -> [u8; 4] {
    let rgb: [u16; 3] = match level {
        0..=3 => [25, 82, 124],
        4..=5 => [17, 143, 166],
        6..=8 => [68, 193, 169],
        9..=10 => [238, 199, 110],
        11..=12 => [235, 119, 68],
        _ => [255, 242, 210],
    };
    let [r, g, b] = rgb.map(|c| (c * light / 255) as u8);
    [r, g, b, 255]
}

/// Evaluate the same orbit at each radius so added geometry increases work.
pub fn camera(angle: f32, aspect: f32) -> Mat4 {
    let eye = Vec3::new(44.0 * angle.sin(), 34.0, 44.0 * angle.cos());
    glam::camera::rh::proj::opengl::perspective(0.98, aspect, 0.5, 256.0)
        * glam::camera::rh::view::look_at_mat4(eye, Vec3::Y * 7.0, Vec3::Y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::BATCH;

    #[test]
    fn production_mesher_preserves_top_area_across_batch_boundaries() {
        let palette = palette().expect("diagnostic overlay");
        for (r, batches) in [(2, 1), (3, 2), (5, 4)] {
            let data = relief(&palette, r);
            assert_eq!(data.len().div_ceil(4 * BATCH), batches);
            let edge = (2 * r as usize + 1) * SIDE;
            let mut covered = vec![false; edge * edge];
            let (quads, tail) = data.as_chunks::<4>();
            assert!(tail.is_empty());
            for v in quads {
                let [x, y, z] = v[0].position;
                let [x1, y1, z1] = v[2].position;
                if y != y1 || y == 0 {
                    continue;
                }
                for row in z..z1 {
                    for col in x..x1 {
                        let j = (row + edge as i16 / 2) as usize;
                        let i = (col + edge as i16 / 2) as usize;
                        assert!(j < edge && i < edge);
                        assert!(!std::mem::replace(&mut covered[i + j * edge], true));
                    }
                }
            }
            assert!(covered.iter().all(|&drawn| drawn));
        }
    }
}
