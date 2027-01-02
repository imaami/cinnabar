//! Lightweight OpenGL ES 3.0 2D batched UI renderer with built-in pixel font and icon cache.

use assets::RuntimeIconCatalog;
use bytemuck::{Pod, Zeroable};
use glow::HasContext as _;
use std::collections::HashMap;

const UI_VERT: &str = r#"#version 300 es
precision highp float;

uniform vec2 u_viewport;
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;

out vec2 v_uv;
out vec4 v_color;

void main() {
    vec2 ndc = vec2(
        (a_pos.x / max(u_viewport.x, 1.0)) * 2.0 - 1.0,
        1.0 - (a_pos.y / max(u_viewport.y, 1.0)) * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_uv = a_uv;
    v_color = a_color;
}
"#;

const UI_FRAG: &str = r#"#version 300 es
precision highp float;

uniform sampler2D u_tex;
uniform float u_use_tex;

in vec2 v_uv;
in vec4 v_color;
out vec4 o_color;

void main() {
    vec4 tex = u_use_tex > 0.5 ? texture(u_tex, v_uv) : vec4(1.0);
    vec4 c = tex * v_color;
    if (c.a < 0.01) {
        discard;
    }
    o_color = c;
}
"#;

const MAX_CACHED_ICONS: usize = 128;
const UI_RING_SLOTS: usize = 3;
const INITIAL_UI_VBO_BYTES: usize = 32 * 1024;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

#[derive(Clone, Copy)]
struct UiDrawCmd {
    texture: Option<glow::Texture>,
    invert: bool,
    first: i32,
    count: i32,
}

/// Batched 2D GLES 3.0 renderer for HUD sprites, pixel text, item icons, and menus.
///
/// Accumulates every 2D draw between [`Self::begin`] and [`Self::end`] into one vertex buffer
/// upload into a triple-buffered ring VBO (`glBufferSubData`), avoiding per-draw `glBufferData`
/// buffer-orphan stalls on Mali-T720 and software GLES drivers.
pub struct Ui2dRenderer {
    program: glow::Program,
    vaos: [glow::VertexArray; UI_RING_SLOTS],
    vbos: [glow::Buffer; UI_RING_SLOTS],
    vbo_caps: [usize; UI_RING_SLOTS],
    ring_idx: usize,
    u_viewport: glow::UniformLocation,
    u_use_tex: glow::UniformLocation,
    font_tex: glow::Texture,
    icon_cache: HashMap<(String, u32), Option<glow::Texture>>,
    batch_verts: Vec<UiVertex>,
    draws: Vec<UiDrawCmd>,
    viewport: [f32; 2],
}

impl Ui2dRenderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: active GLES 3.0 context on the owning main thread.
        unsafe {
            let program = link_program(gl, UI_VERT, UI_FRAG)?;
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_tex").as_ref(), 0);
            let u_viewport = gl
                .get_uniform_location(program, "u_viewport")
                .ok_or("missing u_viewport")?;
            let u_use_tex = gl
                .get_uniform_location(program, "u_use_tex")
                .ok_or("missing u_use_tex")?;

            let stride = size_of::<UiVertex>() as i32;
            let mut vaos_vec = Vec::with_capacity(UI_RING_SLOTS);
            let mut vbos_vec = Vec::with_capacity(UI_RING_SLOTS);
            for _ in 0..UI_RING_SLOTS {
                let vao = gl.create_vertex_array()?;
                let vbo = gl.create_buffer()?;
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_size(
                    glow::ARRAY_BUFFER,
                    INITIAL_UI_VBO_BYTES as i32,
                    glow::DYNAMIC_DRAW,
                );
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 8);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, stride, 16);
                vaos_vec.push(vao);
                vbos_vec.push(vbo);
            }
            let vaos: [glow::VertexArray; UI_RING_SLOTS] =
                vaos_vec.try_into().expect("fixed ring size");
            let vbos: [glow::Buffer; UI_RING_SLOTS] = vbos_vec.try_into().expect("fixed ring size");

            let font_tex = upload_font_atlas(gl)?;
            Ok(Self {
                program,
                vaos,
                vbos,
                vbo_caps: [INITIAL_UI_VBO_BYTES; UI_RING_SLOTS],
                ring_idx: 0,
                u_viewport,
                u_use_tex,
                font_tex,
                icon_cache: HashMap::new(),
                batch_verts: Vec::with_capacity(2048),
                draws: Vec::with_capacity(64),
                viewport: [1280.0, 720.0],
            })
        }
    }

    /// Uploads an RGBA8 sprite as a nearest-filtered `GL_TEXTURE_2D`.
    pub fn upload_rgba_texture(
        &self,
        gl: &glow::Context,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<glow::Texture, String> {
        // SAFETY: active GLES 3.0 context on the owning main thread.
        unsafe { upload_rgba(gl, width, height, rgba) }
    }

    /// Begins a batched 2D overlay pass in top-left physical pixel coordinates.
    pub fn begin(&mut self, _gl: &glow::Context, viewport: [i32; 2]) {
        self.viewport = [viewport[0].max(1) as f32, viewport[1].max(1) as f32];
        self.batch_verts.clear();
        self.draws.clear();
    }

    /// Submits all batched 2D draws in one GPU buffer upload and restores 3D depth/blend defaults.
    pub fn end(&mut self, gl: &glow::Context) {
        self.flush_batch(gl);
        // SAFETY: active GLES 3.0 context; depth is transient once the final 2D overlay finishes.
        unsafe {
            gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::DEPTH]);
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
            gl.enable(glow::DEPTH_TEST);
        }
    }

    /// Draws a solid colored rectangle `[x, y, w, h]`.
    pub fn rect(&mut self, _gl: &glow::Context, rect: [f32; 4], color: [f32; 4]) {
        let start = self.batch_verts.len();
        push_quad(&mut self.batch_verts, rect, [0.0, 0.0, 1.0, 1.0], color);
        self.record_draw(None, false, start);
    }

    /// Draws a 1px/Npx outline box around `[x, y, w, h]`.
    pub fn rect_outline(
        &mut self,
        _gl: &glow::Context,
        rect: [f32; 4],
        thickness: f32,
        color: [f32; 4],
    ) {
        let [x, y, w, h] = rect;
        let t = thickness.max(1.0);
        let start = self.batch_verts.len();
        push_quad(
            &mut self.batch_verts,
            [x, y, w, t],
            [0.0, 0.0, 1.0, 1.0],
            color,
        );
        push_quad(
            &mut self.batch_verts,
            [x, y + h - t, w, t],
            [0.0, 0.0, 1.0, 1.0],
            color,
        );
        push_quad(
            &mut self.batch_verts,
            [x, y + t, t, (h - 2.0 * t).max(0.0)],
            [0.0, 0.0, 1.0, 1.0],
            color,
        );
        push_quad(
            &mut self.batch_verts,
            [x + w - t, y + t, t, (h - 2.0 * t).max(0.0)],
            [0.0, 0.0, 1.0, 1.0],
            color,
        );
        self.record_draw(None, false, start);
    }

    /// Draws a textured quad `[x, y, w, h]` with optional inverted blend (for crosshair).
    pub fn sprite(
        &mut self,
        _gl: &glow::Context,
        tex: glow::Texture,
        rect: [f32; 4],
        uv: [f32; 4],
        color: [f32; 4],
        invert: bool,
    ) {
        let start = self.batch_verts.len();
        push_quad(&mut self.batch_verts, rect, uv, color);
        self.record_draw(Some(tex), invert, start);
    }

    /// Draws an inverted solid-color rectangle (for fallback crosshair).
    pub fn rect_inverted(&mut self, _gl: &glow::Context, rect: [f32; 4], color: [f32; 4]) {
        let start = self.batch_verts.len();
        push_quad(&mut self.batch_verts, rect, [0.0, 0.0, 1.0, 1.0], color);
        self.record_draw(None, true, start);
    }

    /// Draws a crisp software arrow mouse cursor (needed on `malifb` which has no OS pointer).
    pub fn cursor(&mut self, _gl: &glow::Context, pos: [f32; 2]) {
        let [x, y] = pos;
        let black = [0.05, 0.05, 0.06, 0.96];
        let white = [0.98, 0.98, 0.98, 0.98];
        let uv = [0.0, 0.0];
        let push_tri =
            |out: &mut Vec<UiVertex>, a: [f32; 2], b: [f32; 2], c: [f32; 2], color: [f32; 4]| {
                out.push(UiVertex { pos: a, uv, color });
                out.push(UiVertex { pos: b, uv, color });
                out.push(UiVertex { pos: c, uv, color });
            };
        let start = self.batch_verts.len();
        // Outer dark border arrow
        push_tri(
            &mut self.batch_verts,
            [x - 1.0, y - 2.0],
            [x - 1.0, y + 23.0],
            [x + 17.0, y + 15.0],
            black,
        );
        push_tri(
            &mut self.batch_verts,
            [x + 4.0, y + 14.0],
            [x + 10.0, y + 24.0],
            [x + 13.0, y + 22.0],
            black,
        );
        // Inner white arrow body
        push_tri(
            &mut self.batch_verts,
            [x + 1.0, y + 1.0],
            [x + 1.0, y + 19.0],
            [x + 14.0, y + 14.0],
            white,
        );
        push_tri(
            &mut self.batch_verts,
            [x + 5.0, y + 14.0],
            [x + 10.0, y + 22.0],
            [x + 12.0, y + 21.0],
            white,
        );
        self.record_draw(None, false, start);
    }

    /// Measures ASCII string width in pixels at integer scale `scale`.
    pub fn measure_text(&self, text: &str, scale: f32) -> f32 {
        text.chars().count() as f32 * 6.0 * scale
    }

    /// Draws pixel-crisp ASCII text with a 1-unit dark Minecraft drop shadow.
    pub fn text(
        &mut self,
        _gl: &glow::Context,
        text: &str,
        x: f32,
        y: f32,
        scale: f32,
        color: [f32; 4],
    ) {
        if text.is_empty() {
            return;
        }
        let start = self.batch_verts.len();
        let shadow = [
            color[0] * 0.22,
            color[1] * 0.22,
            color[2] * 0.22,
            color[3] * 0.9,
        ];
        push_text_quads(
            &mut self.batch_verts,
            text,
            x + scale,
            y + scale,
            scale,
            shadow,
        );
        push_text_quads(&mut self.batch_verts, text, x, y, scale, color);
        self.record_draw(Some(self.font_tex), false, start);
    }

    /// Draws centered pixel text horizontally around `center_x`.
    pub fn text_centered(
        &mut self,
        gl: &glow::Context,
        text: &str,
        center_x: f32,
        y: f32,
        scale: f32,
        color: [f32; 4],
    ) {
        let w = self.measure_text(text, scale);
        self.text(
            gl,
            text,
            (center_x - w * 0.5).round(),
            y.round(),
            scale,
            color,
        );
    }

    /// Draws a cached item icon from `RuntimeIconCatalog` when available; returns `true` if drawn.
    pub fn draw_item_icon(
        &mut self,
        gl: &glow::Context,
        catalog: Option<&RuntimeIconCatalog>,
        identifier: &str,
        metadata: u32,
        rect: [f32; 4],
    ) -> bool {
        let Some(catalog) = catalog else {
            return false;
        };
        let key = (identifier.to_owned(), metadata);
        if !self.icon_cache.contains_key(&key) {
            if self.icon_cache.len() >= MAX_CACHED_ICONS {
                // Flush queued draws before deleting any cached icon textures they may reference.
                self.flush_batch(gl);
                // SAFETY: frees cached icons when cache reaches cap.
                unsafe {
                    for tex in self.icon_cache.drain().filter_map(|(_, t)| t) {
                        gl.delete_texture(tex);
                    }
                }
            }
            let uploaded = catalog.lookup(identifier, metadata).and_then(|sprite| {
                // SAFETY: active GLES context; sprite RGBA length verified by catalog decoder.
                unsafe {
                    upload_rgba(
                        gl,
                        u32::from(sprite.width),
                        u32::from(sprite.height),
                        &sprite.rgba8,
                    )
                    .ok()
                }
            });
            self.icon_cache.insert(key.clone(), uploaded);
        }
        if let Some(Some(tex)) = self.icon_cache.get(&key).copied() {
            self.sprite(
                gl,
                tex,
                rect,
                [0.0, 0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
                false,
            );
            return true;
        }
        false
    }

    fn record_draw(&mut self, texture: Option<glow::Texture>, invert: bool, start: usize) {
        let added = self.batch_verts.len().saturating_sub(start);
        if added == 0 {
            return;
        }
        if let Some(last) = self.draws.last_mut()
            && last.texture == texture
            && last.invert == invert
            && last.first + last.count == start as i32
        {
            last.count += added as i32;
            return;
        }
        self.draws.push(UiDrawCmd {
            texture,
            invert,
            first: start as i32,
            count: added as i32,
        });
    }

    fn flush_batch(&mut self, gl: &glow::Context) {
        if self.batch_verts.is_empty() || self.draws.is_empty() {
            self.batch_verts.clear();
            self.draws.clear();
            return;
        }
        let slot = self.ring_idx;
        self.ring_idx = (self.ring_idx + 1) % UI_RING_SLOTS;
        let bytes: &[u8] = bytemuck::cast_slice(&self.batch_verts);

        // SAFETY: active GLES 3.0 context with owned program, VAOs, VBOs, and live textures.
        unsafe {
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.use_program(Some(self.program));
            gl.uniform_2_f32(Some(&self.u_viewport), self.viewport[0], self.viewport[1]);
            gl.bind_vertex_array(Some(self.vaos[slot]));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbos[slot]));
            if bytes.len() > self.vbo_caps[slot] {
                let new_cap = bytes.len().next_power_of_two().max(INITIAL_UI_VBO_BYTES);
                gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::DYNAMIC_DRAW);
                self.vbo_caps[slot] = new_cap;
            }
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);

            let mut active_invert: Option<bool> = None;
            let mut active_tex: Option<Option<glow::Texture>> = None;
            for cmd in &self.draws {
                if active_invert != Some(cmd.invert) {
                    if cmd.invert {
                        gl.blend_func(glow::ONE_MINUS_DST_COLOR, glow::ONE_MINUS_SRC_COLOR);
                    } else {
                        gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                    }
                    active_invert = Some(cmd.invert);
                }
                if active_tex != Some(cmd.texture) {
                    if let Some(tex) = cmd.texture {
                        gl.active_texture(glow::TEXTURE0);
                        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                        gl.uniform_1_f32(Some(&self.u_use_tex), 1.0);
                    } else {
                        gl.uniform_1_f32(Some(&self.u_use_tex), 0.0);
                    }
                    active_tex = Some(cmd.texture);
                }
                gl.draw_arrays(glow::TRIANGLES, cmd.first, cmd.count);
            }
        }
        self.batch_verts.clear();
        self.draws.clear();
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: deletes owned GL handles once at shutdown.
        unsafe {
            for tex in self.icon_cache.drain().filter_map(|(_, t)| t) {
                gl.delete_texture(tex);
            }
            gl.delete_texture(self.font_tex);
            for vbo in self.vbos {
                gl.delete_buffer(vbo);
            }
            for vao in self.vaos {
                gl.delete_vertex_array(vao);
            }
            gl.delete_program(self.program);
        }
    }
}

