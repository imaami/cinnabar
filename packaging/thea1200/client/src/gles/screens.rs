//! Draws the screens that the shared UI crates lay out.

use super::ui::link_program;
use glow::HasContext as _;
use render_model::{
    ActorGlint, UI_BLEND_ALPHA, UI_STYLE_GLINT, UI_STYLE_RADIAL_GRADIENT, UiRenderInput,
    UiRenderVertex, UiTextureFormat, UiTexturePage,
};
use std::mem::offset_of;

/// Buffer sets used in turn, so that an upload never waits for the GPU to finish the last frame.
const RING_SLOTS: usize = 3;

/// How textures are filtered, and what lies past their edges.
const PAGE_SAMPLING: [u32; 2] = [glow::NEAREST, glow::CLAMP_TO_EDGE];
const GLINT_SAMPLING: [u32; 2] = [glow::LINEAR, glow::REPEAT];

const VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;

uniform vec2 u_viewport;
uniform vec2 u_page_size;
layout(location = 0) in vec4 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
layout(location = 3) in uint a_style;
layout(location = 4) in vec4 a_overlay;

out vec2 v_uv;
out vec4 v_color;
out vec2 v_pixel;
flat out float v_glint;
flat out float v_gradient;
flat out vec4 v_edge;

void main() {
    gl_Position = vec4(
        a_position.x / u_viewport.x * 2.0 - a_position.w,
        a_position.w - a_position.y / u_viewport.y * 2.0,
        0.0,
        a_position.w
    );
    v_gradient = (a_style & STYLE_RADIAL_GRADIENT) != 0u ? 1.0 : 0.0;
    v_uv = v_gradient > 0.5 ? a_uv : a_uv / u_page_size;
    v_color = a_color;
    v_edge = a_overlay;
    v_pixel = a_position.xy / a_position.w;
    v_glint = (a_style & STYLE_GLINT) != 0u ? 1.0 : 0.0;
}
"#;

/// The plain, shimmering and gradient paths of the desktop's `shade_ui`, in the same sRGB-encoded
/// space.
const FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;

uniform sampler2D u_page;
uniform sampler2D u_glint;
uniform float u_coverage;
uniform float u_seconds;

in vec2 v_uv;
in vec4 v_color;
in vec2 v_pixel;
flat in float v_glint;
flat in float v_gradient;
flat in vec4 v_edge;
out vec4 o_color;

vec3 glint(vec2 pixel) {
    vec2 a = vec2(pixel.x * 0.96 + pixel.y * 0.28, -pixel.x * 0.28 + pixel.y * 0.96) / 96.0
        - vec2(u_seconds * 0.33, 0.0);
    vec2 b = vec2(pixel.x * 0.5 - pixel.y * 0.87, pixel.x * 0.87 + pixel.y * 0.5) / 80.0
        + vec2(u_seconds * 0.21, 0.0);
    vec4 first = texture(u_glint, a);
    vec4 second = texture(u_glint, b);
    return (first.rgb * first.a + second.rgb * second.a) * GLINT_TINT * 0.55;
}

void main() {
    vec4 texel = texture(u_page, v_uv);
    texel = mix(texel, vec4(1.0, 1.0, 1.0, texel.r), u_coverage);
    float alpha = texel.a * v_color.a;
    vec3 color = texel.rgb * v_color.rgb * alpha;
    if (v_glint > 0.5) {
        color += glint(v_pixel) * alpha;
    }
    o_color = vec4(color, alpha);
    if (v_gradient > 0.5) {
        vec4 middle = vec4(v_color.rgb, 1.0) * v_color.a;
        vec4 edge = vec4(v_edge.rgb, 1.0) * v_edge.a;
        o_color = mix(middle, edge, min(length(v_uv), 1.0));
    }
}
"#;

struct Buffers {
    layout: glow::VertexArray,
    vertices: glow::Buffer,
    indices: glow::Buffer,
}

/// A page on the GPU and the pixels it holds.
struct Page {
    identity: [u8; 32],
    texture: glow::Texture,
}

