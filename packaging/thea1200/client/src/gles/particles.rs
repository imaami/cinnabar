//! Draws particles: small pictures that mostly face the camera.

use super::WorldView;
use super::textures::GpuTerrainTextures;
use super::ui::link_program;
use glow::HasContext as _;
use particles::{DrawLists, ParticleInstance, ParticleSystem};
use std::ops::Range;

/// Buffers used in turn, so that an upload never waits for the GPU to finish the last frame.
const INSTANCE_BUFFERS: usize = 4;

/// The corners of a particle, as a strip of two triangles.
const CORNERS: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]];

/// The fields of [`ParticleInstance`], each of four numbers, which follow the corner.
const FIELDS: Range<u32> = 1..7;

const VERTEX_SHADER: &str = r#"
uniform mat4 u_view_proj;
uniform vec3 u_camera;
uniform vec2 u_fog_range;
uniform sampler2D u_lightmap;
uniform vec2 u_half_texel;
layout(location = 0) in vec2 a_corner;
layout(location = 1) in vec4 a_center;
layout(location = 2) in vec4 a_axis_x;
layout(location = 3) in vec4 a_axis_y;
layout(location = 4) in vec4 a_uv;
layout(location = 5) in vec4 a_picture;
layout(location = 6) in vec4 a_color;

out vec2 v_uv;
flat out vec4 v_picture;
flat out vec4 v_color;
flat out int v_solid;
out float v_fog;

