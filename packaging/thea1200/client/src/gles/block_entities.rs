//! Draws chests, beds, signs and the other models of `render_model::BlockEntityScene`.

use super::WorldView;
use super::ring::{Attribute, VertexRing};
use super::textures::GpuTerrainTextures;
use super::ui::link_program;
use glow::HasContext as _;
use render_model::block_entity::mesh::BLOCK_ENTITY_CULL_BACK_FACES;
use render_model::{BlockEntityAtlasImage, BlockEntityFrame, BlockEntityVertex, DynamicCanvas};
use std::collections::HashMap;
use std::sync::Arc;

/// The fields of `BlockEntityVertex`: position, texture coordinates, color, normal and light.
const VERTEX: [Attribute; 5] = [
    Attribute::Floats(3),
    Attribute::Floats(2),
    Attribute::Floats(4),
    Attribute::Floats(3),
    Attribute::Word,
];

/// Texels below this opacity are holes in a model, and nothing in what lies on top of it.
const MODEL_CUTOFF: f32 = 0.5;
const PAINT_CUTOFF: f32 = 0.02;

/// Lights a face like the desktop's `block_entity.wesl`, in the same sRGB-encoded space.
const VERTEX_SHADER: &str = r#"
uniform mat4 u_view_proj;
uniform vec3 u_camera;
uniform vec2 u_fog_range;
uniform sampler2D u_lightmap;
layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
layout(location = 3) in vec3 a_normal;
layout(location = 4) in uint a_light;

out vec2 v_uv;
out vec4 v_color;
out float v_fog;
flat out vec2 v_tile;

void main() {
    vec3 relative = a_position - u_camera;
    float facing = -dot(relative, a_normal);
    bool beam = a_light == BEAM;
    bool lit = a_light != 0u && !beam;
    if (a_light == 0u) {
        // Only cracks have a normal here, which lifts them off the block toward the camera.
        relative += a_normal * (facing < 0.0 ? -LIFT : LIFT);
    }
    gl_Position = u_view_proj * vec4(relative, 1.0);
    v_uv = a_uv;
    v_color = a_color;
    if (beam) {
        // Only beams come in linear light.
        v_color.rgb = mix(a_color.rgb * 12.92, 1.055 * pow(a_color.rgb, vec3(1.0 / 2.4)) - 0.055,
            step(0.0031308, a_color.rgb));
    }
    v_tile = beam ? a_normal.xy : vec2(0.0);
    v_fog = 0.0;
    if (lit) {
        vec2 levels = vec2(float(a_light & 15u), float((a_light >> 4) & 15u));
        v_color.rgb *= textureLod(u_lightmap, (levels + 0.5) / 16.0, 0.0).rgb
            * (((1.0 + a_normal.y) * SHADE_Y + a_normal.x * a_normal.x * SHADE_X)
                + a_normal.z * a_normal.z * SHADE_Z + SHADE_AMBIENT);
        v_fog = clamp(
            (length(relative) - u_fog_range.x) / (u_fog_range.y - u_fog_range.x), 0.0, 1.0);
        if ((a_light & CULL_BACK_FACES) != 0u && facing < 0.0) {
            gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        }
    }
}
"#;

const FRAGMENT_SHADER: &str = r#"
uniform sampler2D u_atlas;
uniform vec3 u_fog_color;
uniform float u_cutoff;

in vec2 v_uv;
in vec4 v_color;
in float v_fog;
flat in vec2 v_tile;
out vec4 o_color;

void main() {
    // A beam repeats one tile of the atlas along its height.
    vec2 uv = v_tile.y > 0.0 ? vec2(v_uv.x, v_tile.x + fract(v_uv.y) * v_tile.y) : v_uv;
    vec4 texel = v_uv.x < 0.0 ? vec4(1.0) : texture(u_atlas, uv);
    float alpha = texel.a * v_color.a;
    if (alpha < u_cutoff) {
        discard;
    }
    o_color = vec4(mix(texel.rgb * v_color.rgb, u_fog_color, v_fog), alpha);
}
"#;

/// The layers of stars deep below an End portal, whose color holds the surface's normal and the
/// layer's depth. Follows `portal_vertex` and `portal_fragment` of the desktop.
const PORTAL_VERTEX_SHADER: &str = r#"
uniform mat4 u_view_proj;
uniform vec3 u_camera;
uniform vec2 u_fog_range;
uniform float u_seconds;
layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;

out vec2 v_palette;
out vec2 v_stars;
out float v_phase;
out float v_fog;

