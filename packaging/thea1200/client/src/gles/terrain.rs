//! OpenGL ES 3.0 terrain shader pipeline (zero SSBOs, zero base-vertex, zero texture views).

use super::WorldView;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use glow::HasContext as _;
use std::mem::offset_of;

/// Maximum quads drawn in one 16-bit indexed batch (keeps 0xffff unused for primitive restart).
pub const BATCH_QUADS: usize = u16::MAX as usize / 4;

/// Vertex flag: texture alpha masks the tint instead of controlling output alpha (grass sides).
pub const VERTEX_FLAG_OVERLAY_MASK: u8 = 1 << 0;
/// Vertex flag: alpha-test discard below 0.5 (leaves, grass, flowers, models).
pub const VERTEX_FLAG_ALPHA_CUTOUT: u8 = 1 << 1;
/// Vertex flag bit shift for 3-bit greedy source sub-grid exponent (`0..=7`).
pub const VERTEX_FLAG_GRID_SHIFT: u8 = 2;

/// Greedy cube corners and tile repeats are integral, including the far edge at 16.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct CubeVertex {
    pub position: [u8; 3],
    pub padding: u8,
    pub uv: [u8; 2],
    pub layer: u16,
    pub tint: [u8; 4],
    pub light_shade: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VertexFormat {
    Cubes,
    Detailed,
}

/// Mixed terrain vertex in sub-chunk fixed-point coordinates (1/256 block).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct TerrainVertex {
    /// Sub-chunk local position in 1/256 block units (`-128..+127.996` blocks).
    pub position: [i16; 3],
    /// Local texture array layer inside the bound shard.
    pub layer: u16,
    /// Texture coordinates (tiles/blocks for greedy quads, `[0..1]` for models and liquids).
    pub uv: [f32; 2],
    /// Gamma-space biome tint RGB and vertex alpha.
    pub tint: [u8; 4],
    /// `[block_light (0..15), sky_light (0..15), ao_face (0..255), flags]`.
    pub light_shade: [u8; 4],
}

const _: () = {
    assert!(size_of::<CubeVertex>() == 16);
    assert!(size_of::<TerrainVertex>() == 24);
    assert!(offset_of!(CubeVertex, layer) == offset_of!(TerrainVertex, layer));
};

impl From<CubeVertex> for TerrainVertex {
    fn from(v: CubeVertex) -> Self {
        Self {
            position: v.position.map(|p| i16::from(p) * 256),
            layer: v.layer,
            uv: v.uv.map(f32::from),
            tint: v.tint,
            light_shade: v.light_shade,
        }
    }
}

/// The passes that fill the depth buffer, in the order that wastes the least drawing.
pub const OPAQUE_PASSES: &[RenderPass] = &[
    RenderPass::Solid,
    RenderPass::Cutout,
    RenderPass::CutoutTwoSided,
];
/// Water, glass and ice, which whatever lies behind them has to precede.
pub const TRANSLUCENT_PASSES: &[RenderPass] = &[RenderPass::Blend];

/// Render pass order for sub-chunk draw spans.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RenderPass {
    Solid = 0,
    Cutout = 1,
    CutoutTwoSided = 2,
    Blend = 3,
}

impl RenderPass {
    /// Whether it draws only the fronts of quads.
    pub const fn leaves_out_backs(self) -> bool {
        matches!(self, Self::Solid | Self::Cutout)
    }
}

const VERT_SRC: &str = r#"#version 300 es
precision highp float;

uniform mat4 u_view_proj;
uniform vec4 u_chunk_offset;
uniform vec2 u_fog_range;

layout(location = 0) in vec3 a_pos;
layout(location = 1) in float a_layer;
layout(location = 2) in vec2 a_uv;
layout(location = 3) in vec4 a_tint;
layout(location = 4) in vec4 a_light_shade;

// The GPU keeps these in memory for every corner of a frame, hence half the precision.
out vec2 v_uv;
flat out mediump vec2 v_layer_flags;
out mediump vec4 v_tint;
/// Where the light is in the lightmap, the shade and the fog.
out mediump vec4 v_shade;

void main() {
    vec3 rel = a_pos * u_chunk_offset.w + u_chunk_offset.xyz;
    gl_Position = u_view_proj * vec4(rel, 1.0);
    v_uv = a_uv;
    v_layer_flags = vec2(a_layer, a_light_shade.w);
    v_tint = a_tint;
    float dist = length(rel);
    float fog = clamp((dist - u_fog_range.x) / max(u_fog_range.y - u_fog_range.x, 0.001), 0.0, 1.0);
    v_shade = vec4((a_light_shade.xy + vec2(0.5)) / 16.0, a_light_shade.z / 255.0, fog);
}
"#;

const FRAG_SRC: &str = r#"#version 300 es
precision highp float;
precision highp sampler2DArray;

uniform sampler2DArray u_textures;
uniform sampler2D u_lightmap;
uniform vec3 u_fog_color;

in vec2 v_uv;
flat in mediump vec2 v_layer_flags;
in mediump vec4 v_tint;
in mediump vec4 v_shade;

