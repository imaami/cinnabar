//! CPU expansion of packed liquid quads matching `crates/render/src/liquid.wesl`.

use super::shading::{material_texture, pack_light_shade, sample_biome_tint, vertex_flags};
use super::{SpanBuilder, pack_pos};
use crate::gles::terrain::{RenderPass, TerrainVertex};
use crate::gles::textures::TextureAtlasPlan;
use assets::{ResolvedBiomeTints, RuntimeAssets, positional_material_id};
use glam::Vec3;
use meshing::{ChunkMesh, Face, PackedBiomeRecord, PackedQuadLighting, liquid::LIQUID_FACE_INSET};

const LIQUID_FACE_XZ: [u32; 2] = [0x00c3_6cf0, 0x00f0_c63c];
const LIQUID_BASE_UV: [u32; 2] = [0x00cc_6ccc, 0x0000_c600];
const SIDE_FACE_MASK: u32 = 51;

/// Expands all liquid quads (depth-writing lava and blended water) into vertex-buffer batches.
pub(super) fn expand_liquids(
    chunk_origin: [i32; 3],
    mesh: &ChunkMesh,
    assets: &RuntimeAssets,
    atlas: &TextureAtlasPlan,
    biome: &PackedBiomeRecord,
    tints: &ResolvedBiomeTints,
    out: &mut SpanBuilder,
) {
    let materials = assets.materials();
    for quad in mesh.liquid_quads() {
        let origin = quad.origin();
        let face = quad.face();
        let heights = quad.heights();
        let flow = quad.flow_gradient();
        let world_pos = [
            chunk_origin[0].wrapping_add(i32::from(origin[0])),
            chunk_origin[1].wrapping_add(i32::from(origin[1])),
            chunk_origin[2].wrapping_add(i32::from(origin[2])),
        ];
        let material_id = positional_material_id(materials, quad.material_id(), world_pos);
        let material = assets.material(material_id);
        let tex_ref = material_texture(assets, material);
        let resolved = atlas.resolve(assets, tex_ref);
        let pass = if quad.is_depth_writing() {
            if quad.is_two_sided() {
                RenderPass::CutoutTwoSided
            } else {
                RenderPass::Solid
            }
        } else {
            RenderPass::Blend
        };
        let vflags = vertex_flags(material.flags, 0);
        let mut tint = sample_biome_tint(
            material.flags,
            [
                i32::from(origin[0]),
                i32::from(origin[1]),
                i32::from(origin[2]),
            ],
            biome,
            tints,
        );
        if quad.is_depth_writing() {
            tint[3] = 255;
        }
        let light_samples = mesh
            .liquid_lighting()
            .get(quad.lighting_index() as usize)
            .copied()
            .unwrap_or_else(PackedQuadLighting::default)
            .samples();
        let normal = face_normal(face);

        let mut corners = std::array::from_fn(|corner| {
            let h = f32::from(heights[corner]) / 255.0;
            let p = liquid_corner(origin, face, corner as u32, h, quad.has_top_height_inset());
            let uv = liquid_uv(
                face,
                corner as u32,
                h,
                i32::from(flow[0]),
                i32::from(flow[1]),
            );
            TerrainVertex {
                position: [pack_pos(p.x), pack_pos(p.y), pack_pos(p.z)],
                layer: resolved.local_layer,
                uv: [uv[0] * resolved.uv_scale, uv[1] * resolved.uv_scale],
                tint,
                light_shade: pack_light_shade(light_samples[corner], normal, material, vflags),
            }
        });
        // Liquid corners are wound opposite to cube corners (CW); swap 1 and 3 for CCW culling.
        corners.swap(1, 3);
        out.push_quad(pass, resolved.shard, corners);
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

fn corner_bits(table: [u32; 2], face: Face, corner: u32) -> [f32; 2] {
    let shift = (face as u32) * 4 + corner;
    [
        ((table[0] >> shift) & 1) as f32,
        ((table[1] >> shift) & 1) as f32,
    ]
}

fn liquid_corner(
    origin: [u8; 3],
    face: Face,
    corner: u32,
    mut height: f32,
    top_inset: bool,
) -> Vec3 {
    let mut xz = corner_bits(LIQUID_FACE_XZ, face, corner);
    if top_inset
        && face != Face::NegativeY
        && (face == Face::PositiveY || corner == 1 || corner == 2)
    {
        height -= LIQUID_FACE_INSET;
    }
    match face {
        Face::NegativeX => xz[0] += LIQUID_FACE_INSET,
        Face::PositiveX => xz[0] -= LIQUID_FACE_INSET,
        Face::NegativeZ => xz[1] += LIQUID_FACE_INSET,
        Face::PositiveZ => xz[1] -= LIQUID_FACE_INSET,
        Face::NegativeY | Face::PositiveY => {}
    }
    Vec3::new(
        f32::from(origin[0]) + xz[0],
        f32::from(origin[1]) + height,
        f32::from(origin[2]) + xz[1],
    )
}

fn liquid_uv(face: Face, corner: u32, height: f32, flow_x: i32, flow_z: i32) -> [f32; 2] {
    let mut uv = corner_bits(LIQUID_BASE_UV, face, corner);
    if ((SIDE_FACE_MASK >> (face as u32)) & 1) != 0 {
        uv[1] = 1.0 - height;
    }
    if face == Face::PositiveY && (flow_x != 0 || flow_z != 0) {
        let radians = -(flow_z as f32).atan2(flow_x as f32) + std::f32::consts::FRAC_PI_2;
        let cos = radians.cos();
        let sin = radians.sin();
        let scale = cos.abs() + sin.abs();
        let cx = (uv[0] - 0.5) / scale;
        let cy = (uv[1] - 0.5) / scale;
        uv = [cx * cos - cy * sin + 0.5, cx * sin + cy * cos + 0.5];
    }
    uv
}