void main() {
    int bits = int(a_center.w);
    vec3 center = a_center.xyz - u_camera + vec3(a_axis_x.w, 0.0, a_axis_y.w);
    vec3 relative = center + a_axis_x.xyz * a_corner.x + a_axis_y.xyz * a_corner.y;
    gl_Position = u_view_proj * vec4(relative, 1.0);
    v_uv = a_uv.xy + vec2(0.5 + 0.5 * a_corner.x, 0.5 - 0.5 * a_corner.y) * a_uv.zw;
    v_picture = all(greaterThan(a_picture.zw, vec2(0.0)))
        ? vec4(a_picture.xy + u_half_texel, a_picture.xy + a_picture.zw - u_half_texel)
        : vec4(0.0, 0.0, 1.0, 1.0);
    vec3 light = vec3(1.0);
    if ((bits & LIT) != 0) {
        vec2 levels = vec2(float(bits & 15), float((bits >> 4) & 15));
        light = textureLod(u_lightmap, levels / 16.0, 0.0).rgb;
    }
    v_color = vec4(a_color.rgb * light, a_color.a);
    v_solid = bits & SOLID;
    v_fog = clamp((length(relative) - u_fog_range.x) / (u_fog_range.y - u_fog_range.x), 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
uniform sampler2D u_atlas;
uniform vec3 u_fog_color;

in vec2 v_uv;
flat in vec4 v_picture;
flat in vec4 v_color;
flat in int v_solid;
in float v_fog;
out vec4 o_color;

void main() {
    vec4 color = texture(u_atlas, clamp(v_uv, v_picture.xy, v_picture.zw));
    if (v_solid != 0) {
        if (color.a < 0.5) {
            discard;
        }
        o_color = vec4(mix(color.rgb * v_color.rgb, u_fog_color, v_fog), 1.0);
    } else {
        color *= v_color;
        o_color = vec4(color.rgb, color.a * (1.0 - v_fog));
    }
}
"#;

/// The pictures of all particles on the GPU.
struct Atlas {
    texture: glow::Texture,
    side: u32,
    /// The newest change that the texture has.
    changes: u64,
}

pub struct ParticleRenderer {
    program: glow::Program,
    u_view_proj: Option<glow::UniformLocation>,
    u_camera: Option<glow::UniformLocation>,
    u_fog_range: Option<glow::UniformLocation>,
    u_fog_color: Option<glow::UniformLocation>,
    u_half_texel: Option<glow::UniformLocation>,
    layout: glow::VertexArray,
    corners: glow::Buffer,
    buffers: [glow::Buffer; INSTANCE_BUFFERS],
    current: usize,
    atlas: Option<Atlas>,
    /// Which particles of the current buffer hide what is behind them, which let it through and
    /// which shine over it.
    solid: Range<usize>,
    blended: Range<usize>,
    shining: Range<usize>,
}

impl ParticleRenderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let header = format!(
            "#version 300 es
precision highp float;
const int LIT = {};
const int SOLID = {};
",
            ParticleInstance::packed_light(0, true, false) as i32,
            ParticleInstance::packed_light(0, false, true) as i32,
        );
        // SAFETY: the context is current; the corners are copied, and the layout describes them.
        unsafe {
            let program = link_program(
                gl,
                &format!("{header}{VERTEX_SHADER}"),
                &format!("{header}{FRAGMENT_SHADER}"),
            )?;
            gl.use_program(Some(program));
            for (name, unit) in [("u_atlas", 0), ("u_lightmap", 1)] {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit);
            }
            let layout = gl.create_vertex_array()?;
            let corners = gl.create_buffer()?;
            gl.bind_vertex_array(Some(layout));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            let bytes = bytemuck::cast_slice(&CORNERS);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            for location in FIELDS {
                gl.enable_vertex_attrib_array(location);
                gl.vertex_attrib_divisor(location, 1);
            }
            gl.bind_vertex_array(None);
            let uniform = |name| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                u_view_proj: uniform("u_view_proj"),
                u_camera: uniform("u_camera"),
                u_fog_range: uniform("u_fog_range"),
                u_fog_color: uniform("u_fog_color"),
                u_half_texel: uniform("u_half_texel"),
                layout,
                corners,
                buffers: [
                    gl.create_buffer()?,
                    gl.create_buffer()?,
                    gl.create_buffer()?,
                    gl.create_buffer()?,
                ],
                current: 0,
                atlas: None,
                solid: 0..0,
                blended: 0..0,
                shining: 0..0,
            })
        }
    }

    /// Takes over what a frame shows of `system`.
    pub fn update(
        &mut self,
        gl: &glow::Context,
        system: &mut ParticleSystem,
        shown: &DrawLists,
    ) -> Result<(), String> {
        let lists = [&shown.opaque, &shown.blend, &shown.add];
        let [solid, blended, shining] = lists.map(Vec::len);
        self.solid = 0..solid;
        self.blended = solid..solid + blended;
        self.shining = solid + blended..solid + blended + shining;
        // The pictures go to the GPU as the world starts, or the first particle would take longer.
        self.follow_atlas(gl, system)?;
        if self.shining.end == 0 {
            return Ok(());
        }
        self.current = (self.current + 1) % self.buffers.len();
        let size = size_of::<ParticleInstance>();
        // SAFETY: the context is current, and the lists fill the buffer's parts exactly.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffers[self.current]));
            let bytes = (self.shining.end * size) as i32;
            gl.buffer_data_size(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
            for (list, run) in lists
                .iter()
                .zip([&self.solid, &self.blended, &self.shining])
            {
                let start = (run.start * size) as i32;
                let bytes = bytemuck::cast_slice(list);
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, start, bytes);
            }
        }
        Ok(())
    }

    /// Uploads the pictures that `system` added since the last time.
    fn follow_atlas(
        &mut self,
        gl: &glow::Context,
        system: &mut ParticleSystem,
    ) -> Result<(), String> {
        let atlas = match &mut self.atlas {
            Some(atlas) => atlas,
            none => none.insert(upload(
                gl,
                system.atlas().side(),
                &system.take_atlas_base(),
            )?),
        };
        let changes = system.atlas().patch_seq();
        if atlas.changes == changes {
            return Ok(());
        }
        // SAFETY: the context is current, and every patch lies within the texture.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(atlas.texture));
            for patch in system.atlas().patches() {
                if patch.seq > atlas.changes {
                    gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        patch.x as i32,
                        patch.y as i32,
                        patch.width as i32,
                        patch.height as i32,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&patch.rgba8)),
                    );
                }
            }
        }
        atlas.changes = changes;
        Ok(())
    }

    /// Draws the particles that hide what is behind them.
    pub fn draw_solid(&self, gl: &glow::Context, textures: &GpuTerrainTextures, view: &WorldView) {
        if self.solid.is_empty() {
            return;
        }
        self.begin(gl, textures, view);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        self.draw_run(gl, &self.solid);
    }

    /// Draws the other particles, for which everything behind them must be there already.
    pub fn draw_translucent(
        &self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        view: &WorldView,
    ) {
        if self.blended.is_empty() && self.shining.is_empty() {
            return;
        }
        self.begin(gl, textures, view);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.draw_run(gl, &self.blended);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE);
            self.draw_run(gl, &self.shining);
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
        }
    }

    fn begin(&self, gl: &glow::Context, textures: &GpuTerrainTextures, view: &WorldView) {
        let Some(atlas) = &self.atlas else { return };
        textures.bind_lightmap(gl, 1);
        let half_texel = 0.5 / atlas.side as f32;
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.use_program(Some(self.program));
            let view_proj = view.view_proj.to_cols_array();
            gl.uniform_matrix_4_f32_slice(self.u_view_proj.as_ref(), false, &view_proj);
            gl.uniform_3_f32_slice(self.u_camera.as_ref(), &view.camera.to_array());
            gl.uniform_2_f32_slice(self.u_fog_range.as_ref(), &view.fog_range);
            gl.uniform_3_f32_slice(self.u_fog_color.as_ref(), &view.fog_color);
            gl.uniform_2_f32(self.u_half_texel.as_ref(), half_texel, half_texel);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(atlas.texture));
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE);
        }
    }

    fn draw_run(&self, gl: &glow::Context, run: &Range<usize>) {
        if run.is_empty() {
            return;
        }
        let stride = size_of::<ParticleInstance>() as i32;
        // SAFETY: the context is current, the fields make up an instance, and the buffer holds
        // all of `run`.
        unsafe {
            gl.bind_vertex_array(Some(self.layout));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buffers[self.current]));
            for (field, location) in (0..).zip(FIELDS) {
                let offset = run.start as i32 * stride + field * size_of::<[f32; 4]>() as i32;
                gl.vertex_attrib_pointer_f32(location, 4, glow::FLOAT, false, stride, offset);
            }
            let (corners, copies) = (CORNERS.len() as i32, run.len() as i32);
            gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, corners, copies);
            gl.bind_vertex_array(None);
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: deletes this renderer's own objects once, with the context current.
        unsafe {
            for buffer in self.buffers {
                gl.delete_buffer(buffer);
            }
            gl.delete_buffer(self.corners);
            gl.delete_vertex_array(self.layout);
            if let Some(atlas) = self.atlas.take() {
                gl.delete_texture(atlas.texture);
            }
            gl.delete_program(self.program);
        }
    }
}

// Each field of an instance is an attribute of four numbers.
const _: () = assert!(
    size_of::<ParticleInstance>() == (FIELDS.end - FIELDS.start) as usize * size_of::<[f32; 4]>()
);

fn upload(gl: &glow::Context, side: u32, pixels: &[u8]) -> Result<Atlas, String> {
    // SAFETY: the context is current, and the call copies a whole square of pixels.
    unsafe {
        let texture = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            side as i32,
            side as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(pixels)),
        );
        for (parameter, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
        }
        let error = gl.get_error();
        if error != glow::NO_ERROR {
            gl.delete_texture(texture);
            return Err(format!("GLES particle texture: 0x{error:x}"));
        }
        Ok(Atlas {
            texture,
            side,
            changes: 0,
        })
    }
}
