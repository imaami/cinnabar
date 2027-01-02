//! Resident sub-chunk VBO cache, frustum culling, VRAM budgeting and multi-pass GLES 3.0 drawing.

use crate::gles::WorldView;
use crate::gles::terrain::{RenderPass, TerrainPipeline, VertexFormat};
use crate::gles::textures::GpuTerrainTextures;
use crate::mesh_expand::{DrawSpan, ExpandedSubChunk};
use chunk_pipeline::CaveVisibleSet;
use glam::{Mat4, Vec3, Vec4};
use glow::HasContext as _;
use std::collections::HashMap;
use world::{SUB_CHUNK_SIDE, SubChunkKey};

/// Memory ceiling for uploaded terrain VBOs on low-RAM consoles (471 MiB total, 0 swap).
pub const LOW_MEMORY_VBO_BUDGET_BYTES: usize = 32 * 1024 * 1024;
/// Higher cap on desktop hosts during local development.
pub const DESKTOP_VBO_BUDGET_BYTES: usize = 192 * 1024 * 1024;

/// So many quads that show their back may be drawn with the others, which saves a draw call.
const WASTED_QUADS: u32 = 64;

struct GpuSubChunk {
    vbo: glow::Buffer,
    format: VertexFormat,
    spans: Vec<DrawSpan>,
    bytes: usize,
    world_origin: Vec3,
    center: Vec3,
}

/// Six normalized clip-space frustum planes extracted from a column-major view-projection matrix.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    pub fn from_view_proj(vp: Mat4) -> Self {
        let r0 = vp.row(0);
        let r1 = vp.row(1);
        let r2 = vp.row(2);
        let r3 = vp.row(3);
        let raw = [
            r3 + r0, // Left
            r3 - r0, // Right
            r3 + r1, // Bottom
            r3 - r1, // Top
            r3 + r2, // Near
            r3 - r2, // Far
        ];
        Self {
            planes: raw.map(|p| {
                let len = p.truncate().length();
                if len > 1e-6 { p / len } else { p }
            }),
        }
    }

    /// Tests a camera-relative axis-aligned bounding box `[min, max]` against all six planes.
    pub fn intersects_aabb(&self, min: Vec3, max: Vec3) -> bool {
        for plane in self.planes {
            let p = Vec3::new(
                if plane.x >= 0.0 { max.x } else { min.x },
                if plane.y >= 0.0 { max.y } else { min.y },
                if plane.z >= 0.0 { max.z } else { min.z },
            );
            if plane.truncate().dot(p) + plane.w < 0.0 {
                return false;
            }
        }
        true
    }
}

/// Quads of one sub-chunk that follow each other.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Batch {
    shard: u16,
    first_quad: u32,
    quad_count: u32,
}

/// What to draw in `pass` for an eye at `eye`, in blocks of the sub-chunk that consists of `spans`.
fn batches(spans: &[DrawSpan], pass: RenderPass, eye: Vec3) -> impl Iterator<Item = Batch> {
    let shows_front = move |span: &&DrawSpan| {
        span.pass == pass && span.facing.is_none_or(|facing| facing.seen_from(eye))
    };
    let mut spans = spans.iter().filter(shows_front).peekable();
    std::iter::from_fn(move || {
        let first = spans.next()?;
        let mut batch = Batch {
            shard: first.shard,
            first_quad: first.first_quad,
            quad_count: first.quad_count,
        };
        while let Some(next) = spans.next_if(|next| {
            let end = batch.first_quad + batch.quad_count;
            next.shard == batch.shard && next.first_quad - end <= WASTED_QUADS
        }) {
            batch.quad_count = next.first_quad + next.quad_count - batch.first_quad;
        }
        Some(batch)
    })
}

/// How much work the GPU got.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drawn {
    pub calls: usize,
    pub quads: usize,
}

impl std::ops::AddAssign for Drawn {
    fn add_assign(&mut self, other: Self) {
        self.calls += other.calls;
        self.quads += other.quads;
    }
}

/// The sub-chunks in view, nearest first.
pub struct VisibleTerrain<'a> {
    view: WorldView,
    chunks: Vec<(&'a GpuSubChunk, f32)>,
}