out vec4 o_color;

void main() {
    int flags = int(v_layer_flags.y + 0.5);
    int grid = (flags >> 2) & 7;
    vec2 uv = (grid != 0) ? (fract(v_uv) * exp2(-float(grid))) : v_uv;
    vec4 tex = texture(u_textures, vec3(uv, v_layer_flags.x));
    if ((flags & 2) != 0 && tex.a < 0.5) {
        discard;
    }
    bool overlay = (flags & 1) != 0;
    vec3 tint = overlay ? mix(vec3(1.0), v_tint.rgb, tex.a) : v_tint.rgb;
    float alpha = overlay ? 1.0 : (tex.a * v_tint.a);
    vec3 light = texture(u_lightmap, v_shade.xy).rgb;
    vec3 lit = tex.rgb * tint * v_shade.z * light;
    o_color = vec4(mix(lit, u_fog_color, v_shade.w), alpha);
}
"#;

/// Builds the static 16-bit quad index buffer shared by every terrain draw call.
pub fn quad_indices(quad_count: usize) -> Vec<u16> {
    (0..quad_count.min(BATCH_QUADS))
        .flat_map(|i| {
            let b = (i * 4) as u16;
            [b, b + 1, b + 2, b, b + 2, b + 3]
        })
        .collect()
}

/// Shared OpenGL ES 3.0 terrain shader program, VAO, and static 16-bit index buffer.
pub struct TerrainPipeline {
    program: glow::Program,
    vao: glow::VertexArray,
    indices: glow::Buffer,
    u_view_proj: glow::UniformLocation,
    u_chunk_offset: glow::UniformLocation,
    u_fog_range: glow::UniformLocation,
    u_fog_color: glow::UniformLocation,
}

