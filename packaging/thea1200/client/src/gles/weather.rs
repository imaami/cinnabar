//! Draws rain, snow and lightning.

use super::WorldView;
use super::ring::{Attribute, VertexRing};
use super::sky::upload_rgba_texture;
use super::textures::GpuTerrainTextures;
use super::ui::link_program;
use assets::weather_textures::WeatherImage;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use glow::HasContext as _;
use particle_routing::PrecipitationCadence;
use render_model::{
    BoltRecord, OCCLUSION_BLOCKED, OCCLUSION_SIDE, OcclusionGrid, PARTICLE_BOX, PARTICLE_POOL,
    PrecipitationLayerRecord, RAIN_PARAMS, SNOW_PARAMS, particle_mesh,
    precipitation_forward_offset,
};

/// The height of the projection that the widths of drops and flakes are made for.
const REFERENCE_HEIGHT: f32 = 1.778_341;
/// Any number gives drops that are scattered evenly.
const MESH_SEED: u64 = 0x7261_696e;
const CORNERS: u16 = 4;
/// The corners of both triangles of a drop.
const TRIANGLES: [u16; 6] = [0, 1, 2, 0, 2, 3];

/// Drops and flakes fill a box around the point that the camera looks at, and whatever leaves it on
/// one side comes back on the other. None shows below what it lands on.
const FALL_VERTEX_SHADER: &str = r#"
uniform mat4 u_view_proj;
uniform vec3 u_eye;
uniform vec3 u_corner;
uniform vec3 u_base;
uniform vec3 u_streak;
uniform float u_width;
uniform vec4 u_cell;
uniform int u_plane;
uniform vec2 u_fog_range;
uniform highp isampler2D u_heights;
uniform sampler2D u_lightmap;
layout(location = 0) in vec4 a_drop;

out vec2 v_uv;
flat out vec3 v_light;
out float v_fog;

bool lands_above(vec3 place) {
    ivec2 column = ivec2(floor(place.xz));
    if (any(lessThan(column, ivec2(0))) || any(greaterThanEqual(column, ivec2(SIDE)))) {
        return false;
    }
    int height = texelFetch(u_heights, ivec2(column.x, column.y + u_plane), 0).r;
    return height == BLOCKED || place.y - 0.5 < float(height);
}

void main() {
    vec3 start = mod(a_drop.xyz + u_base, BOX) + u_corner;
    if (lands_above(start + u_eye)) {
        // Out of sight.
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }
    int corner = gl_VertexID & 3;
    vec2 at = vec2(float(corner == 1 || corner == 2), float(corner >= 2));
    vec4 tail = u_view_proj * vec4(start, 1.0);
    vec4 tip = u_view_proj * vec4(start + u_streak, 1.0);
    vec2 along = tip.xy / tip.w - tail.xy / tail.w;
    vec2 across = dot(along, along) > 1.0e-20 ? normalize(vec2(-along.y, along.x)) : vec2(1.0, 0.0);
    gl_Position = mix(tip, tail, at.y);
    gl_Position.xy += across * (0.5 - at.x) * u_width;
    v_uv = u_cell.xy + (at + vec2(a_drop.w, 0.0)) * u_cell.zw;
    v_light = textureLod(u_lightmap, vec2(0.5, 15.5) / 16.0, 0.0).rgb;
    v_fog = clamp((length(start) - u_fog_range.x) / (u_fog_range.y - u_fog_range.x), 0.0, 1.0);
}
"#;

const FALL_FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;
uniform sampler2D u_sheet;
uniform vec3 u_fog_color;

in vec2 v_uv;
flat in vec3 v_light;
in float v_fog;
out vec4 o_color;

void main() {
    vec4 color = texture(u_sheet, v_uv);
    o_color = vec4(mix(color.rgb * v_light, u_fog_color, v_fog), color.a);
}
"#;

const BOLT_VERTEX_SHADER: &str = r#"#version 300 es
precision highp float;
uniform mat4 u_view_proj;
layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_glow;

out vec2 v_glow;

void main() {
    gl_Position = u_view_proj * vec4(a_position, 1.0);
    // Bolts reach higher than the blocks that the projection is made for.
    gl_Position.z = min(gl_Position.z, gl_Position.w);
    v_glow = a_glow;
}
"#;

const BOLT_FRAGMENT_SHADER: &str = r#"#version 300 es
precision highp float;
in vec2 v_glow;
out vec4 o_color;

void main() {
    o_color = vec4(vec3(0.85, 0.9, 1.0) * v_glow.y * (1.0 - v_glow.x * v_glow.x), 1.0);
}
"#;