/// Draws one laid-out screen at a time, keeping its pages and geometry until they change.
pub struct ScreenPainter {
    program: glow::Program,
    viewport: Option<glow::UniformLocation>,
    page_size: Option<glow::UniformLocation>,
    coverage: Option<glow::UniformLocation>,
    seconds: Option<glow::UniformLocation>,
    ring: Vec<Buffers>,
    slot: usize,
    /// The frame whose geometry `slot` holds.
    revision: Option<u64>,
    /// The uploaded pages, at their place in the frame's list.
    pages: Vec<Option<Page>>,
    glint: Option<Page>,
}

impl ScreenPainter {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let [red, green, blue] = ActorGlint::TINT_RGB;
        let vertex = VERTEX_SHADER
            .replace("STYLE_GLINT", &format!("{UI_STYLE_GLINT}u"))
            .replace(
                "STYLE_RADIAL_GRADIENT",
                &format!("{UI_STYLE_RADIAL_GRADIENT}u"),
            );
        let fragment =
            FRAGMENT_SHADER.replace("GLINT_TINT", &format!("vec3({red:?}, {green:?}, {blue:?})"));
        // SAFETY: the caller made the OpenGL ES 3.0 context current on this thread.
        unsafe {
            let program = link_program(gl, &vertex, &fragment)?;
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_page").as_ref(), 0);
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_glint").as_ref(), 1);
            let ring = (0..RING_SLOTS)
                .map(|_| Buffers::new(gl))
                .collect::<Result<_, _>>()?;
            Ok(Self {
                program,
                viewport: gl.get_uniform_location(program, "u_viewport"),
                page_size: gl.get_uniform_location(program, "u_page_size"),
                coverage: gl.get_uniform_location(program, "u_coverage"),
                seconds: gl.get_uniform_location(program, "u_seconds"),
                ring,
                slot: 0,
                revision: None,
                pages: Vec::new(),
                glint: None,
            })
        }
    }

    /// Draws `frame` over the world. `glint` is the shimmer of enchanted items, moving with
    /// `seconds`.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        frame: &UiRenderInput,
        glint: Option<&UiTexturePage>,
        seconds: f32,
    ) -> Result<(), String> {
        self.upload(gl, frame, glint)?;
        let [width, height] = frame.viewport_size;
        let buffers = &self.ring[self.slot];
        // SAFETY: the context is current, and the layout, buffers and textures are this painter's.
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.enable(glow::SCISSOR_TEST);
            gl.use_program(Some(self.program));
            gl.uniform_2_f32(self.viewport.as_ref(), width as f32, height as f32);
            gl.uniform_1_f32(self.seconds.as_ref(), seconds % 3600.0);
            gl.bind_vertex_array(Some(buffers.layout));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(
                glow::TEXTURE_2D,
                self.glint.as_ref().map(|page| page.texture),
            );
            gl.active_texture(glow::TEXTURE0);
            let mut bound = None;
            for batch in frame.batches.iter() {
                let index = batch.texture_page as usize;
                if batch.blend_mode != UI_BLEND_ALPHA {
                    continue;
                }
                if bound != Some(index) {
                    let Some(page) = self.pages.get(index).and_then(Option::as_ref) else {
                        continue;
                    };
                    let source = &frame.textures.pages()[index];
                    let [width, height] = source.dimensions();
                    let coverage = source.format() == UiTextureFormat::Coverage;
                    gl.bind_texture(glow::TEXTURE_2D, Some(page.texture));
                    gl.uniform_2_f32(self.page_size.as_ref(), width as f32, height as f32);
                    gl.uniform_1_f32(self.coverage.as_ref(), f32::from(coverage));
                    bound = Some(index);
                }
                let clip = batch.scissor;
                gl.scissor(
                    clip.x as i32,
                    height as i32 - (clip.y + clip.height) as i32,
                    clip.width as i32,
                    clip.height as i32,
                );
                gl.draw_elements(
                    glow::TRIANGLES,
                    batch.index_count as i32,
                    glow::UNSIGNED_INT,
                    (batch.first_index as usize * size_of::<u32>()) as i32,
                );
            }
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_vertex_array(None);
        }
        Ok(())
    }

    /// Brings the GPU's copy of the geometry and of the pages `frame` draws with up to date.
    fn upload(
        &mut self,
        gl: &glow::Context,
        frame: &UiRenderInput,
        glint: Option<&UiTexturePage>,
    ) -> Result<(), String> {
        if self.revision == Some(frame.revision) {
            return Ok(());
        }
        let sources = frame.textures.pages();
        self.pages.resize_with(sources.len(), || None);
        for batch in frame.batches.iter() {
            let index = batch.texture_page as usize;
            replace_page(gl, &mut self.pages[index], &sources[index], PAGE_SAMPLING)?;
        }
        if let Some(source) = glint {
            replace_page(gl, &mut self.glint, source, GLINT_SAMPLING)?;
        }
        self.slot = (self.slot + 1) % self.ring.len();
        let buffers = &self.ring[self.slot];
        // SAFETY: the context is current; the slices outlive the calls that copy them.
        unsafe {
            gl.bind_vertex_array(Some(buffers.layout));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers.vertices));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&frame.vertices),
                glow::DYNAMIC_DRAW,
            );
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                bytemuck::cast_slice(&frame.indices),
                glow::DYNAMIC_DRAW,
            );
            gl.bind_vertex_array(None);
        }
        self.revision = Some(frame.revision);
        Ok(())
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        let pages = self.pages.drain(..).flatten().chain(self.glint.take());
        // SAFETY: deletes this painter's own objects once, with the context current.
        unsafe {
            for page in pages {
                gl.delete_texture(page.texture);
            }
            for buffers in self.ring.drain(..) {
                gl.delete_vertex_array(buffers.layout);
                gl.delete_buffer(buffers.vertices);
                gl.delete_buffer(buffers.indices);
            }
            gl.delete_program(self.program);
        }
    }
}