void main() {
    vec3 ray = a_position - u_camera;
    gl_Position = u_view_proj * vec4(ray, 1.0);
    vec3 normal = (a_color.rgb - 0.5) * 2.0;
    float depth = a_color.a * 32.0;
    vec3 seen = dot(ray - depth * normal, normal) / dot(ray, normal) * ray + u_camera;
    vec3 mask = abs(normal);
    vec2 plane = (seen.yz * mask.x + seen.xz * mask.y + seen.xy * mask.z) / 16.0;
    float angle = depth * 2.2439947;
    vec2 turn = vec2(cos(angle), sin(angle));
    vec2 uv = vec2(dot(plane, turn), dot(plane, vec2(-turn.y, turn.x))) + turn * depth;
    uv.y += u_seconds / 256.0;
    v_stars = uv - trunc(uv / 64.0) * 64.0;
    v_palette = a_uv;
    v_phase = a_color.a;
    v_fog = clamp((length(ray) - u_fog_range.x) / (u_fog_range.y - u_fog_range.x), 0.0, 1.0);
}
"#;

const PORTAL_FRAGMENT_SHADER: &str = r#"
uniform sampler2D u_atlas;
uniform vec3 u_fog_color;
uniform vec4 u_star_rect;

in vec2 v_palette;
in vec2 v_stars;
in float v_phase;
in float v_fog;
out vec4 o_color;

void main() {
    vec3 stars = texture(u_atlas, u_star_rect.xy + fract(v_stars) * u_star_rect.zw).rgb;
    vec3 tint = texture(u_atlas, v_palette).rgb;
    // The bottom layer hides the blocks below; the others only add light.
    o_color = v_phase * 32.0 > 31.0
        ? vec4(u_fog_color * v_fog, 1.0)
        : vec4(stars * tint * (1.0 - v_phase) * (1.0 - v_fog), 0.0);
}
"#;

/// The numbers the shaders share with the code that builds the vertices.
fn shader_header() -> String {
    let [y, x, z, ambient, _] = render_api::ACTOR_SHADE_COEFFICIENTS;
    format!(
        "#version 300 es
precision highp float;
const uint BEAM = {}u;
const uint CULL_BACK_FACES = {BLOCK_ENTITY_CULL_BACK_FACES}u;
const float LIFT = {:?};
const float SHADE_X = {x:?};
const float SHADE_Y = {y:?};
const float SHADE_Z = {z:?};
const float SHADE_AMBIENT = {ambient:?};
",
        u32::MAX,
        render_api::BLOCK_OVERLAY_FACE_OFFSET,
    )
}

/// The position and size of a text or map below the pictures of the models.
type Cell = ([u32; 2], [u32; 2]);

/// The pictures of all models on the GPU.
struct Atlas {
    texture: glow::Texture,
    image: Arc<BlockEntityAtlasImage>,
    canvases: HashMap<Cell, Arc<[u8]>>,
}

/// One list of triangles on the GPU.
struct Layer {
    ring: VertexRing,
    shown: Arc<[BlockEntityVertex]>,
}

impl Layer {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        Ok(Self {
            ring: VertexRing::new(gl, &VERTEX)?,
            shown: Arc::default(),
        })
    }

    /// An unchanged list keeps its allocation from frame to frame.
    fn update(&mut self, gl: &glow::Context, vertices: &Arc<[BlockEntityVertex]>) {
        if !Arc::ptr_eq(&self.shown, vertices) {
            self.ring.write(gl, vertices);
            self.shown = Arc::clone(vertices);
        }
    }
}

/// A program that draws the world with the pictures of the models.
struct Shader {
    program: glow::Program,
    view_proj: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    fog_range: Option<glow::UniformLocation>,
    fog_color: Option<glow::UniformLocation>,
}

impl Shader {
    fn new(gl: &glow::Context, sources: [&str; 2]) -> Result<Self, String> {
        let header = shader_header();
        let [vertex, fragment] = sources.map(|source| format!("{header}{source}"));
        // SAFETY: the caller made the OpenGL ES 3.0 context current on this thread.
        unsafe {
            let program = link_program(gl, &vertex, &fragment)?;
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_atlas").as_ref(), 0);
            gl.uniform_1_i32(gl.get_uniform_location(program, "u_lightmap").as_ref(), 1);
            Ok(Self {
                program,
                view_proj: gl.get_uniform_location(program, "u_view_proj"),
                camera: gl.get_uniform_location(program, "u_camera"),
                fog_range: gl.get_uniform_location(program, "u_fog_range"),
                fog_color: gl.get_uniform_location(program, "u_fog_color"),
            })
        }
    }

