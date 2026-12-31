//! Material pass selection, biome tinting, ambient occlusion and face shading helpers.

use crate::gles::terrain::{
    RenderPass, VERTEX_FLAG_ALPHA_CUTOUT, VERTEX_FLAG_GRID_SHIFT, VERTEX_FLAG_OVERLAY_MASK,
};
use assets::{
    CAULDRON_WATER_COLOUR, LinearBiomeTints, MATERIAL_FLAG_ALPHA_BLEND, MATERIAL_FLAG_ALPHA_CUTOUT,
    MATERIAL_FLAG_BIRCH_FOLIAGE, MATERIAL_FLAG_CAULDRON_WATER, MATERIAL_FLAG_DISABLE_AO,
    MATERIAL_FLAG_DISABLE_FACE_DIMMING, MATERIAL_FLAG_DRY_FOLIAGE, MATERIAL_FLAG_EVERGREEN_FOLIAGE,
    MATERIAL_FLAG_FOLIAGE_CLASS_MASK, MATERIAL_FLAG_FOLIAGE_TINT, MATERIAL_FLAG_GRASS_TINT,
    MATERIAL_FLAG_NORMAL_DIMMING, MATERIAL_FLAG_OVERLAY_MASK, MATERIAL_FLAG_TINT_MASK,
    MATERIAL_FLAG_TWO_SIDED, MATERIAL_FLAG_WATER_TINT, Material, NO_ANIMATION, ResolvedBiomeTints,
    RuntimeAssets, TextureRef,
};
use glam::Vec3;
use meshing::PackedBiomeRecord;

/// Resolves the active base texture of `material` (first frame for animated materials).
pub(super) fn material_texture(assets: &RuntimeAssets, material: Material) -> TextureRef {
    if material.animation != NO_ANIMATION
        && let Some(animation) = assets.animations().get(material.animation as usize)
        && animation.frame_count > 0
        && let Some(&frame) = assets
            .animation_frames()
            .get(animation.frame_start as usize)
    {
        return frame;
    }
    material.texture
}

/// Selects the terrain render pass from material coverage and sidedness flags.
pub(super) fn material_pass(flags: u32, force_two_sided: bool, force_blend: bool) -> RenderPass {
    if force_blend || (flags & MATERIAL_FLAG_ALPHA_BLEND) != 0 {
        RenderPass::Blend
    } else if (flags & MATERIAL_FLAG_ALPHA_CUTOUT) != 0 {
        if force_two_sided || (flags & MATERIAL_FLAG_TWO_SIDED) != 0 {
            RenderPass::CutoutTwoSided
        } else {
            RenderPass::Cutout
        }
    } else if force_two_sided || (flags & MATERIAL_FLAG_TWO_SIDED) != 0 {
        RenderPass::CutoutTwoSided
    } else {
        RenderPass::Solid
    }
}

/// Encodes per-vertex fragment behavior bits from material flags and optional greedy sub-grid.
pub(super) fn vertex_flags(material_flags: u32, greedy_source_grid: u8) -> u8 {
    let mut flags = 0u8;
    if (material_flags & MATERIAL_FLAG_OVERLAY_MASK) != 0 {
        flags |= VERTEX_FLAG_OVERLAY_MASK;
    }
    if (material_flags & MATERIAL_FLAG_ALPHA_CUTOUT) != 0 {
        flags |= VERTEX_FLAG_ALPHA_CUTOUT;
    }
    flags | ((greedy_source_grid & 7) << VERTEX_FLAG_GRID_SHIFT)
}

