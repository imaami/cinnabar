//! GLES 3.0 texture-array sharding and classic 16x16 lightmap management.
//!
//! Carrier texture pages may hold up to 1,024 layers, while Mali-T720 can advertise a smaller
//! `GL_MAX_ARRAY_TEXTURE_LAYERS` (down to GLES 3.0's minimum of 256). Every page is therefore
//! split into hardware-sized shards at upload time without altering asset definitions.

use assets::{RuntimeAssets, TextureRef};
use glow::HasContext as _;
use render_model::{LIGHTMAP_SIDE, LightmapInputs, native_lightmap_texels};

/// Hardware shard and local array slice resolved for one carrier `TextureRef`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedTexture {
    pub shard: u16,
    pub local_layer: u16,
    /// Power-of-two source sub-grid exponent (`0` = full layer, `1` = half, etc.).
    pub source_grid: u8,
    /// Scale factor when an overlay tile occupies a power-of-two sub-grid of its layer.
    pub uv_scale: f32,
}

/// Source slice of one GPU `GL_TEXTURE_2D_ARRAY` shard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextureShardSlice {
    pub page_index: usize,
    pub first_layer: u32,
    pub layer_count: u32,
}

/// Pure CPU mapping from `(page, layer)` to hardware-bounded `GL_TEXTURE_2D_ARRAY` shards.
#[derive(Clone, Debug)]
pub struct TextureAtlasPlan {
    max_layers_per_shard: u32,
    page_first_shard: Vec<u16>,
    page_layer_counts: Vec<u32>,
    shards: Vec<TextureShardSlice>,
}

impl TextureAtlasPlan {
    /// Plans GPU array shards for `page_layer_counts` under `max_layers_per_shard`.
    pub fn from_page_counts(page_layer_counts: &[u32], max_layers_per_shard: u32) -> Self {
        let cap = max_layers_per_shard.max(1);
        let mut page_first_shard = Vec::with_capacity(page_layer_counts.len());
        let mut shards = Vec::new();
        for (page_index, &layers) in page_layer_counts.iter().enumerate() {
            page_first_shard.push(u16::try_from(shards.len()).expect("bounded shard count"));
            let mut first_layer = 0;
            while first_layer < layers {
                let layer_count = (layers - first_layer).min(cap);
                shards.push(TextureShardSlice {
                    page_index,
                    first_layer,
                    layer_count,
                });
                first_layer += layer_count;
            }
        }
        Self {
            max_layers_per_shard: cap,
            page_first_shard,
            page_layer_counts: page_layer_counts.to_vec(),
            shards,
        }
    }

    /// Plans shards directly from `RuntimeAssets`.
    pub fn from_assets(assets: &RuntimeAssets, max_layers_per_shard: u32) -> Self {
        let counts: Vec<u32> = assets
            .texture_pages()
            .iter()
            .map(|page| page.texture.layers)
            .collect();
        Self::from_page_counts(&counts, max_layers_per_shard)
    }

    pub fn shards(&self) -> &[TextureShardSlice] {
        &self.shards
    }

    /// Resolves `reference` into a valid shard and local layer, clamping invalid references to 0.
    pub fn resolve(&self, assets: &RuntimeAssets, reference: TextureRef) -> ResolvedTexture {
        let page = reference.page() as usize;
        let layer = reference.layer();
        if self
            .page_layer_counts
            .get(page)
            .is_none_or(|&count| layer >= count)
        {
            return ResolvedTexture {
                shard: 0,
                local_layer: 0,
                source_grid: 0,
                uv_scale: 1.0,
            };
        }
        let source_grid = assets.texture_source_grid(reference).min(7);
        let uv_scale = 1.0 / f32::from(1u8 << source_grid);
        let sub_shard = (layer / self.max_layers_per_shard) as u16;
        let local_layer = (layer % self.max_layers_per_shard) as u16;
        ResolvedTexture {
            shard: self.page_first_shard[page] + sub_shard,
            local_layer,
            source_grid,
            uv_scale,
        }
    }
}

/// Live GLES 3.0 terrain texture arrays and classic lightmap owned by the renderer.
pub struct GpuTerrainTextures {
    pub plan: TextureAtlasPlan,
    shard_textures: Vec<glow::Texture>,
    lightmap: glow::Texture,
    pub uploaded_bytes: usize,
}