fn push_quad(out: &mut Vec<UiVertex>, rect: [f32; 4], uv: [f32; 4], color: [f32; 4]) {
    let [x, y, w, h] = rect;
    let [u0, v0, u1, v1] = uv;
    let p0 = UiVertex {
        pos: [x, y],
        uv: [u0, v0],
        color,
    };
    let p1 = UiVertex {
        pos: [x + w, y],
        uv: [u1, v0],
        color,
    };
    let p2 = UiVertex {
        pos: [x + w, y + h],
        uv: [u1, v1],
        color,
    };
    let p3 = UiVertex {
        pos: [x, y + h],
        uv: [u0, v1],
        color,
    };
    out.extend_from_slice(&[p0, p1, p2, p0, p2, p3]);
}

fn push_text_quads(
    out: &mut Vec<UiVertex>,
    text: &str,
    mut x: f32,
    y: f32,
    scale: f32,
    color: [f32; 4],
) {
    let gw = 5.0 * scale;
    let gh = 7.0 * scale;
    let adv = 6.0 * scale;
    for ch in text.chars() {
        let code = ch as u32;
        if (0x21..=0x7e).contains(&code) {
            let idx = (code - 0x20) as usize;
            let col = (idx % 16) as f32;
            let row = (idx / 16) as f32;
            let u0 = (col * 8.0) / 128.0;
            let v0 = (row * 8.0) / 64.0;
            let u1 = (col * 8.0 + 5.0) / 128.0;
            let v1 = (row * 8.0 + 7.0) / 64.0;
            push_quad(out, [x, y, gw, gh], [u0, v0, u1, v1], color);
        }
        x += adv;
    }
}

