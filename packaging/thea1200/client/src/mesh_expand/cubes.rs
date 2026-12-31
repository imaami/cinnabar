//! CPU expansion of packed greedy cube quads matching `crates/render/src/chunk.wesl`.

use super::shading::{
    material_pass, material_texture, pack_light_shade, sample_biome_tint, vertex_flags,
};
use super::{SpanBuilder, pack_pos};
use crate::gles::terrain::TerrainVertex;
use crate::gles::textures::TextureAtlasPlan;
use assets::{
    MATERIAL_FLAG_ISOTROPIC, ResolvedBiomeTints, RuntimeAssets, material_position_random,
    positional_material_id,
};
use glam::Vec3;
use meshing::{ChunkMesh, Face, PackedBiomeRecord, PackedQuadLighting};

/// Expands all cube quads in `mesh` into vertex-buffer quads grouped by pass and texture shard.
pub(super) fn expand_cubes(
    chunk_origin: [i32; 3],
    mesh: &ChunkMesh,
    assets: &RuntimeAssets,
    atlas: &TextureAtlasPlan,
    biome: &PackedBiomeRecord,
    tints: &ResolvedBiomeTints,
    out: &mut SpanBuilder,
) {
    let quads = mesh.cube_quads();
    let lighting = mesh.cube_lighting();
    let materials = assets.materials();
    for (index, quad) in quads.iter().enumerate() {
        let origin = quad.origin();
        let face = quad.face();
        let width = f32::from(quad.width());
        let height = f32::from(quad.height());
        let world_pos = [
            chunk_origin[0].wrapping_add(i32::from(origin[0])),
            chunk_origin[1].wrapping_add(i32::from(origin[1])),
            chunk_origin[2].wrapping_add(i32::from(origin[2])),
        ];
        let material_id = positional_material_id(materials, quad.material_id(), world_pos);
        let material = assets.material(material_id);
        let tex_ref = material_texture(assets, material);
        let resolved = atlas.resolve(assets, tex_ref);
        let pass = material_pass(material.flags, false, false);
        let vflags = vertex_flags(material.flags, resolved.source_grid);
        let uv_flags = material_uv_flags(material.flags, world_pos);
        let tint = sample_biome_tint(
            material.flags,
            [
                i32::from(origin[0]),
                i32::from(origin[1]),
                i32::from(origin[2]),
            ],
            biome,
            tints,
        );
        let light_samples = lighting
            .get(index)
            .copied()
            .unwrap_or_else(PackedQuadLighting::default)
            .samples();
        let normal = face_normal(face);
        let origin_f = Vec3::new(
            f32::from(origin[0]),
            f32::from(origin[1]),
            f32::from(origin[2]),
        );

        let vertices = std::array::from_fn(|corner| {
            let local = quad_corner(face, corner as u32, origin_f, width, height);
            let corner_pos = quad_position(face, local - origin_f);
            let uv = greedy_uv(face, corner_pos, width, height, uv_flags);
            TerrainVertex {
                position: [pack_pos(local.x), pack_pos(local.y), pack_pos(local.z)],
                layer: resolved.local_layer,
                uv,
                tint,
                light_shade: pack_light_shade(light_samples[corner], normal, material, vflags),
            }
        });
        out.push_quad(pass, resolved.shard, vertices);
    }
}

fn face_normal(face: Face) -> Vec3 {
    match face {
        Face::NegativeX => Vec3::NEG_X,
        Face::PositiveX => Vec3::X,
        Face::NegativeY => Vec3::NEG_Y,
        Face::PositiveY => Vec3::Y,
        Face::NegativeZ => Vec3::NEG_Z,
        Face::PositiveZ => Vec3::Z,
    }
}

fn quad_corner(face: Face, corner: u32, origin: Vec3, width: f32, height: f32) -> Vec3 {
    let f = face as u32;
    let reversed = f == 1 || f == 3 || f == 4;
    let u = if corner == 2 || corner == if reversed { 3 } else { 1 } {
        width
    } else {
        0.0
    };
    let v = if corner == 2 || corner == if reversed { 1 } else { 3 } {
        height
    } else {
        0.0
    };
    let plane = (f & 1) as f32;
    match f / 2 {
        0 => origin + Vec3::new(plane, v, u),
        1 => origin + Vec3::new(u, plane, v),
        _ => origin + Vec3::new(u, v, plane),
    }
}

fn quad_position(face: Face, offset: Vec3) -> [f32; 2] {
    match (face as u32) / 2 {
        0 => [offset.z, offset.y],
        1 => [offset.x, offset.z],
        _ => [offset.x, offset.y],
    }
}

fn material_uv_flags(flags: u32, position: [i32; 3]) -> u32 {
    if (flags & MATERIAL_FLAG_ISOTROPIC) == 0 || (flags & 3) != 0 {
        return flags;
    }
    let native_code = (material_position_random(position) >> 24) & 3;
    let packed = if native_code >= 2 {
        native_code ^ 1
    } else {
        native_code
    };
    flags | packed
}

fn greedy_uv(face: Face, position: [f32; 2], width: f32, height: f32, flags: u32) -> [f32; 2] {
    let mut uv = match face {
        Face::PositiveX | Face::NegativeZ => [width - position[0], height - position[1]],
        Face::PositiveY => position,
        _ => [position[0], height - position[1]],
    };
    let mut extents = [width, height];
    match flags & 3 {
        1 => {
            uv = [uv[1], width - uv[0]];
            extents = [height, width];
        }
        2 => {
            uv = [width - uv[0], height - uv[1]];
        }
        3 => {
            uv = [height - uv[1], uv[0]];
            extents = [height, width];
        }
        _ => {}
    }
    if (flags & 4) != 0 {
        uv[0] = extents[0] - uv[0];
    }
    if (flags & 8) != 0 {
        uv[1] = extents[1] - uv[1];
    }
    uv
}