impl VisibleTerrain<'_> {
    /// Draws `passes`.
    pub fn draw(
        &self,
        gl: &glow::Context,
        pipeline: &TerrainPipeline,
        textures: &GpuTerrainTextures,
        passes: &[RenderPass],
    ) -> Drawn {
        pipeline.begin(gl, &self.view);
        textures.bind_lightmap(gl, 1);

        let mut drawn = Drawn::default();
        let mut bound_shard: Option<u16> = None;

        for &pass in passes {
            let mut active = false;
            for i in 0..self.chunks.len() {
                // Transparent surfaces composite from back to front.
                let index = if pass == RenderPass::Blend {
                    self.chunks.len() - 1 - i
                } else {
                    i
                };
                let (chunk, _) = self.chunks[index];
                let eye = self.view.camera - chunk.world_origin;
                let mut offset_set = false;
                for batch in batches(&chunk.spans, pass, eye) {
                    if !active {
                        pipeline.begin_pass(gl, pass);
                        active = true;
                    }
                    if !offset_set {
                        pipeline.set_chunk_offset(gl, -eye, chunk.format);
                        offset_set = true;
                    }
                    if bound_shard != Some(batch.shard) {
                        textures.bind_shard(gl, 0, batch.shard);
                        bound_shard = Some(batch.shard);
                    }
                    pipeline.draw_span(
                        gl,
                        chunk.vbo,
                        chunk.format,
                        batch.first_quad,
                        batch.quad_count,
                    );
                    drawn += Drawn {
                        calls: 1,
                        quads: batch.quad_count as usize,
                    };
                }
            }
        }
        drawn
    }
}

/// Owns all resident GPU sub-chunk buffers and finds the visible ones.
pub struct WorldRenderer {
    chunks: HashMap<SubChunkKey, GpuSubChunk>,
    total_vbo_bytes: usize,
    vbo_budget_bytes: usize,
}

impl WorldRenderer {
    pub fn new(vbo_budget_bytes: usize) -> Self {
        Self {
            chunks: HashMap::new(),
            total_vbo_bytes: 0,
            vbo_budget_bytes,
        }
    }

    pub fn resident_sub_chunks(&self) -> usize {
        self.chunks.len()
    }

    pub fn total_vbo_bytes(&self) -> usize {
        self.total_vbo_bytes
    }