/// Converts a linear RGB channel in `[0, 1]` to an sRGB gamma byte matching RenderChunk.
fn linear_to_gamma_u8(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let gamma = if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (gamma.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Resolves the gamma-space RGBA tint for `material_flags` at local block `local_pos`.
pub(super) fn sample_biome_tint(
    material_flags: u32,
    local_pos: [i32; 3],
    biome: &PackedBiomeRecord,
    tints: &ResolvedBiomeTints,
) -> [u8; 4] {
    if (material_flags & MATERIAL_FLAG_CAULDRON_WATER) != 0 {
        return CAULDRON_WATER_COLOUR;
    }
    let tint_kind = material_flags & MATERIAL_FLAG_TINT_MASK;
    if tint_kind == 0 {
        return [255, 255, 255, 255];
    }
    let dense_index = biome
        .uniform_tint_index()
        .or_else(|| biome.tint_index_at(local_pos))
        .unwrap_or(0) as usize;
    let record = tints
        .records
        .get(dense_index)
        .or_else(|| tints.records.first())
        .copied()
        .unwrap_or(LinearBiomeTints {
            raw_id: 0,
            flags: 0,
            grass: [1.0; 4],
            foliage: [1.0; 4],
            birch: [1.0; 4],
            evergreen: [1.0; 4],
            water: [0.37, 0.72, 1.0, assets::DEFAULT_WATER_OPACITY],
            dry_foliage: [1.0; 4],
            seasonal_foliage: [[1.0; 4]; assets::seasonal_foliage::SEASONAL_FOLIAGE_COUNT],
        });
    let linear = match tint_kind {
        MATERIAL_FLAG_GRASS_TINT => record.grass,
        MATERIAL_FLAG_FOLIAGE_TINT => match material_flags & MATERIAL_FLAG_FOLIAGE_CLASS_MASK {
            MATERIAL_FLAG_BIRCH_FOLIAGE => record.birch,
            MATERIAL_FLAG_EVERGREEN_FOLIAGE => record.evergreen,
            MATERIAL_FLAG_DRY_FOLIAGE => record.dry_foliage,
            _ => record.foliage,
        },
        MATERIAL_FLAG_WATER_TINT => record.water,
        _ => [1.0; 4],
    };
    let alpha = if tint_kind == MATERIAL_FLAG_WATER_TINT {
        (linear[3].clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        255
    };
    [
        linear_to_gamma_u8(linear[0]),
        linear_to_gamma_u8(linear[1]),
        linear_to_gamma_u8(linear[2]),
        alpha,
    ]
}

/// Vanilla AO factor (`level` in `0..=4`), matching `lighting.wesl::light_ao_factor`.
fn light_ao_factor(level: u32) -> f32 {
    1.0 - (level.min(4) as f32) * 0.2
}

/// Vanilla face shading coefficient matching `lighting.wesl::material_face_shade`.
fn material_face_shade(normal: Vec3, emitting: bool, flags: u32) -> f32 {
    if (flags & MATERIAL_FLAG_DISABLE_FACE_DIMMING) != 0 {
        return 1.0;
    }
    if (flags & MATERIAL_FLAG_NORMAL_DIMMING) != 0 {
        let scale = Vec3::new(0.6, if normal.y > 0.0 { 1.0 } else { 0.5 }, 0.8);
        return (normal * scale).length();
    }
    if normal.y < -0.5 {
        if emitting { 0.875 } else { 0.5 }
    } else if normal.x.abs() > 0.5 {
        if emitting { 0.9 } else { 0.6 }
    } else if normal.z.abs() > 0.5 {
        if emitting { 0.95 } else { 0.8 }
    } else {
        1.0
    }
}

/// Packs one vertex's `(block_light, sky_light, ao * dimming, flags)` matching `chunk.wesl`.
pub(super) fn pack_light_shade(
    sample: u16,
    normal: Vec3,
    material: Material,
    vflags: u8,
) -> [u8; 4] {
    let sample = u32::from(sample);
    let block = (sample & 15) as u8;
    let sky = ((sample >> 4) & 15) as u8;
    let ao = if (material.flags & MATERIAL_FLAG_DISABLE_AO) != 0 {
        1.0
    } else {
        light_ao_factor((sample >> 8) & 7)
    };
    let emitting = (sample & 2048) != 0;
    let dimming = material_face_shade(normal, emitting, material.flags);
    let exponent = f32::from_bits(material.ao_exponent);
    let shade = if (material.flags & MATERIAL_FLAG_NORMAL_DIMMING) != 0 {
        dimming * apply_ao_exponent(ao, exponent)
    } else {
        apply_ao_exponent(ao * dimming, exponent)
    };
    let shade_u8 = (shade.clamp(0.0, 1.0) * 255.0).round() as u8;
    [block, sky, shade_u8, vflags]
}

fn apply_ao_exponent(value: f32, exponent: f32) -> f32 {
    if (exponent - 1.0).abs() < f32::EPSILON {
        value
    } else if exponent == 0.0 {
        1.0
    } else {
        value.max(0.0).powf(exponent)
    }
}