/// A corner of a bolt's ribbon, relative to the camera.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct BoltVertex {
    position: [f32; 3],
    /// How far the corner is from the middle of the ribbon, from -1 to 1.
    across: f32,
    brightness: f32,
}

/// The ribbons of `bolts`, turned toward a camera at `eye`.
fn ribbons(bolts: &[BoltRecord], eye: Vec3, vertices: &mut Vec<BoltVertex>) {
    vertices.clear();
    for bolt in bolts {
        let [start, end] = [bolt.start, bolt.end].map(|end| Vec3::from(end) - eye);
        let side = (end - start).cross(-(start + end)).normalize_or(Vec3::X) * bolt.half_width;
        let corner = |end: Vec3, across: f32| BoltVertex {
            position: (end + side * across).to_array(),
            across,
            brightness: bolt.intensity,
        };
        let corners = [
            corner(start, -1.0),
            corner(start, 1.0),
            corner(end, 1.0),
            corner(end, -1.0),
        ];
        vertices.extend(TRIANGLES.map(|index| corners[usize::from(index)]));
    }
}

/// Blue streaks and white flakes that stand in for the game's pictures.
fn plain_sheet() -> WeatherImage {
    const SIDE: usize = 32;
    let mut rgba8 = vec![0; SIDE * SIDE * 4];
    for (params, color, columns, rows) in [
        (RAIN_PARAMS, [68, 101, 193, 153], 1..2, 0..16),
        (SNOW_PARAMS, [255, 255, 255, 255], 1..3, 1..3),
    ] {
        let [_, top, width, _] = params.uv_rect.map(|part| (part * SIDE as f32) as usize);
        for y in rows {
            for x in (0..SIDE).filter(|x| columns.contains(&(x % width))) {
                let pixel = (top + y) * SIDE + x;
                rgba8[pixel * 4..][..4].copy_from_slice(&color);
            }
        }
    }
    WeatherImage {
        width: SIDE as u32,
        height: SIDE as u32,
        rgba8: rgba8.into(),
    }
}

/// The program that draws drops and flakes.
struct Fall {
    program: glow::Program,
    u_view_proj: Option<glow::UniformLocation>,
    u_eye: Option<glow::UniformLocation>,
    u_corner: Option<glow::UniformLocation>,
    u_base: Option<glow::UniformLocation>,
    u_streak: Option<glow::UniformLocation>,
    u_width: Option<glow::UniformLocation>,
    u_cell: Option<glow::UniformLocation>,
    u_plane: Option<glow::UniformLocation>,
    u_fog_range: Option<glow::UniformLocation>,
    u_fog_color: Option<glow::UniformLocation>,
}

impl Fall {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let header = format!(
            "#version 300 es
precision highp float;
precision highp int;
const float BOX = {PARTICLE_BOX:?};
const int SIDE = {OCCLUSION_SIDE};
const int BLOCKED = {OCCLUSION_BLOCKED};
"
        );
        // SAFETY: the context is current.
        unsafe {
            let program = link_program(
                gl,
                &format!("{header}{FALL_VERTEX_SHADER}"),
                FALL_FRAGMENT_SHADER,
            )?;
            gl.use_program(Some(program));
            for (name, unit) in [("u_sheet", 0), ("u_lightmap", 1), ("u_heights", 2)] {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit);
            }
            let uniform = |name| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                u_view_proj: uniform("u_view_proj"),
                u_eye: uniform("u_eye"),
                u_corner: uniform("u_corner"),
                u_base: uniform("u_base"),
                u_streak: uniform("u_streak"),
                u_width: uniform("u_width"),
                u_cell: uniform("u_cell"),
                u_plane: uniform("u_plane"),
                u_fog_range: uniform("u_fog_range"),
                u_fog_color: uniform("u_fog_color"),
            })
        }
    }
}

pub struct WeatherRenderer {
    fall: Fall,
    /// Four corners for each drop, and the triangles between them.
    drops: glow::VertexArray,
    buffers: [glow::Buffer; 2],
    sheet: glow::Texture,
    /// What rain lands on, above what snow lands on.
    heights: glow::Texture,
    /// What `heights` holds.
    grid: Option<OcclusionGrid>,
    layers: Vec<PrecipitationLayerRecord>,
    bolt_program: glow::Program,
    u_bolt_view_proj: Option<glow::UniformLocation>,
    bolts: VertexRing,
    ribbons: Vec<BoltVertex>,
}

