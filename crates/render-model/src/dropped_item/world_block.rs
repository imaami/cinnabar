//! Blocks of the world as centred models: falling blocks, primed TNT, and block items without
//! carried artwork.

use std::{collections::HashMap, sync::Arc};

use assets::{
    BlockFace, MATERIAL_FLAG_FOLIAGE_TINT, MATERIAL_FLAG_GRASS_TINT, MATERIAL_FLAG_NORMAL_DIMMING,
    MATERIAL_FLAG_TINT_MASK, MATERIAL_FLAG_WATER_TINT, NetworkIdMode, RuntimeAssets, VisualKind,
};

use super::{
    DroppedItemBlock, DroppedItemCube, DroppedItemModel, DroppedItemSprite, MAX_ITEM_SPRITE_SIDE,
    material_tile, rope_color,
};

// Provisional colours outside any biome; each needs independent measurement.
pub const GRASS_TINT_RGB: [u8; 3] = [0x79, 0xc0, 0x5a];
const FOLIAGE_TINT_RGB: [u8; 3] = [0x77, 0xab, 0x2f];
const WATER_TINT_RGB: [u8; 3] = [0x3f, 0x76, 0xe4];

impl DroppedItemModel {
    /// The block `id` as the world draws it, or `None` for blocks without solid geometry.
    #[must_use]
    pub fn of_block(assets: &RuntimeAssets, mode: NetworkIdMode, id: u32) -> Option<Self> {
        block_cube(assets, mode, id)
            .map(Self::Cube)
            .or_else(|| block_template(assets, mode, id).map(Self::Block))
    }
}

/// The packed multiplier of a material whose `flags` select a biome tint.
#[must_use]
pub fn tint_rgba(flags: u32) -> u32 {
    let [r, g, b] = match flags & MATERIAL_FLAG_TINT_MASK {
        MATERIAL_FLAG_GRASS_TINT => GRASS_TINT_RGB,
        MATERIAL_FLAG_FOLIAGE_TINT => FOLIAGE_TINT_RGB,
        MATERIAL_FLAG_WATER_TINT => WATER_TINT_RGB,
        _ => [255; 3],
    };
    rope_color(r, g, b)
}

/// Builds a unit cube from a cube-kind block's six face textures, or `None` for other kinds.
#[must_use]
pub fn block_cube(assets: &RuntimeAssets, mode: NetworkIdMode, id: u32) -> Option<DroppedItemCube> {
    let block = assets.resolve(mode, id);
    if !block.is_known() || block.kind() != VisualKind::Cube {
        return None;
    }
    let mut tile_size = None;
    let mut faces: Vec<Arc<[u8]>> = Vec::with_capacity(6);
    let mut tints = [0_u32; 6];
    for (index, face) in BlockFace::ALL.into_iter().enumerate() {
        let material = assets.material(block.face(face).material_id());
        let page = assets
            .texture_pages()
            .get(material.texture.page() as usize)?;
        let mip = page.texture.mips.first()?;
        let size = mip.size;
        if size == 0 || size > MAX_ITEM_SPRITE_SIDE || *tile_size.get_or_insert(size) != size {
            return None;
        }
        let bytes = (size * size * 4) as usize;
        if bytes.checked_mul(BlockFace::ALL.len())? > assets::texture::policy::MAX_SUBSCRIBER_BYTES
        {
            return None;
        }
        let start = material.texture.layer() as usize * bytes;
        let texels = mip.rgba8.get(start..start + bytes)?;
        let (pixels, tint) = material_tile(texels, tint_rgba(material.flags), material.flags);
        faces.push(pixels);
        tints[index] = tint;
    }
    Some(DroppedItemCube {
        tile: tile_size?,
        faces: faces.try_into().ok()?,
        tints,
    })
}

/// Retains the template geometry of the block `id` in its own orientation.
#[must_use]
pub fn block_template(
    assets: &RuntimeAssets,
    mode: NetworkIdMode,
    id: u32,
) -> Option<DroppedItemBlock> {
    let block = assets.resolve(mode, id);
    if !block.is_known() || !matches!(block.kind(), VisualKind::Model | VisualKind::Cross) {
        return None;
    }
    let template = assets::item_model_template(assets.model_templates(), block.model_template()?);
    template_model(assets, template, block.variant() & 3)
}