    fn uniform(&self, gl: &glow::Context, name: &str) -> Option<glow::UniformLocation> {
        // SAFETY: the context is current, and the program is this shader's.
        unsafe { gl.get_uniform_location(self.program, name) }
    }

    fn bind(&self, gl: &glow::Context, view: &WorldView) {
        let (camera, [red, green, blue]) = (view.camera, view.fog_color);
        // SAFETY: the context is current, and the program is this shader's.
        unsafe {
            gl.use_program(Some(self.program));
            let view_proj = view.view_proj.to_cols_array();
            gl.uniform_matrix_4_f32_slice(self.view_proj.as_ref(), false, &view_proj);
            gl.uniform_3_f32(self.camera.as_ref(), camera.x, camera.y, camera.z);
            gl.uniform_2_f32(
                self.fog_range.as_ref(),
                view.fog_range[0],
                view.fog_range[1],
            );
            gl.uniform_3_f32(self.fog_color.as_ref(), red, green, blue);
        }
    }
}

/// Keeps the last scene on the GPU and draws it.
pub struct BlockEntityRenderer {
    shader: Shader,
    cutoff: Option<glow::UniformLocation>,
    portal_shader: Shader,
    star_rect: Option<glow::UniformLocation>,
    seconds: Option<glow::UniformLocation>,
    /// Where the atlas has the stars of a portal, and how far they have drifted.
    stars: ([f32; 4], f32),
    atlas: Option<Atlas>,
    models: Layer,
    decals: Layer,
    portals: Layer,
    effects: Layer,
    cracks: Layer,
}

impl BlockEntityRenderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let shader = Shader::new(gl, [VERTEX_SHADER, FRAGMENT_SHADER])?;
        let portal_shader = Shader::new(gl, [PORTAL_VERTEX_SHADER, PORTAL_FRAGMENT_SHADER])?;
        Ok(Self {
            cutoff: shader.uniform(gl, "u_cutoff"),
            shader,
            star_rect: portal_shader.uniform(gl, "u_star_rect"),
            seconds: portal_shader.uniform(gl, "u_seconds"),
            portal_shader,
            stars: ([0.0; 4], 0.0),
            atlas: None,
            models: Layer::new(gl)?,
            decals: Layer::new(gl)?,
            portals: Layer::new(gl)?,
            effects: Layer::new(gl)?,
            cracks: Layer::new(gl)?,
        })
    }

    /// Takes over what changed in `frame`.
    pub fn update(&mut self, gl: &glow::Context, frame: &BlockEntityFrame) -> Result<(), String> {
        if let Some(image) = &frame.atlas {
            self.update_atlas(gl, image, &frame.canvases)?;
        }
        self.stars = (frame.portal_star_rect, frame.portal_time_seconds);
        self.models.update(gl, &frame.solid);
        self.decals.update(gl, &frame.decal);
        self.portals.update(gl, &frame.portal);
        self.effects.update(gl, &frame.overlay);
        self.cracks.update(gl, &frame.crack);
        Ok(())
    }

    fn update_atlas(
        &mut self,
        gl: &glow::Context,
        image: &Arc<BlockEntityAtlasImage>,
        canvases: &[DynamicCanvas],
    ) -> Result<(), String> {
        let current = |atlas: &Atlas| {
            atlas.image.identity == image.identity && atlas.image.size == image.size
        };
        if !self.atlas.as_ref().is_some_and(current) {
            self.drop_atlas(gl);
            self.atlas = Some(Atlas::new(gl, image)?);
        }
        if let Some(atlas) = &mut self.atlas {
            atlas.show(gl, canvases);
        }
        Ok(())
    }

    /// Draws the models, what is painted on them, and portals. Translucent terrain belongs after
    /// them.
    pub fn draw_models(&self, gl: &glow::Context, textures: &GpuTerrainTextures, view: &WorldView) {
        self.bind_pictures(gl, textures);
        if !self.models.ring.is_empty() {
            self.shader.bind(gl, view);
            // SAFETY: plain state changes on the current context.
            unsafe {
                gl.disable(glow::BLEND);
                gl.depth_mask(true);
                gl.uniform_1_f32(self.cutoff.as_ref(), MODEL_CUTOFF);
                self.models.ring.draw(gl);
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                gl.depth_mask(false);
                gl.uniform_1_f32(self.cutoff.as_ref(), PAINT_CUTOFF);
                self.decals.ring.draw(gl);
                gl.depth_mask(true);
            }
        }
        if !self.portals.ring.is_empty() {
            self.portal_shader.bind(gl, view);
            let ([x, y, width, height], seconds) = self.stars;
            // SAFETY: plain state changes on the current context.
            unsafe {
                gl.uniform_4_f32(self.star_rect.as_ref(), x, y, width, height);
                gl.uniform_1_f32(self.seconds.as_ref(), seconds);
                gl.enable(glow::BLEND);
                gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                self.portals.ring.draw(gl);
            }
        }
    }

    /// Draws light beams and the cracks of a block that breaks, after translucent terrain.
    pub fn draw_effects(
        &self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        view: &WorldView,
    ) {
        if self.effects.ring.is_empty() && self.cracks.ring.is_empty() {
            return;
        }
        self.bind_pictures(gl, textures);
        self.shader.bind(gl, view);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.enable(glow::BLEND);
            gl.depth_mask(false);
            gl.uniform_1_f32(self.cutoff.as_ref(), PAINT_CUTOFF);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            self.effects.ring.draw(gl);
            gl.blend_func(glow::DST_COLOR, glow::SRC_COLOR);
            // A coarse depth buffer could not tell cracks from the block below them.
            gl.enable(glow::POLYGON_OFFSET_FILL);
            gl.polygon_offset(-1.0, -2.0);
            self.cracks.ring.draw(gl);
            gl.disable(glow::POLYGON_OFFSET_FILL);
            gl.depth_mask(true);
        }
    }

    /// Binds the atlas and the lightmap, and lets every model hide what lies behind it.
    fn bind_pictures(&self, gl: &glow::Context, textures: &GpuTerrainTextures) {
        textures.bind_lightmap(gl, 1);
        // SAFETY: the context is current, and the atlas is this renderer's.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(
                glow::TEXTURE_2D,
                self.atlas.as_ref().map(|atlas| atlas.texture),
            );
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE);
        }
    }

    fn drop_atlas(&mut self, gl: &glow::Context) {
        if let Some(atlas) = self.atlas.take() {
            // SAFETY: deletes this renderer's own texture once, with the context current.
            unsafe { gl.delete_texture(atlas.texture) };
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.drop_atlas(gl);
        for layer in [
            &mut self.models,
            &mut self.decals,
            &mut self.portals,
            &mut self.effects,
            &mut self.cracks,
        ] {
            layer.ring.destroy(gl);
        }
        for shader in [&self.shader, &self.portal_shader] {
            // SAFETY: deletes this renderer's own programs once, with the context current.
            unsafe { gl.delete_program(shader.program) };
        }
    }
}