unsafe fn upload_rgba(
    gl: &glow::Context,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<glow::Texture, String> {
    // SAFETY: valid GLES 3.0 texture creation on active context.
    unsafe {
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::NEAREST as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::NEAREST as i32,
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
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(rgba)),
        );
        Ok(tex)
    }
}

/// Generates a crisp original 5x7 ASCII bitmap font packed into a 128x64 RGBA8 atlas (16x8 cells).
unsafe fn upload_font_atlas(gl: &glow::Context) -> Result<glow::Texture, String> {
    let mut pixels = vec![0u8; 128 * 64 * 4];
    for idx in 0..96usize {
        let ch = (0x20 + idx as u8) as char;
        let glyph = glyph_5x7(ch);
        let cx = (idx % 16) * 8;
        let cy = (idx / 16) * 8;
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..5usize {
                if (bits & (1 << (4 - col))) != 0 {
                    let px = ((cy + row) * 128 + (cx + col)) * 4;
                    pixels[px..px + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
    }
    // SAFETY: forwarded from caller.
    unsafe { upload_rgba(gl, 128, 64, &pixels) }
}

/// Clean original 5x7 bitmap glyphs for printable ASCII (`0x20..=0x7E`).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        ' ' => [0x00; 7],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '"' => [0x0a, 0x0a, 0x0a, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0a, 0x1f, 0x0a, 0x0a, 0x1f, 0x0a, 0x00],
        '$' => [0x04, 0x0f, 0x14, 0x0e, 0x05, 0x1e, 0x04],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '&' => [0x0c, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0d],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x04, 0x15, 0x0e, 0x15, 0x04, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        '2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        '3' => [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        '6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        ';' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '=' => [0x00, 0x00, 0x1f, 0x00, 0x1f, 0x00, 0x00],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '@' => [0x0e, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0e],
        'A' => [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'B' => [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e],
        'C' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        'D' => [0x1c, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1c],
        'E' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        'F' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
        'G' => [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f],
        'H' => [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'I' => [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0c],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
        'M' => [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'P' => [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
        'Q' => [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d],
        'R' => [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
        'S' => [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
        'T' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1b, 0x11],
        'X' => [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f],
        '[' => [0x0e, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0e],
        '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01],
        ']' => [0x0e, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0e],
        '^' => [0x04, 0x0a, 0x11, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        _ => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}

pub(super) unsafe fn link_program(
    gl: &glow::Context,
    vert: &str,
    frag: &str,
) -> Result<glow::Program, String> {
    // SAFETY: compiles and links GLES 3.0 shaders on active context.
    unsafe {
        let program = gl.create_program()?;
        for (kind, src) in [(glow::VERTEX_SHADER, vert), (glow::FRAGMENT_SHADER, frag)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, src);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                gl.delete_program(program);
                return Err(format!("ui shader compile failed: {log}"));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_link_status(program);
            let _ = log;
            let info = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("ui shader link failed: {info}"));
        }
        Ok(program)
    }
}
