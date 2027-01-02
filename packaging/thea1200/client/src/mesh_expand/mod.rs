//! CPU expansion of Cinnabar's packed `ChunkMesh` streams into GLES 3.0 vertex buffers.
//!
//! Mali-T720 advertises zero vertex/fragment storage blocks and no `BASE_VERTEX` extension.
//! Expanding packed quads, models and liquids into per-subchunk VBOs on the CPU preserves
//! Cinnabar's exact meshing output while running natively on OpenGL ES 3.0.

mod cubes;
mod facing;
mod liquids;
mod models;
mod shading;
#[cfg(test)]
mod tests;

use crate::gles::terrain::{CubeVertex, RenderPass, TerrainVertex, VertexFormat};
use crate::gles::textures::TextureAtlasPlan;
use assets::{ResolvedBiomeTints, RuntimeAssets};
use facing::{Corner, Facing};
use meshing::{ChunkMesh, PackedBiomeRecord};
use std::collections::BTreeMap;
use world::SubChunkKey;

/// Contiguous quad slice inside a sub-chunk VBO sharing one pass, texture shard and facing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrawSpan {
    pub pass: RenderPass,
    pub shard: u16,
    /// Where the quads look if only their fronts are drawn.
    pub facing: Option<Facing>,
    pub first_quad: u32,
    pub quad_count: u32,
}

/// A sub-chunk uses one vertex format throughout, including across pass boundaries.
enum Vertices {
    Cubes(Vec<CubeVertex>),
    Detailed(Vec<TerrainVertex>),
}

pub struct ExpandedSubChunk {
    vertices: Vertices,
    pub spans: Vec<DrawSpan>,
}

impl ExpandedSubChunk {
    pub fn upload_data(&self) -> (VertexFormat, &[u8]) {
        match &self.vertices {
            Vertices::Cubes(v) => (VertexFormat::Cubes, bytemuck::cast_slice(v)),
            Vertices::Detailed(v) => (VertexFormat::Detailed, bytemuck::cast_slice(v)),
        }
    }

    /// Consists of `quads`, each with its pass and shard.
    #[cfg(test)]
    pub fn of(quads: impl IntoIterator<Item = (RenderPass, u16, [CubeVertex; 4])>) -> Self {
        let mut builder = SpanBuilder::default();
        for (pass, shard, quad) in quads {
            builder.push_quad(pass, shard, quad);
        }
        let (vertices, spans) = builder.finish();
        Self {
            vertices: Vertices::Cubes(vertices),
            spans,
        }
    }
}

/// Groups quads by pass, shard and facing for one sub-chunk VBO upload.
#[derive(Default)]
pub(crate) struct SpanBuilder<V = TerrainVertex> {
    buckets: BTreeMap<(RenderPass, u16, u8), Bucket<V>>,
}

struct Bucket<V> {
    facing: Option<Facing>,
    vertices: Vec<V>,
}

impl<V: Corner> SpanBuilder<V> {
    pub(crate) fn push_quad(&mut self, pass: RenderPass, shard: u16, quad: [V; 4]) {
        let corners = || quad.map(|corner| corner.place());
        let facing = pass
            .leaves_out_backs()
            .then(|| Facing::of(corners()))
            .flatten();
        let bucket = self.buckets.entry((pass, shard, Facing::order(facing)));
        let bucket = bucket.or_insert(Bucket {
            facing,
            vertices: Vec::new(),
        });
        if let (Some(joined), Some(facing)) = (&mut bucket.facing, facing) {
            joined.join(facing);
        }
        bucket.vertices.extend_from_slice(&quad);
    }

    fn finish(self) -> (Vec<V>, Vec<DrawSpan>) {
        // Reuse the first bucket directly. A mesh with a single bucket needs no second vertex
        // allocation or bulk copy.
        let total_vertices: usize = self
            .buckets
            .values()
            .map(|bucket| bucket.vertices.len())
            .sum();
        let mut vertices = Vec::new();
        let mut spans = Vec::with_capacity(self.buckets.len());
        for ((pass, shard, _), bucket) in self.buckets {
            let first_quad = (vertices.len() / 4) as u32;
            let quad_count = (bucket.vertices.len() / 4) as u32;
            if vertices.is_empty() {
                vertices = bucket.vertices;
                vertices.reserve_exact(total_vertices - vertices.len());
            } else {
                vertices.extend_from_slice(&bucket.vertices);
            }
            spans.push(DrawSpan {
                pass,
                shard,
                facing: bucket.facing,
                first_quad,
                quad_count,
            });
        }
        (vertices, spans)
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
    if mesh.model_draw_refs().is_empty()
        && mesh.transparent_model_draw_refs().is_empty()
        && mesh.liquid_quads().is_empty()
    {
        let mut builder = SpanBuilder::<CubeVertex>::default();
        cubes::expand_cubes(
            chunk_origin,
            mesh,
            assets,
            atlas,
            biome,
            tints,
            &mut builder,
        );
        let (vertices, spans) = builder.finish();
        return ExpandedSubChunk {
            vertices: Vertices::Cubes(vertices),
            spans,
        };
    }

    let mut builder = SpanBuilder::<TerrainVertex>::default();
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
    let (vertices, spans) = builder.finish();
    ExpandedSubChunk {
        vertices: Vertices::Detailed(vertices),
        spans,
    }
}

/// Converts a block-space float coordinate inside a sub-chunk into 1/256 fixed-point `i16`.
pub(crate) fn pack_pos(v: f32) -> i16 {
    (v * 256.0)
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}