impl Buffers {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let stride = size_of::<UiRenderVertex>() as i32;
        let position = offset_of!(UiRenderVertex, position) as i32;
        let uv = offset_of!(UiRenderVertex, uv) as i32;
        let color = offset_of!(UiRenderVertex, color) as i32;
        let style = offset_of!(UiRenderVertex, style_flags) as i32;
        let overlay = offset_of!(UiRenderVertex, overlay_color) as i32;
        // SAFETY: the context is current; the attributes describe `UiRenderVertex`.
        unsafe {
            let layout = gl.create_vertex_array()?;
            let vertices = gl.create_buffer()?;
            let indices = gl.create_buffer()?;
            gl.bind_vertex_array(Some(layout));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertices));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(indices));
            for attribute in 0..5 {
                gl.enable_vertex_attrib_array(attribute);
            }
            // The clip-space depth and divisor follow the position directly.
            gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, stride, position);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, uv);
            gl.vertex_attrib_pointer_f32(2, 4, glow::UNSIGNED_BYTE, true, stride, color);
            gl.vertex_attrib_pointer_i32(3, 1, glow::UNSIGNED_INT, stride, style);
            gl.vertex_attrib_pointer_f32(4, 4, glow::FLOAT, false, stride, overlay);
            gl.bind_vertex_array(None);
            Ok(Self {
                layout,
                vertices,
                indices,
            })
        }
    }
}

/// Uploads `source` unless `page` already holds its pixels.
fn replace_page(
    gl: &glow::Context,
    page: &mut Option<Page>,
    source: &UiTexturePage,
    [filter, wrap]: [u32; 2],
) -> Result<(), String> {
    let identity = source.identity();
    if page.as_ref().is_some_and(|page| page.identity == identity) {
        return Ok(());
    }
    let [width, height] = source.dimensions().map(|side| side as i32);
    let (stored, channels) = match source.format() {
        UiTextureFormat::Rgba8 => (glow::RGBA8, glow::RGBA),
        UiTextureFormat::Coverage => (glow::R8, glow::RED),
    };
    // SAFETY: the context is current, and a page's pixels fill its dimensions and format.
    unsafe {
        if let Some(old) = page.take() {
            gl.delete_texture(old.texture);
        }
        let texture = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        for (parameter, value) in [
            (glow::TEXTURE_MIN_FILTER, filter),
            (glow::TEXTURE_MAG_FILTER, filter),
            (glow::TEXTURE_WRAP_S, wrap),
            (glow::TEXTURE_WRAP_T, wrap),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
        }
        // Rows of single-byte pages are packed without padding.
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            stored as i32,
            width,
            height,
            0,
            channels,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(source.pixels())),
        );
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        *page = Some(Page { identity, texture });
    }
    Ok(())
}