    /// Replaces or deletes the GPU VBO for `key`, evicting the farthest sub-chunks if over budget.
    pub fn upsert(
        &mut self,
        gl: &glow::Context,
        key: SubChunkKey,
        expanded: ExpandedSubChunk,
        camera_pos: Vec3,
    ) -> Result<(), String> {
        let (format, data) = expanded.upload_data();
        let bytes = data.len();
        if bytes > self.vbo_budget_bytes {
            return Err(format!(
                "sub-chunk {key:?} needs {bytes} bytes, over the VBO budget"
            ));
        }
        self.remove(gl, key);
        if data.is_empty() {
            return Ok(());
        }
        self.evict_to_fit(gl, bytes, camera_pos);
        // SAFETY: the upload slice is derived from a Pod vertex vector and GLES is current.
        let vbo = unsafe {
            let buf = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buf));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, data, glow::STATIC_DRAW);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                gl.delete_buffer(buf);
                return Err(format!(
                    "GLES VBO upload for {key:?} ({bytes} bytes): 0x{error:x}"
                ));
            }
            buf
        };
        let side = SUB_CHUNK_SIDE as f32;
        let world_origin = Vec3::new(
            key.x as f32 * side,
            key.y as f32 * side,
            key.z as f32 * side,
        );
        self.chunks.insert(
            key,
            GpuSubChunk {
                vbo,
                format,
                spans: expanded.spans,
                bytes,
                world_origin,
                center: world_origin + Vec3::splat(side * 0.5),
            },
        );
        self.total_vbo_bytes += bytes;
        Ok(())
    }

    /// Frees the GPU VBO for `key`, if resident.
    pub fn remove(&mut self, gl: &glow::Context, key: SubChunkKey) {
        if let Some(chunk) = self.chunks.remove(&key) {
            self.total_vbo_bytes = self.total_vbo_bytes.saturating_sub(chunk.bytes);
            // SAFETY: `chunk.vbo` was allocated on this live GLES context.
            unsafe {
                gl.delete_buffer(chunk.vbo);
            }
        }
    }

    /// Drops every resident chunk buffer (e.g., on dimension change or shutdown).
    pub fn clear(&mut self, gl: &glow::Context) {
        for (_, chunk) in self.chunks.drain() {
            // SAFETY: each VBO belongs to this live context.
            unsafe {
                gl.delete_buffer(chunk.vbo);
            }
        }
        self.total_vbo_bytes = 0;
    }

    /// The resident sub-chunks that `view` can see within `reach` blocks. Only those `in_sight`
    /// have nothing solid in front of them, if that is known.
    pub fn visible(
        &self,
        view: WorldView,
        reach: f32,
        in_sight: Option<&CaveVisibleSet>,
    ) -> VisibleTerrain<'_> {
        let frustum = Frustum::from_view_proj(view.view_proj);
        let side = SUB_CHUNK_SIDE as f32;
        let mut chunks: Vec<(&GpuSubChunk, f32)> = self
            .chunks
            .iter()
            .filter(|(key, _)| in_sight.is_none_or(|in_sight| in_sight.contains(key)))
            .filter_map(|(_, chunk)| {
                let min = chunk.world_origin - view.camera - Vec3::splat(1.0);
                let max = min + Vec3::splat(side + 2.0);
                let nearest = Vec3::ZERO.clamp(min, max);
                (nearest.length() < reach && frustum.intersects_aabb(min, max))
                    .then(|| (chunk, (chunk.center - view.camera).length_squared()))
            })
            .collect();

        // Front-to-back reduces overdraw on Mali-T720 tile-based early-Z during opaque passes.
        chunks.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        VisibleTerrain { view, chunks }
    }

    fn evict_to_fit(&mut self, gl: &glow::Context, incoming: usize, camera_pos: Vec3) {
        while self.total_vbo_bytes.saturating_add(incoming) > self.vbo_budget_bytes
            && !self.chunks.is_empty()
        {
            let Some((&farthest, _)) = self.chunks.iter().max_by(|a, b| {
                (a.1.center - camera_pos)
                    .length_squared()
                    .total_cmp(&(b.1.center - camera_pos).length_squared())
            }) else {
                break;
            };
            self.remove(gl, farthest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gles::fake;
    use crate::gles::terrain::CubeVertex;

    /// Numbers that look random but are the same in every run.
    struct Dice(u32);

    impl Dice {
        fn below(&mut self, sides: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 % sides
        }

        /// Each coordinate is a whole number below `sides`.
        fn place(&mut self, sides: u32) -> Vec3 {
            Vec3::from_array([(); 3].map(|()| self.below(sides) as f32))
        }

        /// A flat quad somewhere in a sub-chunk, which shows its front to either side.
        fn quad(&mut self) -> [Vec3; 4] {
            let corner = self.place(16);
            let axis = self.below(3) as usize;
            let (mut u, mut v) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
            if self.below(2) == 0 {
                std::mem::swap(&mut u, &mut v);
            }
            [corner, corner + u, corner + u + v, corner + v]
        }
    }

    fn vertices(corners: [Vec3; 4]) -> [CubeVertex; 4] {
        corners.map(|corner| CubeVertex {
            position: corner.to_array().map(|at| at as u8),
            ..Default::default()
        })
    }

    /// How often `batches` draws each of `quads` for `eye`, all with their own texture.
    fn times_drawn(spans: &[DrawSpan], pass: RenderPass, eye: Vec3, quads: usize) -> Vec<u32> {
        let mut times = vec![0; quads];
        for batch in batches(spans, pass, eye) {
            let first = batch.first_quad as usize;
            let end = batch.first_quad + batch.quad_count;
            for span in spans {
                let apart =
                    span.first_quad >= end || span.first_quad + span.quad_count <= batch.first_quad;
                assert!(apart || (span.pass, span.shard) == (pass, batch.shard));
            }
            for quad in &mut times[first..first + batch.quad_count as usize] {
                *quad += 1;
            }
        }
        times
    }

    #[test]
    fn every_front_that_an_eye_sees_is_drawn_once() {
        const PASSES: [RenderPass; 4] = [
            RenderPass::Solid,
            RenderPass::Cutout,
            RenderPass::CutoutTwoSided,
            RenderPass::Blend,
        ];
        let mut dice = Dice(7);
        for _ in 0..50 {
            let mut quad = || {
                let pass = PASSES[dice.below(4) as usize];
                (pass, dice.below(2) as u16, dice.quad())
            };
            let quads: Vec<_> = (0..300).map(|_| quad()).collect();
            let chunk = ExpandedSubChunk::of(
                quads
                    .iter()
                    .map(|&(pass, shard, quad)| (pass, shard, vertices(quad))),
            );
            let (_, bytes) = chunk.upload_data();
            let uploaded: &[CubeVertex] = bytemuck::cast_slice(bytes);
            for _ in 0..20 {
                let eye = dice.place(480) / 10.0 - Vec3::splat(16.0);
                for pass in PASSES {
                    let times = times_drawn(&chunk.spans, pass, eye, quads.len());
                    assert!(times.iter().all(|times| *times <= 1));
                    let shown = |[a, b, c, _]: [Vec3; 4]| {
                        !pass.leaves_out_backs() || (b - a).cross(c - a).dot(eye - a) > 0.0
                    };
                    for &(_, _, quad) in quads
                        .iter()
                        .filter(|(of_pass, _, quad)| *of_pass == pass && shown(*quad))
                    {
                        // Equal quads may take each other's place.
                        let corners = vertices(quad);
                        let mut places = uploaded.chunks(4).zip(&times);
                        assert!(places.any(|(place, times)| *times == 1 && place == corners));
                    }
                }
            }
        }
    }

    #[test]
    fn hidden_sides_are_left_out_unless_that_takes_many_calls() {
        // A block in the middle of the sub-chunk, each side of which consists of `quads`.
        let block = |quads: usize| {
            let sides = (0..3).flat_map(|axis| {
                let (u, v) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
                let (near, far) = (Vec3::splat(8.0), Vec3::splat(8.0) + Vec3::AXES[axis]);
                [
                    [near, near + v, near + u + v, near + u],
                    [far, far + u, far + u + v, far + v],
                ]
            });
            let quads = sides.flat_map(|side| std::iter::repeat_n(vertices(side), quads));
            ExpandedSubChunk::of(quads.map(|quad| (RenderPass::Solid, 0, quad))).spans
        };
        let drawn = |quads: usize, eye: Vec3| {
            let spans = block(quads);
            let calls = batches(&spans, RenderPass::Solid, eye).count();
            let times = times_drawn(&spans, RenderPass::Solid, eye, quads * 6);
            (calls, times.iter().sum::<u32>() as usize)
        };
        for corner in 0..8 {
            let side = |bit: usize| if corner & bit == 0 { -20.0 } else { 40.0 };
            let eye = Vec3::new(side(1), side(2), side(4));
            let (calls, quads) = drawn(1_000, eye);
            assert_eq!(quads, 3_000, "{eye}");
            assert!(calls <= 3, "{eye}: {calls} calls");
            let (calls, quads) = drawn(2, eye);
            assert_eq!(calls, 1, "{eye}");
            assert!((6..=12).contains(&quads), "{eye}: {quads} quads");
        }
    }

    #[test]
    fn only_land_in_view_and_in_sight_is_drawn() {
        let gl = fake::context();
        let mut renderer = WorldRenderer::new(LOW_MEMORY_VBO_BUDGET_BYTES);
        let quad = vertices([Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y]);
        for x in [3, -1, 1, 0, 2] {
            let chunk = ExpandedSubChunk::of([(RenderPass::Solid, 0, quad)]);
            renderer
                .upsert(&gl, SubChunkKey::new(0, x, 0, 0), chunk, Vec3::ZERO)
                .unwrap();
        }
        let proj = glam::camera::rh::proj::opengl::perspective(1.0, 1.0, 0.1, 500.0);
        let view = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::X, Vec3::Y);
        let view = WorldView {
            camera: Vec3::splat(8.0),
            view_proj: proj * view,
            fog_range: [20.0, 60.0],
            fog_color: [0.0; 3],
        };
        let places = |reach, in_sight| {
            let seen = renderer.visible(view, reach, in_sight);
            let places = seen.chunks.iter().map(|(chunk, _)| chunk.world_origin.x);
            places.collect::<Vec<_>>()
        };
        assert_eq!(places(f32::INFINITY, None), [0.0, 16.0, 32.0, 48.0]);
        // The last one begins 40 blocks away, and a plant in it may reach out of it a little.
        assert_eq!(places(38.9, None), [0.0, 16.0, 32.0]);
        assert_eq!(places(39.1, None), [0.0, 16.0, 32.0, 48.0]);
        let nothing = CaveVisibleSet::default();
        assert!(places(f32::INFINITY, Some(&nothing)).is_empty());
    }

    #[test]
    fn frustum_accepts_box_ahead_and_rejects_box_behind_camera() {
        let proj = glam::camera::rh::proj::opengl::perspective(
            std::f32::consts::FRAC_PI_2,
            16.0 / 9.0,
            0.1,
            200.0,
        );
        let view = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let frustum = Frustum::from_view_proj(proj * view);
        assert!(frustum.intersects_aabb(Vec3::new(-4.0, -4.0, -24.0), Vec3::new(4.0, 4.0, -8.0)));
        assert!(!frustum.intersects_aabb(Vec3::new(-4.0, -4.0, 8.0), Vec3::new(4.0, 4.0, 24.0)));
    }
}
