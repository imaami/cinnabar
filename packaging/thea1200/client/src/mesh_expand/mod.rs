//! CPU expansion of Cinnabar's packed `ChunkMesh` streams into GLES 3.0 vertex buffers.
//!
//! Mali-T720 advertises zero vertex/fragment storage blocks and no `BASE_VERTEX` extension.
//! Expanding packed quads, models and liquids into per-subchunk VBOs on the CPU preserves
//! Cinnabar's exact meshing output while running natively on OpenGL ES 3.0.

mod cubes;
mod liquids;
mod models;
mod shading;
#[cfg(test)]
mod tests;

use crate::gles::terrain::{RenderPass, TerrainVertex};
use crate::gles::textures::TextureAtlasPlan;
use assets::{ResolvedBiomeTints, RuntimeAssets};
use meshing::{ChunkMesh, PackedBiomeRecord};
use std::collections::BTreeMap;
use world::SubChunkKey;

/// Contiguous quad slice inside a sub-chunk VBO sharing one pass and one texture shard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrawSpan {
    pub pass: RenderPass,
    pub shard: u16,
    pub first_quad: u32,
    pub quad_count: u32,
}

/// CPU-expanded sub-chunk geometry ready for one GLES VBO upload.
#[derive(Clone, Debug, Default)]
pub struct ExpandedSubChunk {
    pub vertices: Vec<TerrainVertex>,
    pub spans: Vec<DrawSpan>,
}

impl ExpandedSubChunk {
    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty()
    }

    pub fn byte_len(&self) -> usize {
        size_of_val(self.vertices.as_slice())
    }
}

/// Groups quads by `(RenderPass, texture_shard)` so each sub-chunk uploads into a single VBO.
#[derive(Default)]
pub(crate) struct SpanBuilder {
    buckets: BTreeMap<(RenderPass, u16), Vec<TerrainVertex>>,
}

impl SpanBuilder {
    pub(crate) fn push_quad(&mut self, pass: RenderPass, shard: u16, quad: [TerrainVertex; 4]) {
        self.buckets
            .entry((pass, shard))
            .or_default()
            .extend_from_slice(&quad);
    }

    pub(crate) fn finish(self) -> ExpandedSubChunk {
        let total_vertices: usize = self.buckets.values().map(Vec::len).sum();
        let mut vertices = Vec::with_capacity(total_vertices);
        let mut spans = Vec::with_capacity(self.buckets.len());
        for ((pass, shard), bucket) in self.buckets {
            if bucket.is_empty() {
                continue;
            }
            let first_quad = (vertices.len() / 4) as u32;
            let quad_count = (bucket.len() / 4) as u32;
            vertices.extend_from_slice(&bucket);
            spans.push(DrawSpan {
                pass,
                shard,
                first_quad,
                quad_count,
            });
        }
        ExpandedSubChunk { vertices, spans }
    }
}

/// Expands all cube, model and liquid streams of `mesh` into one GLES 3.0 VBO payload.
pub fn expand_chunk_mesh(
    key: SubChunkKey,
    mesh: &ChunkMesh,
    assets: &RuntimeAssets,
    atlas: &TextureAtlasPlan,
    biome: &PackedBiomeRecord,
    tints: &ResolvedBiomeTints,
) -> ExpandedSubChunk {
    let chunk_origin = [
        key.x.wrapping_mul(world::SUB_CHUNK_SIDE as i32),
        key.y.wrapping_mul(world::SUB_CHUNK_SIDE as i32),
        key.z.wrapping_mul(world::SUB_CHUNK_SIDE as i32),
    ];
    let mut builder = SpanBuilder::default();
    cubes::expand_cubes(
        chunk_origin,
        mesh,
        assets,
        atlas,
        biome,
        tints,
        &mut builder,
    );
    models::expand_models(
        chunk_origin,
        mesh,
        assets,
        atlas,
        biome,
        tints,
        &mut builder,
    );
    liquids::expand_liquids(
        chunk_origin,
        mesh,
        assets,
        atlas,
        biome,
        tints,
        &mut builder,
    );
    builder.finish()
}

/// Converts a block-space float coordinate inside a sub-chunk into 1/256 fixed-point `i16`.
pub(crate) fn pack_pos(v: f32) -> i16 {
    (v * 256.0)
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}