impl GpuTerrainTextures {
    /// Uploads all terrain texture pages (sharded to `max_array_layers`) and the initial lightmap.
    pub fn upload(
        gl: &glow::Context,
        assets: &RuntimeAssets,
        max_array_layers: u32,
        lightmap_inputs: LightmapInputs,
    ) -> Result<Self, String> {
        let plan = TextureAtlasPlan::from_assets(assets, max_array_layers);
        let mut shard_textures = Vec::with_capacity(plan.shards().len());
        let mut uploaded_bytes = 0usize;

        // SAFETY: the GLES 3.0 context is current on the owning thread and all slices are checked.
        unsafe {
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            // Legacy pages rebuild the full mip chain. Drop it before decoding
            // the next page, while still uploading every shard from this one.
            for page in plan.shards().chunk_by(|a, b| a.page_index == b.page_index) {
                let index = page[0].page_index;
                let tex_array = assets
                    .terrain_texture_page(index)
                    .map_err(|e| format!("terrain texture page {index}: {e}"))?;
                for slice in page {
                    let texture = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(texture));
                    let mip_count = tex_array.mips.len().max(1);
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D_ARRAY,
                        glow::TEXTURE_MIN_FILTER,
                        if mip_count > 1 {
                            glow::NEAREST_MIPMAP_LINEAR as i32
                        } else {
                            glow::NEAREST as i32
                        },
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D_ARRAY,
                        glow::TEXTURE_MAG_FILTER,
                        glow::NEAREST as i32,
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D_ARRAY,
                        glow::TEXTURE_WRAP_S,
                        glow::REPEAT as i32,
                    );
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D_ARRAY,
                        glow::TEXTURE_WRAP_T,
                        glow::REPEAT as i32,
                    );
                    gl.tex_parameter_i32(glow::TEXTURE_2D_ARRAY, glow::TEXTURE_BASE_LEVEL, 0);
                    gl.tex_parameter_i32(
                        glow::TEXTURE_2D_ARRAY,
                        glow::TEXTURE_MAX_LEVEL,
                        (mip_count - 1) as i32,
                    );
                    for (level, mip) in tex_array.mips.iter().enumerate() {
                        let side = mip.size as usize;
                        let layer_bytes = side * side * 4;
                        let start = slice.first_layer as usize * layer_bytes;
                        let len = slice.layer_count as usize * layer_bytes;
                        let bytes = mip.rgba8.get(start..start + len).ok_or_else(|| {
                            format!("short mip {level} on page {}", slice.page_index)
                        })?;
                        gl.tex_image_3d(
                            glow::TEXTURE_2D_ARRAY,
                            level as i32,
                            glow::RGBA8 as i32,
                            mip.size as i32,
                            mip.size as i32,
                            slice.layer_count as i32,
                            0,
                            glow::RGBA,
                            glow::UNSIGNED_BYTE,
                            glow::PixelUnpackData::Slice(Some(bytes)),
                        );
                        uploaded_bytes += bytes.len();
                    }
                    let err = gl.get_error();
                    if err != glow::NO_ERROR {
                        return Err(format!(
                            "GLES texture page {index}, layer {}: 0x{err:x}",
                            slice.first_layer
                        ));
                    }
                    shard_textures.push(texture);
                }
            }

            let lightmap = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(lightmap));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            let texels = native_lightmap_texels(&lightmap_inputs.build());
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                LIGHTMAP_SIDE as i32,
                LIGHTMAP_SIDE as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&texels))),
            );
            let err = gl.get_error();
            if err != glow::NO_ERROR {
                return Err(format!("GLES texture upload error: 0x{err:x}"));
            }
            Ok(Self {
                plan,
                shard_textures,
                lightmap,
                uploaded_bytes,
            })
        }
    }

    /// Updates the 16x16 lightmap texels when sky darkness, gamma or dimension tint changes.
    pub fn update_lightmap(&self, gl: &glow::Context, inputs: LightmapInputs) {
        let texels = native_lightmap_texels(&inputs.build());
        // SAFETY: `self.lightmap` is owned and live on the current context.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.lightmap));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                LIGHTMAP_SIDE as i32,
                LIGHTMAP_SIDE as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&texels))),
            );
        }
    }

    pub fn bind_lightmap(&self, gl: &glow::Context, unit: u32) {
        // SAFETY: texture unit index is bounded and context is current.
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.lightmap));
        }
    }

    pub fn bind_shard(&self, gl: &glow::Context, unit: u32, shard: u16) {
        let Some(&texture) = self.shard_textures.get(shard as usize) else {
            return;
        };
        // SAFETY: texture unit index is bounded and `texture` is live on this context.
        unsafe {
            gl.active_texture(glow::TEXTURE0 + unit);
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(texture));
        }
    }

    pub fn destroy(self, gl: &glow::Context) {
        // SAFETY: releases all textures owned by this instance once while context is live.
        unsafe {
            for texture in self.shard_textures {
                gl.delete_texture(texture);
            }
            gl.delete_texture(self.lightmap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shards_large_carrier_pages_to_fit_mali_256_layer_limit() {
        let plan = TextureAtlasPlan::from_page_counts(&[700, 120], 256);
        assert_eq!(plan.shards().len(), 4);
        assert_eq!(
            plan.shards()[0],
            TextureShardSlice {
                page_index: 0,
                first_layer: 0,
                layer_count: 256
            }
        );
        assert_eq!(
            plan.shards()[2],
            TextureShardSlice {
                page_index: 0,
                first_layer: 512,
                layer_count: 188
            }
        );
        assert_eq!(
            plan.shards()[3],
            TextureShardSlice {
                page_index: 1,
                first_layer: 0,
                layer_count: 120
            }
        );

        let dummy = RuntimeAssets::diagnostic();
        let resolved_p0 = plan.resolve(&dummy, TextureRef::new(0, 520).unwrap());
        assert_eq!(resolved_p0.shard, 2);
        assert_eq!(resolved_p0.local_layer, 8);
        let resolved_p1 = plan.resolve(&dummy, TextureRef::new(1, 42).unwrap());
        assert_eq!(resolved_p1.shard, 3);
        assert_eq!(resolved_p1.local_layer, 42);
    }
}