impl WeatherRenderer {
    /// Takes drops and flakes from `sheet`, if the game's picture is there.
    pub fn new(gl: &glow::Context, sheet: Option<&WeatherImage>) -> Result<Self, String> {
        let plain;
        let sheet = match sheet {
            Some(sheet) => sheet,
            None => {
                plain = plain_sheet();
                &plain
            }
        };
        let mut mesh = particle_mesh(MESH_SEED);
        mesh.truncate(PARTICLE_POOL as usize);
        let vertices: Vec<[f32; 4]> = mesh
            .iter()
            .flat_map(|drop| [*drop; CORNERS as usize])
            .collect();
        let indices: Vec<u16> = (0..PARTICLE_POOL as u16)
            .flat_map(|drop| TRIANGLES.map(|corner| drop * CORNERS + corner))
            .collect();
        let fall = Fall::new(gl)?;
        // SAFETY: the context is current; the buffers are copied, and the layout describes them.
        unsafe {
            let drops = gl.create_vertex_array()?;
            let buffers = [gl.create_buffer()?, gl.create_buffer()?];
            gl.bind_vertex_array(Some(drops));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers[0]));
            let bytes = bytemuck::cast_slice(&vertices);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, 0, 0);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffers[1]));
            let bytes = bytemuck::cast_slice(&indices);
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            gl.bind_vertex_array(None);

            gl.active_texture(glow::TEXTURE0);
            let sheet = upload_rgba_texture(gl, sheet.width, sheet.height, &sheet.rgba8)?;
            let heights = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(heights));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::R32I as i32,
                OCCLUSION_SIDE,
                2 * OCCLUSION_SIDE,
                0,
                glow::RED_INTEGER,
                glow::INT,
                glow::PixelUnpackData::Slice(None),
            );
            for (parameter, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
            }
            let bolt_program = link_program(gl, BOLT_VERTEX_SHADER, BOLT_FRAGMENT_SHADER)?;
            Ok(Self {
                fall,
                drops,
                buffers,
                sheet,
                heights,
                grid: None,
                layers: Vec::new(),
                bolt_program,
                u_bolt_view_proj: gl.get_uniform_location(bolt_program, "u_view_proj"),
                bolts: VertexRing::new(gl, &[Attribute::Floats(3), Attribute::Floats(2)])?,
                ribbons: Vec::new(),
            })
        }
    }

    /// Draws `bolts` and the rain and snow of `falling`, `partial_tick` after its last tick, into a
    /// finished world.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        view: &WorldView,
        falling: Option<&PrecipitationCadence>,
        bolts: &[BoltRecord],
        partial_tick: f32,
    ) {
        if falling.is_none() && bolts.is_empty() {
            return;
        }
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(false);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
        }
        if !bolts.is_empty() {
            self.draw_bolts(gl, view, bolts);
        }
        if let Some(falling) = falling {
            self.draw_fall(gl, textures, view, falling, partial_tick);
        }
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
        }
    }

    fn draw_bolts(&mut self, gl: &glow::Context, view: &WorldView, bolts: &[BoltRecord]) {
        ribbons(bolts, view.camera, &mut self.ribbons);
        self.bolts.write(gl, &self.ribbons);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.use_program(Some(self.bolt_program));
            let view_proj = view.view_proj.to_cols_array();
            gl.uniform_matrix_4_f32_slice(self.u_bolt_view_proj.as_ref(), false, &view_proj);
            gl.blend_func(glow::ONE, glow::ONE);
        }
        self.bolts.draw(gl);
    }

    fn draw_fall(
        &mut self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        view: &WorldView,
        falling: &PrecipitationCadence,
        partial_tick: f32,
    ) {
        // A projection keeps the height's scale in its second row, and its fourth looks ahead.
        let [height, ahead] = [1, 3].map(|row| view.view_proj.row(row).truncate());
        let offset = precipitation_forward_offset(ahead.normalize_or(Vec3::Z).to_array());
        let camera = view.camera.as_dvec3().to_array();
        let layers = &mut self.layers;
        falling.sim().frame(camera, offset, partial_tick, layers);
        if layers.is_empty() {
            return;
        }
        textures.bind_lightmap(gl, 1);
        self.follow_ground(gl, falling.grid());
        let [x, z] = falling.grid().origin;
        let eye = view.camera - Vec3::new(x as f32, 0.0, z as f32);
        let corner = Vec3::from(offset) - Vec3::splat(PARTICLE_BOX / 2.0);
        let (layers, fall) = (&self.layers, &self.fall);
        // SAFETY: the context is current, and the buffers hold all drops and triangles.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.sheet));
            gl.use_program(Some(fall.program));
            let view_proj = view.view_proj.to_cols_array();
            gl.uniform_matrix_4_f32_slice(fall.u_view_proj.as_ref(), false, &view_proj);
            gl.uniform_3_f32_slice(fall.u_eye.as_ref(), &eye.to_array());
            gl.uniform_3_f32_slice(fall.u_corner.as_ref(), &corner.to_array());
            gl.uniform_2_f32_slice(fall.u_fog_range.as_ref(), &view.fog_range);
            gl.uniform_3_f32_slice(fall.u_fog_color.as_ref(), &view.fog_color);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_vertex_array(Some(self.drops));
            for layer in layers {
                let [width, length] = layer.dimensions;
                let streak = Vec3::from_slice(&layer.velocity) * length;
                gl.uniform_3_f32_slice(fall.u_base.as_ref(), &layer.base_offset[..3]);
                gl.uniform_3_f32_slice(fall.u_streak.as_ref(), &streak.to_array());
                let width = width * height.length() / REFERENCE_HEIGHT;
                gl.uniform_1_f32(fall.u_width.as_ref(), width);
                gl.uniform_4_f32_slice(fall.u_cell.as_ref(), &layer.uv_rect);
                let plane = layer.kind as i32 * OCCLUSION_SIDE;
                gl.uniform_1_i32(fall.u_plane.as_ref(), plane);
                let drops = layer.particle_count.min(PARTICLE_POOL) as i32;
                let count = drops * TRIANGLES.len() as i32;
                gl.draw_elements(glow::TRIANGLES, count, glow::UNSIGNED_SHORT, 0);
            }
            gl.bind_vertex_array(None);
        }
    }

    /// Binds the heights of `grid`, which seldom change from frame to frame.
    fn follow_ground(&mut self, gl: &glow::Context, grid: &OcclusionGrid) {
        // SAFETY: the context is current, and the grid covers the texture exactly.
        unsafe {
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.heights));
            if self.grid.as_ref() == Some(grid) {
                return;
            }
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                OCCLUSION_SIDE,
                2 * OCCLUSION_SIDE,
                glow::RED_INTEGER,
                glow::INT,
                glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&grid.heights))),
            );
        }
        self.grid = Some(grid.clone());
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.bolts.destroy(gl);
        // SAFETY: deletes this renderer's own objects once, with the context current.
        unsafe {
            for texture in [self.sheet, self.heights] {
                gl.delete_texture(texture);
            }
            for buffer in self.buffers {
                gl.delete_buffer(buffer);
            }
            gl.delete_vertex_array(self.drops);
            gl.delete_program(self.fall.program);
            gl.delete_program(self.bolt_program);
        }
    }
}

