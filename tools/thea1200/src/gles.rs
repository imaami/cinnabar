//! GLES 2.0 path. Only indexed triangles, ordinary vertex attributes and one texture.

use crate::geometry::{BATCH, Vertex, indices};
use glam::Mat4;
use glow::{Context, HasContext as _};
use std::mem::offset_of;

const VERT: &str = r#"#version 100
uniform mat4 view;
attribute vec3 position;
attribute vec2 uv;
attribute vec4 tint;
varying mediump vec2 texcoord;
varying lowp vec4 color;
void main() {
    gl_Position = view * vec4(position, 1.);
    color = tint;
    texcoord = uv;
}"#;

const FRAG: &str = r#"#version 100
precision mediump float;
uniform sampler2D tile;
varying mediump vec2 texcoord;
varying lowp vec4 color;
void main() { gl_FragColor = color * texture2D(tile, texcoord); }
"#;

pub struct Pipeline<'a> {
    gl: &'a Context,
    view: glow::UniformLocation,
    program: glow::Program,
    vertices: glow::Buffer,
    elements: glow::Buffer,
    texture: glow::Texture,
    quads: usize,
}

impl<'a> Pipeline<'a> {
    /// Set up a single current context. Initialization errors tear down the whole window.
    pub fn new(gl: &'a Context, [w, h]: [i32; 2]) -> Result<Self, String> {
        // SAFETY: the live context is current, and each upload borrows the complete source slice.
        unsafe {
            let program = gl.create_program()?;
            for (kind, source) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, FRAG)] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    return Err(gl.get_shader_info_log(shader));
                }
                gl.attach_shader(program, shader);
                gl.delete_shader(shader);
            }
            for (index, name) in ["position", "uv", "tint"].into_iter().enumerate() {
                gl.bind_attrib_location(program, index as u32, name);
                gl.enable_vertex_attrib_array(index as u32);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(gl.get_program_info_log(program));
            }
            gl.use_program(Some(program));
            let view = gl
                .get_uniform_location(program, "view")
                .ok_or("Missing matrix")?;
            gl.uniform_1_i32(gl.get_uniform_location(program, "tile").as_ref(), 0);

            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for param in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, param, glow::NEAREST as i32);
            }
            let tile: [[u8; 4]; 64] = std::array::from_fn(|i| {
                let v = if i % 8 == 0 || i < 8 { 214 } else { 255 };
                [v, v, v, 255]
            });
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                8,
                8,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&tile))),
            );

            let vertices = gl.create_buffer()?;
            let elements = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(elements));
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                bytemuck::cast_slice(&indices(BATCH)),
                glow::STATIC_DRAW,
            );
            gl.viewport(0, 0, w, h);
            gl.enable(glow::CULL_FACE);
            gl.enable(glow::DEPTH_TEST);
            gl.clear_color(0.06, 0.09, 0.17, 1.0);
            Ok(Self {
                gl,
                view,
                program,
                texture,
                vertices,
                elements,
                quads: 0,
            })
        }
    }

    /// Replace the VBO once per scene. No per-frame geometry uploads.
    pub fn upload(&mut self, data: &[Vertex]) -> Result<(), String> {
        if data.is_empty() || !data.len().is_multiple_of(4) || size_of_val(data) > i32::MAX as usize
        {
            return Err("Invalid vertex count".into());
        }
        // SAFETY: Vertex is Pod. The current context still owns the bound array buffer.
        unsafe {
            self.gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(data),
                glow::STATIC_DRAW,
            );
        }
        self.quads = data.len() / 4;
        self.check()
    }

    /// Rebase vertex attributes per batch so no base-vertex or 32-bit index extension is needed.
    pub fn draw(&self, matrix: Mat4) {
        let gl = self.gl;
        let stride = size_of::<Vertex>() as i32;
        // SAFETY: upload checked byte offsets fit i32. Each draw uses at most BATCH complete quads.
        unsafe {
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.uniform_matrix_4_f32_slice(Some(&self.view), false, &matrix.to_cols_array());
            for first in (0..self.quads).step_by(BATCH) {
                let base = first as i32 * 4 * stride;
                let attr = |i, n, ty, norm, offset: usize| {
                    gl.vertex_attrib_pointer_f32(i, n, ty, norm, stride, base + offset as i32);
                };
                attr(0, 3, glow::SHORT, false, offset_of!(Vertex, position));
                attr(1, 2, glow::UNSIGNED_BYTE, false, offset_of!(Vertex, uv));
                attr(2, 4, glow::UNSIGNED_BYTE, true, offset_of!(Vertex, color));
                let n = (self.quads - first).min(BATCH);
                gl.draw_elements(glow::TRIANGLES, (n * 6) as i32, glow::UNSIGNED_SHORT, 0);
            }
        }
    }

    /// Reject a clear-only buffer or an unrendered center on the first frame.
    pub fn verify(&self, [w, h]: [i32; 2]) -> Result<(), String> {
        let mut pixel = [0; 4];
        // SAFETY: a single RGBA8 pixel fits the destination and the current drawable.
        unsafe {
            let dst = glow::PixelPackData::Slice(Some(&mut pixel));
            self.gl
                .read_pixels(w / 2, h / 2, 1, 1, glow::RGBA, glow::UNSIGNED_BYTE, dst);
        }
        self.check()?;
        if pixel[..3].iter().all(|&channel| channel < 60) {
            return Err(format!("Center pixel did not show the relief: {pixel:?}"));
        }
        Ok(())
    }

    /// Detect allocation or GL errors outside the timed draw loop.
    pub fn check(&self) -> Result<(), String> {
        // SAFETY: queried on the owning thread before context destruction.
        match unsafe { self.gl.get_error() } {
            glow::NO_ERROR => Ok(()),
            e => Err(format!("GLES error 0x{e:x}")),
        }
    }
}

impl Drop for Pipeline<'_> {
    fn drop(&mut self) {
        // SAFETY: the resources are private and dropped while the window context is live.
        unsafe {
            self.gl.delete_buffer(self.vertices);
            self.gl.delete_buffer(self.elements);
            self.gl.delete_texture(self.texture);
            self.gl.use_program(None);
            self.gl.delete_program(self.program);
        }
    }
}