/// Retains the authored quads and pixels for a selected world or pot-content template.
#[must_use]
pub fn template_model(
    assets: &RuntimeAssets,
    mut template_id: u32,
    rotation: u32,
) -> Option<DroppedItemBlock> {
    let mut quads = Vec::new();
    let mut materials = Vec::new();
    let mut material_indices = HashMap::new();
    let mut pixel_bytes = 0;
    loop {
        let template = assets.model_templates().get(template_id as usize)?;
        let first = template.quad_start as usize;
        for quad in assets
            .model_quads()
            .get(first..first + template.quad_count as usize)?
        {
            let mut quad = *quad;
            let material_index = if let Some(index) = material_indices.get(&quad.material) {
                *index
            } else {
                let material = assets.material(quad.material);
                let page = assets
                    .texture_pages()
                    .get(material.texture.page() as usize)?;
                let mip = page.texture.mips.first()?;
                let size = mip.size;
                if size == 0 || size > assets::MAX_TILE_SIZE {
                    return None;
                }
                let bytes = (size * size * 4) as usize;
                pixel_bytes += bytes;
                if pixel_bytes > assets::texture::policy::MAX_SUBSCRIBER_BYTES {
                    return None;
                }
                let first = material.texture.layer() as usize * bytes;
                let texels = mip.rgba8.get(first..first + bytes)?;
                let tint = tint_rgba(material.flags);
                let (rgba8, tint) = material_tile(texels, tint, material.flags);
                let index = materials.len() as u32;
                materials.push((
                    DroppedItemSprite {
                        width: size,
                        height: size,
                        rgba8,
                    },
                    tint,
                ));
                material_indices.insert(quad.material, index);
                index
            };
            let material = assets.material(quad.material);
            // A tilted face's code only names the block face nearest it; its corners shade it.
            let origin = quad.positions[0];
            let varies = |axis: usize| quad.positions.iter().any(|p| p[axis] != origin[axis]);
            if material.flags & MATERIAL_FLAG_NORMAL_DIMMING != 0 && (0..3).all(varies) {
                quad.flags &= !assets::MODEL_QUAD_FLAG_FACE_MASK;
            }
            let grid = assets.texture_source_grid(material.texture);
            for uv in &mut quad.uvs {
                *uv = uv.map(|axis| axis >> grid);
            }
            quad.material = material_index;
            quads.push(quad);
        }
        if template.flags & assets::MODEL_TEMPLATE_FLAG_COMPOUND_NEXT == 0 {
            break;
        }
        template_id = template_id.checked_add(1)?;
    }
    Some(DroppedItemBlock {
        materials: materials.into(),
        quads: quads.into(),
        rotation,
    })
}

/// Where a falling block of `falling_type` at `center` takes its light from: the first cell above
/// it that `block_type` names otherwise, so that the blocks it falls out of do not black it out.
#[must_use]
pub fn falling_light_position<'a>(
    center: [f32; 3],
    falling_type: &str,
    mut block_type: impl FnMut([i32; 3]) -> Option<&'a str>,
) -> [f32; 3] {
    if !center.into_iter().all(f32::is_finite) {
        return center;
    }
    let mut cell = center.map(|coordinate| coordinate.floor() as i32);
    let mut position = center;
    while block_type(cell) == Some(falling_type) {
        let Some(y) = cell[1].checked_add(1) else {
            break;
        };
        cell[1] = y;
        position[1] = y as f32;
    }
    position
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falling_light_skips_same_type_states_and_samples_the_first_clear_cell() {
        let center = [-1.25, 64.75, -3.125];
        let mut visited = Vec::new();
        let position = falling_light_position(center, "fixture:sand", |cell| {
            visited.push(cell);
            match cell {
                [-2, 64, -4] => Some("fixture:sand"),
                [-2, 65, -4] => Some("fixture:sand"),
                [-2, 66, -4] => Some("fixture:air"),
                _ => None,
            }
        });
        let light = if position[1].floor() == 66.0 {
            (0, 15)
        } else {
            (0, 0)
        };
        assert_eq!(
            light,
            (0, 15),
            "opaque source cells must not black out the actor"
        );
        assert_eq!(visited, [[-2, 64, -4], [-2, 65, -4], [-2, 66, -4]]);
        assert_eq!([position[0], position[2]], [center[0], center[2]]);
    }

    #[test]
    fn falling_light_stops_at_a_different_type_or_missing_data() {
        for final_type in [Some("fixture:gravel"), None] {
            let position = falling_light_position([1.5, 8.25, 2.5], "fixture:sand", |cell| {
                if cell[1] == 8 {
                    Some("fixture:sand")
                } else {
                    final_type
                }
            });
            assert_eq!(position[1].floor(), 9.0);
        }
    }

    #[test]
    fn falling_light_keeps_an_already_clear_or_invalid_probe() {
        let center = [1.5, 8.25, 2.5];
        assert_eq!(
            falling_light_position(center, "fixture:sand", |_| Some("fixture:air")),
            center
        );
        let position = falling_light_position([f32::NAN, 1.0, 2.0], "fixture:sand", |_| {
            panic!("a non-finite probe must not query terrain")
        });
        assert!(position[0].is_nan());
    }

    #[test]
    fn falling_light_cannot_overflow_the_terrain_cell_range() {
        let center = [0.0, i32::MAX as f32, 0.0];
        let mut queried = false;
        let position = falling_light_position(center, "fixture:sand", |_| {
            assert!(!queried, "the highest cell cannot advance to another cell");
            queried = true;
            Some("fixture:sand")
        });
        assert_eq!(position, center);
    }
}
