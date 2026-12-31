//! CPU expansion of packed block-model draw references matching `crates/render/src/model.wesl`.

use super::shading::{
    material_pass, material_texture, pack_light_shade, sample_biome_tint, vertex_flags,
};
use super::{SpanBuilder, pack_pos};
use crate::gles::terrain::TerrainVertex;
use crate::gles::textures::TextureAtlasPlan;
use assets::{
    MODEL_POSITION_SCALE, MODEL_QUAD_FLAG_FACE_MASK, MODEL_QUAD_FLAG_TWO_SIDED,
    MODEL_TEMPLATE_FLAG_BAMBOO, MODEL_TEMPLATE_FLAG_LILY_PAD, MODEL_UV_SCALE, ResolvedBiomeTints,
    RuntimeAssets, positional_material_id, world_aligned_uv,
};
use glam::Vec3;
use meshing::{
    ChunkMesh, LIGHT_SAMPLE_SHADE_FACE_SHIFT, MODEL_REF_FLAG_RANDOM_OFFSET, PackedBiomeRecord,
    PackedModelDrawRef, PackedQuadLighting,
};

const BAMBOO_OFFSET_MIN: f32 = -0.25;
const BAMBOO_OFFSET_STEP: f32 = 1.0 / 32.0;

/// Expands opaque and transparent block model quads into vertex-buffer batches.
pub(super) fn expand_models(
    chunk_origin: [i32; 3],
    mesh: &ChunkMesh,
    assets: &RuntimeAssets,
    atlas: &TextureAtlasPlan,
    biome: &PackedBiomeRecord,
    tints: &ResolvedBiomeTints,
    out: &mut SpanBuilder,
) {
    for (refs, force_blend) in [
        (mesh.model_draw_refs(), false),
        (mesh.transparent_model_draw_refs(), true),
    ] {
        for draw_ref in refs {
            expand_draw_ref(
                chunk_origin,
                mesh,
                *draw_ref,
                force_blend,
                assets,
                atlas,
                biome,
                tints,
                out,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_draw_ref(
    chunk_origin: [i32; 3],
    mesh: &ChunkMesh,
    draw_ref: PackedModelDrawRef,
    force_blend: bool,
    assets: &RuntimeAssets,
    atlas: &TextureAtlasPlan,
    biome: &PackedBiomeRecord,
    tints: &ResolvedBiomeTints,
    out: &mut SpanBuilder,
) {
    let [model_ref_index, _] = draw_ref.words();
    let quad_index = draw_ref.quad_index();
    let Some(model_ref) = mesh.model_refs().get(model_ref_index as usize) else {
        return;
    };
    let [packed_transform, template_id, lighting_base, visible_mask] = model_ref.words();
    let Some(template) = assets.model_templates().get(template_id as usize) else {
        return;
    };
    if quad_index >= template.quad_count || (visible_mask >> quad_index) & 1 == 0 {
        return;
    }
    let Some(template_quad) = assets
        .model_quads()
        .get((template.quad_start + quad_index) as usize)
    else {
        return;
    };

    let local_block = [
        (packed_transform & 15) as i32,
        ((packed_transform >> 4) & 15) as i32,
        ((packed_transform >> 8) & 15) as i32,
    ];
    let block_pos = Vec3::new(
        local_block[0] as f32,
        local_block[1] as f32,
        local_block[2] as f32,
    );
    let world_block = [
        chunk_origin[0].wrapping_add(local_block[0]),
        chunk_origin[1].wrapping_add(local_block[1]),
        chunk_origin[2].wrapping_add(local_block[2]),
    ];
    let has_offset = (packed_transform & MODEL_REF_FLAG_RANDOM_OFFSET) != 0;
    let is_bamboo = (template.flags & MODEL_TEMPLATE_FLAG_BAMBOO) != 0;
    let is_lily_pad = (template.flags & MODEL_TEMPLATE_FLAG_LILY_PAD) != 0;
    let mut turn = (packed_transform & !MODEL_REF_FLAG_RANDOM_OFFSET) >> 12;
    let mut template_offset = Vec3::ZERO;
    if is_bamboo {
        if !has_offset {
            template_offset.x =
                BAMBOO_OFFSET_MIN + f32::from((turn & 15) as u8) * BAMBOO_OFFSET_STEP;
            template_offset.z =
                BAMBOO_OFFSET_MIN + f32::from(((turn >> 4) & 15) as u8) * BAMBOO_OFFSET_STEP;
        }
        turn = 0;
    }
    if is_lily_pad {
        turn = lily_pad_rotation(world_block);
    }
    let placement_offset = if has_offset && lighting_base >= 2 {
        let base = (lighting_base - 2) as usize;
        if let (Some(&a), Some(&b)) = (
            mesh.model_lighting().get(base),
            mesh.model_lighting().get(base + 1),
        ) {
            Vec3::from_array(PackedQuadLighting::offset_from_prefix([a, b]))
        } else {
            Vec3::ZERO
        }
    } else {
        Vec3::ZERO
    };

    let scale = f32::from(MODEL_POSITION_SCALE);
    let positions: [Vec3; 4] = std::array::from_fn(|corner| {
        let raw = template_quad.positions[corner];
        let p = Vec3::new(
            f32::from(raw[0]) / scale,
            f32::from(raw[1]) / scale,
            f32::from(raw[2]) / scale,
        ) + template_offset;
        block_pos + rotate_model_turn(p, turn) + placement_offset
    });
    let material_id =
        positional_material_id(assets.materials(), template_quad.material, world_block);
    let material = assets.material(material_id);
    let tex_ref = material_texture(assets, material);
    let resolved = atlas.resolve(assets, tex_ref);
    let two_sided = (template_quad.flags & MODEL_QUAD_FLAG_TWO_SIDED) != 0;
    let pass = material_pass(material.flags, two_sided, force_blend);
    let vflags = vertex_flags(material.flags, 0);
    let tint = sample_biome_tint(material.flags, local_block, biome, tints);

    let light_slot =
        (lighting_base + (visible_mask & ((1u32 << quad_index) - 1)).count_ones()) as usize;
    let light_samples = mesh
        .model_lighting()
        .get(light_slot)
        .copied()
        .unwrap_or_else(PackedQuadLighting::default)
        .samples();

    let geometric_normal = (positions[1] - positions[0])
        .cross(positions[2] - positions[0])
        .normalize_or_zero();
    let shade_face = (u32::from(light_samples[0]) >> LIGHT_SAMPLE_SHADE_FACE_SHIFT) & 7;
    let normal = face_id_normal(shade_face, template_quad.flags, turn, geometric_normal);

    let uv_scale = f32::from(MODEL_UV_SCALE);
    let vertices = std::array::from_fn(|corner| {
        let raw_uv = template_quad.uvs[corner];
        let uv = world_aligned_uv(
            template_quad.flags,
            turn,
            [
                f32::from(raw_uv[0]) / uv_scale,
                f32::from(raw_uv[1]) / uv_scale,
            ],
        );
        let p = positions[corner];
        TerrainVertex {
            position: [pack_pos(p.x), pack_pos(p.y), pack_pos(p.z)],
            layer: resolved.local_layer,
            uv: [uv[0] * resolved.uv_scale, uv[1] * resolved.uv_scale],
            tint,
            light_shade: pack_light_shade(light_samples[corner], normal, material, vflags),
        }
    });
    out.push_quad(pass, resolved.shard, vertices);
}

fn rotate_cross(position: Vec3, turn: u32) -> Vec3 {
    let c = position - Vec3::new(0.5, 0.0, 0.5);
    let r = match turn & 3 {
        1 => Vec3::new(-c.z, c.y, c.x),
        2 => Vec3::new(-c.x, c.y, -c.z),
        3 => Vec3::new(c.z, c.y, -c.x),
        _ => c,
    };
    r + Vec3::new(0.5, 0.0, 0.5)
}

fn rotate_model_turn(mut position: Vec3, turn: u32) -> Vec3 {
    for _ in 0..((turn >> 2) & 3) {
        position = Vec3::new(position.x, 1.0 - position.z, position.y);
    }
    rotate_cross(position, turn)
}

fn lily_pad_rotation(position: [i32; 3]) -> u32 {
    let h = ((position[2] as u32).wrapping_mul(0x06eb_fff5))
        ^ ((position[0] as u32).wrapping_mul(0x002f_c20f))
        ^ (position[1] as u32);
    (((h.wrapping_mul(0x0285_b825).wrapping_add(11)).wrapping_mul(h)) >> 16) & 3
}

fn face_id_normal(shade_face: u32, quad_flags: u32, turn: u32, fallback: Vec3) -> Vec3 {
    let id = if shade_face != 0 {
        shade_face
    } else {
        quad_flags & MODEL_QUAD_FLAG_FACE_MASK
    };
    let unturned = match id {
        1 => Vec3::NEG_Y,
        2 => Vec3::Y,
        3 => Vec3::NEG_X,
        4 => Vec3::X,
        5 => Vec3::NEG_Z,
        6 => Vec3::Z,
        _ => return fallback,
    };
    rotate_model_turn(unturned + Vec3::splat(0.5), turn) - Vec3::splat(0.5)
}