// A drop's corners are numbered with 16 bits.
const _: () = assert!(PARTICLE_POOL * CORNERS as u32 <= 1 << 16);

#[cfg(test)]
mod tests {
    use super::*;

    /// Lightning is as wide as it is meant to be from wherever one looks at it.
    #[test]
    fn a_bolt_faces_the_eye() {
        let bolt = BoltRecord {
            start: [10.0, 100.0, 10.0],
            half_width: 0.5,
            end: [10.0, 60.0, 10.0],
            intensity: 0.6,
        };
        let mut vertices = Vec::new();
        for eye in [Vec3::new(0.0, 70.0, 10.0), Vec3::new(40.0, 62.0, -20.0)] {
            ribbons(&[bolt], eye, &mut vertices);
            assert_eq!(vertices.len(), TRIANGLES.len());
            let corner = |index: usize| Vec3::from(vertices[index].position) + eye;
            let (left, right) = (corner(0), corner(1));
            assert!((left.distance(right) - 1.0).abs() < 1.0e-5);
            let middle = (left + right) / 2.0;
            assert!(middle.distance(Vec3::from(bolt.start)) < 1.0e-5);
            let across = (right - left).normalize();
            let sight = Vec3::new(10.0, 80.0, 10.0) - eye;
            assert!(across.dot(sight.normalize()).abs() < 1.0e-5);
            assert!(vertices.iter().all(|vertex| vertex.brightness == 0.6));
        }
    }

    /// Each of the eight pictures of a drop or a flake shows something but not a whole rectangle.
    #[test]
    fn made_up_rain_and_snow_can_be_seen() {
        let sheet = plain_sheet();
        let side = sheet.width as f32;
        for params in [RAIN_PARAMS, SNOW_PARAMS] {
            let [left, top, width, height] = params.uv_rect.map(|part| part * side);
            for picture in 0..8 {
                let left = left + picture as f32 * width;
                let covered = (0..(width * height) as usize).filter(|pixel| {
                    let x = left as usize + pixel % width as usize;
                    let y = top as usize + pixel / width as usize;
                    sheet.rgba8[(y * sheet.width as usize + x) * 4 + 3] > 0
                });
                let covered = covered.count() as f32 / (width * height);
                assert!((0.1..0.5).contains(&covered), "{picture}: {covered}");
            }
        }
    }
}