impl Atlas {
    fn new(gl: &glow::Context, image: &Arc<BlockEntityAtlasImage>) -> Result<Self, String> {
        let [width, height] = image.size.map(|side| side as i32);
        // SAFETY: the context is current, and the static pixels fill the static rows.
        let texture = unsafe {
            let texture = gl.create_texture()?;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for (parameter, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
            }
            gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, width, height);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                gl.delete_texture(texture);
                return Err(format!("block entity atlas {width}x{height}: 0x{error:x}"));
            }
            texture
        };
        let atlas = Self {
            texture,
            image: Arc::clone(image),
            canvases: HashMap::new(),
        };
        atlas.write(
            gl,
            [0, 0],
            [image.size[0], image.static_height],
            &image.static_rgba8,
        );
        Ok(atlas)
    }

    /// Writes the texts and maps that `canvases` adds or repaints.
    fn show(&mut self, gl: &glow::Context, canvases: &[DynamicCanvas]) {
        if canvases.is_empty() {
            self.canvases.clear();
            return;
        }
        let mut shown = HashMap::with_capacity(canvases.len());
        for canvas in canvases {
            let cell = (canvas.origin, canvas.size);
            let held = self.canvases.get(&cell);
            if !held.is_some_and(|held| Arc::ptr_eq(held, &canvas.rgba8)) {
                let [x, y] = canvas.origin;
                let origin = [x, self.image.static_height + y];
                self.write(gl, origin, canvas.size, &canvas.rgba8);
            }
            shown.insert(cell, Arc::clone(&canvas.rgba8));
        }
        self.canvases = shown;
    }

    fn write(&self, gl: &glow::Context, [x, y]: [u32; 2], [w, h]: [u32; 2], rgba8: &[u8]) {
        debug_assert_eq!(rgba8.len(), w as usize * h as usize * 4);
        // SAFETY: the context is current, and `rgba8` fills the rectangle inside the texture.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                x as i32,
                y as i32,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba8)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_attributes_cover_a_whole_vertex() {
        let words: i32 = VERTEX
            .iter()
            .map(|attribute| match attribute {
                Attribute::Floats(count) => *count,
                Attribute::Word => 1,
            })
            .sum();
        assert_eq!(words as usize * 4, size_of::<BlockEntityVertex>());
    }
}
