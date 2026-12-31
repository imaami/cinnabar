//! Resident sub-chunk VBO cache, frustum culling, VRAM budgeting and multi-pass GLES 3.0 drawing.

use crate::gles::terrain::{RenderPass, TerrainPipeline, VertexFormat};
use crate::gles::textures::GpuTerrainTextures;
use crate::mesh_expand::{DrawSpan, ExpandedSubChunk};
use glam::{Mat4, Vec3, Vec4};
use glow::HasContext as _;
use std::collections::HashMap;
use world::{SUB_CHUNK_SIDE, SubChunkKey};

/// Memory ceiling for uploaded terrain VBOs on low-RAM consoles (471 MiB total, 0 swap).
pub const LOW_MEMORY_VBO_BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// Higher cap on desktop hosts during local development.
pub const DESKTOP_VBO_BUDGET_BYTES: usize = 192 * 1024 * 1024;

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

/// Owns all resident GPU sub-chunk buffers and draws visible passes in GLES 3.0.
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

    /// Draws all frustum-visible resident sub-chunks in Solid -> Cutout -> Two-Sided -> Blend order.
    pub fn draw(
        &self,
        gl: &glow::Context,
        pipeline: &TerrainPipeline,
        textures: &GpuTerrainTextures,
        camera_pos: Vec3,
        view_proj_rel: Mat4,
        fog_range: [f32; 2],
        fog_color: [f32; 3],
    ) -> usize {
        let frustum = Frustum::from_view_proj(view_proj_rel);
        let side = SUB_CHUNK_SIDE as f32;
        let mut visible: Vec<(&GpuSubChunk, f32)> = self
            .chunks
            .values()
            .filter_map(|chunk| {
                let min = chunk.world_origin - camera_pos - Vec3::splat(1.0);
                let max = min + Vec3::splat(side + 2.0);
                frustum
                    .intersects_aabb(min, max)
                    .then(|| (chunk, (chunk.center - camera_pos).length_squared()))
            })
            .collect();

        // Front-to-back reduces overdraw on Mali-T720 tile-based early-Z during opaque passes.
        visible.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));

        pipeline.begin_frame(gl, view_proj_rel, fog_range, fog_color);
        textures.bind_lightmap(gl, 1);

        let mut draw_calls = 0usize;
        let mut bound_shard: Option<u16> = None;

        for pass in [
            RenderPass::Solid,
            RenderPass::Cutout,
            RenderPass::CutoutTwoSided,
            RenderPass::Blend,
        ] {
            let mut active = false;
            for i in 0..visible.len() {
                // Transparent surfaces composite from back to front.
                let index = if pass == RenderPass::Blend {
                    visible.len() - 1 - i
                } else {
                    i
                };
                let (chunk, _) = visible[index];
                let mut offset_set = false;
                for span in &chunk.spans {
                    if span.pass != pass {
                        continue;
                    }
                    if !active {
                        pipeline.begin_pass(gl, pass);
                        active = true;
                    }
                    if !offset_set {
                        pipeline.set_chunk_offset(
                            gl,
                            chunk.world_origin - camera_pos,
                            chunk.format,
                        );
                        offset_set = true;
                    }
                    if bound_shard != Some(span.shard) {
                        textures.bind_shard(gl, 0, span.shard);
                        bound_shard = Some(span.shard);
                    }
                    pipeline.draw_span(
                        gl,
                        chunk.vbo,
                        chunk.format,
                        span.first_quad,
                        span.quad_count,
                    );
                    draw_calls += 1;
                }
            }
        }
        // Depth is transient. Let tile GPUs discard it before presenting color.
        // SAFETY: SDL uses the default GLES 3.0 framebuffer, and no later pass reads depth.
        unsafe { gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::DEPTH]) };
        draw_calls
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