impl TerrainPipeline {
    /// Compiles the GLES 3.0 terrain shaders and allocates the shared quad index buffer.
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: current GLES 3.0 context on the owning main thread.
        unsafe {
            let program = gl.create_program()?;
            for (kind, src) in [
                (glow::VERTEX_SHADER, VERT_SRC),
                (glow::FRAGMENT_SHADER, FRAG_SRC),
            ] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, src);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let log = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    gl.delete_program(program);
                    return Err(format!("terrain shader compile failed: {log}"));
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(format!("terrain shader link failed: {log}"));
            }
            gl.use_program(Some(program));
            let u_view_proj = gl
                .get_uniform_location(program, "u_view_proj")
                .ok_or("missing u_view_proj")?;
            let u_chunk_offset = gl
                .get_uniform_location(program, "u_chunk_offset")
                .ok_or("missing u_chunk_offset")?;
            let u_fog_range = gl
                .get_uniform_location(program, "u_fog_range")
                .ok_or("missing u_fog_range")?;
            let u_fog_color = gl
                .get_uniform_location(program, "u_fog_color")
                .ok_or("missing u_fog_color")?;
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_textures").as_ref(), 0);
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_lightmap").as_ref(), 1);

            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            let indices = gl.create_buffer()?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(indices));
            let index_data = quad_indices(BATCH_QUADS);
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                bytemuck::cast_slice(&index_data),
                glow::STATIC_DRAW,
            );
            for loc in 0..5 {
                gl.enable_vertex_attrib_array(loc);
            }
            let err = gl.get_error();
            if err != glow::NO_ERROR {
                return Err(format!("terrain pipeline init error: 0x{err:x}"));
            }
            Ok(Self {
                program,
                vao,
                indices,
                u_view_proj,
                u_chunk_offset,
                u_fog_range,
                u_fog_color,
            })
        }
    }

    /// Clear the default framebuffer before drawing terrain or the loading sky.
    pub fn clear_frame(&self, gl: &glow::Context, [w, h]: [i32; 2], sky: [f32; 3]) {
        // SAFETY: SDL owns the current GLES 3.0 framebuffer.
        unsafe {
            gl.viewport(0, 0, w, h);
            gl.clear_color(sky[0], sky[1], sky[2], 1.0);
            // glClear respects the write mask left by the last transparent pass.
            gl.depth_mask(true);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
    }

    /// Binds shared terrain pipeline state and the view's camera and fog uniforms.
    pub fn begin(&self, gl: &glow::Context, view: &WorldView) {
        let (fog_range, fog_color) = (view.fog_range, view.fog_color);
        // SAFETY: `self.program` and `self.vao` are live on the current GLES context.
        unsafe {
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.indices));
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_view_proj),
                false,
                &view.view_proj.to_cols_array(),
            );
            gl.uniform_2_f32(Some(&self.u_fog_range), fog_range[0], fog_range[1]);
            gl.uniform_3_f32(
                Some(&self.u_fog_color),
                fog_color[0],
                fog_color[1],
                fog_color[2],
            );
        }
    }

    /// Configures depth/cull/blend state for one terrain pass.
    pub fn begin_pass(&self, gl: &glow::Context, pass: RenderPass) {
        // SAFETY: valid GLES 3.0 state toggles on the active context.
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            if pass.leaves_out_backs() {
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::BACK);
            } else {
                gl.disable(glow::CULL_FACE);
            }
            match pass {
                RenderPass::Solid | RenderPass::Cutout | RenderPass::CutoutTwoSided => {
                    gl.disable(glow::BLEND);
                    gl.depth_mask(true);
                }
                RenderPass::Blend => {
                    gl.enable(glow::BLEND);
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                    gl.depth_mask(false);
                }
            }
        }
    }

    /// Sets the camera-relative sub-chunk origin before drawing spans from its VBO.
    pub fn set_chunk_offset(&self, gl: &glow::Context, offset: Vec3, format: VertexFormat) {
        let scale = match format {
            VertexFormat::Cubes => 1.0,
            VertexFormat::Detailed => 1.0 / 256.0,
        };
        // SAFETY: `self.program` is bound by `begin`.
        unsafe {
            gl.uniform_4_f32(
                Some(&self.u_chunk_offset),
                offset.x,
                offset.y,
                offset.z,
                scale,
            );
        }
    }

    /// Draws `quad_count` quads starting at `first_quad` from `vbo`, rebasing vertex attribute
    /// pointers per `BATCH_QUADS` slice so no `BASE_VERTEX` extension is needed.
    pub fn draw_span(
        &self,
        gl: &glow::Context,
        vbo: glow::Buffer,
        format: VertexFormat,
        first_quad: u32,
        quad_count: u32,
    ) {
        if quad_count == 0 {
            return;
        }
        let (stride, position_type, uv_type, uv, tint, light) = match format {
            VertexFormat::Cubes => (
                size_of::<CubeVertex>() as i32,
                glow::UNSIGNED_BYTE,
                glow::UNSIGNED_BYTE,
                offset_of!(CubeVertex, uv),
                offset_of!(CubeVertex, tint),
                offset_of!(CubeVertex, light_shade),
            ),
            VertexFormat::Detailed => (
                size_of::<TerrainVertex>() as i32,
                glow::SHORT,
                glow::FLOAT,
                offset_of!(TerrainVertex, uv),
                offset_of!(TerrainVertex, tint),
                offset_of!(TerrainVertex, light_shade),
            ),
        };
        // SAFETY: caller ensures `vbo` holds at least `(first_quad + quad_count) * 4` vertices.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let mut offset_quads = first_quad as usize;
            let end_quads = offset_quads + quad_count as usize;
            while offset_quads < end_quads {
                let batch = (end_quads - offset_quads).min(BATCH_QUADS);
                let base = (offset_quads * 4) as i32 * stride;
                gl.vertex_attrib_pointer_f32(0, 3, position_type, false, stride, base);
                gl.vertex_attrib_pointer_f32(
                    1,
                    1,
                    glow::UNSIGNED_SHORT,
                    false,
                    stride,
                    base + offset_of!(TerrainVertex, layer) as i32,
                );
                gl.vertex_attrib_pointer_f32(2, 2, uv_type, false, stride, base + uv as i32);
                gl.vertex_attrib_pointer_f32(
                    3,
                    4,
                    glow::UNSIGNED_BYTE,
                    true,
                    stride,
                    base + tint as i32,
                );
                gl.vertex_attrib_pointer_f32(
                    4,
                    4,
                    glow::UNSIGNED_BYTE,
                    false,
                    stride,
                    base + light as i32,
                );
                gl.draw_elements(glow::TRIANGLES, (batch * 6) as i32, glow::UNSIGNED_SHORT, 0);
                offset_quads += batch;
            }
        }
    }

    /// Reads the center RGBA pixel to verify non-clear rendering in `--smoke` mode.
    pub fn verify_center_pixel(
        &self,
        gl: &glow::Context,
        [w, h]: [i32; 2],
    ) -> Result<[u8; 4], String> {
        let mut pixel = [0u8; 4];
        // SAFETY: reads 1 RGBA8 pixel within the active drawable bounds.
        unsafe {
            gl.read_pixels(
                w / 2,
                h / 2,
                1,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixel)),
            );
            let err = gl.get_error();
            if err != glow::NO_ERROR {
                return Err(format!("GLES error during center readback: 0x{err:x}"));
            }
        }
        Ok(pixel)
    }

    pub fn destroy(self, gl: &glow::Context) {
        // SAFETY: releases pipeline objects once while context is live.
        unsafe {
            gl.delete_buffer(self.indices);
            gl.delete_vertex_array(self.vao);
            gl.use_program(None);
            gl.delete_program(self.program);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_index_buffer_respects_batch_limit_without_primitive_restart() {
        assert!(quad_indices(0).is_empty());
        assert_eq!(quad_indices(1), [0, 1, 2, 0, 2, 3]);
        let full = quad_indices(BATCH_QUADS + 5);
        assert_eq!(full.len(), BATCH_QUADS * 6);
        assert_eq!(full.into_iter().max(), Some((BATCH_QUADS * 4 - 1) as u16));
    }
}
