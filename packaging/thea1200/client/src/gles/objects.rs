//! Draws items, falling blocks, thrown things and the player's hand.

use super::WorldView;
use super::textures::GpuTerrainTextures;
use super::ui::link_program;
use crate::model::Model;
use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};
use glow::HasContext as _;
use render_model::dropped_item::ItemMeshVertex;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::mem::offset_of;
use std::sync::{Arc, Weak};

/// Buffers used in turn, so that an upload never waits for the GPU to finish the last frame.
const INSTANCE_BUFFERS: usize = 4;

/// How the brightness of an item's face depends on its direction: the share of up and down, of
/// east and west, and of south and north, and what all faces get.
const ITEM_SHADE: [f32; 4] = [0.25, 0.0, 0.0, 0.5];

/// The vertical angle that the hand is seen at, whatever the world is seen at, and how far away
/// it still shows.
const HAND_VIEW_DEGREES: f32 = 70.0;
const HAND_DEPTH_BLOCKS: f32 = 10.0;

const VERTEX_SHADER: &str = r#"
uniform mat4 u_view_proj;
uniform mat3 u_world_axes;
uniform vec2 u_fog_range;
uniform sampler2D u_lightmap;
layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec3 a_normal;
layout(location = 3) in uint a_picture;
layout(location = 4) in vec4 a_color;
layout(location = 5) in vec4 a_row_x;
layout(location = 6) in vec4 a_row_y;
layout(location = 7) in vec4 a_row_z;
layout(location = 8) in vec4 a_overlay;
layout(location = 9) in vec4 a_light;

out vec2 v_uv;
flat out float v_picture;
out vec4 v_color;
flat out vec4 v_overlay;
out vec3 v_light;
out float v_fog;

void main() {
    vec4 at = vec4(a_position, 1.0);
    vec3 relative = vec3(dot(a_row_x, at), dot(a_row_y, at), dot(a_row_z, at));
    vec3 normal = normalize(u_world_axes * vec3(
        dot(a_row_x.xyz, a_normal), dot(a_row_y.xyz, a_normal), dot(a_row_z.xyz, a_normal)));
    gl_Position = u_view_proj * vec4(relative, 1.0);
    v_uv = a_uv;
    v_picture = float(a_picture);
    v_color = a_color;
    v_overlay = a_overlay;
    v_light = vec3(1.0);
    if (a_light.z < OWN_LIGHT) {
        vec4 shade = a_light.z < FIGURE_LIGHT ? ITEM_SHADE : FIGURE_SHADE;
        v_light = textureLod(u_lightmap, (a_light.xy + 0.5) / 16.0, 0.0).rgb
            * ((1.0 + normal.y) * shade.x + normal.x * normal.x * shade.y
                + normal.z * normal.z * shade.z + shade.w);
    }
    v_fog = clamp((length(relative) - u_fog_range.x) / (u_fog_range.y - u_fog_range.x), 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"
precision highp sampler2DArray;
uniform sampler2DArray u_pictures;
uniform vec3 u_fog_color;

in vec2 v_uv;
flat in float v_picture;
in vec4 v_color;
flat in vec4 v_overlay;
in vec3 v_light;
in float v_fog;
out vec4 o_color;

void main() {
    vec4 color = texture(u_pictures, vec3(v_uv, v_picture)) * v_color;
    if (color.a < 0.1) {
        discard;
    }
    vec3 lit = mix(color.rgb, v_overlay.rgb, v_overlay.a) * v_light;
    o_color = vec4(mix(lit, u_fog_color, v_fog), color.a);
}
"#;

/// Block and sky light.
pub type Levels = (u8, u8);

/// What lights a model, and how its faces differ in brightness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// An item or a block in the light of the world.
    Item(Levels),
    /// A figure or its like in the light of the world.
    Figure(Levels),
    /// The model shines by itself, the same on all sides.
    Own,
}

/// The third number of `a_light`.
const ITEM_LIGHT: u8 = 0;
const FIGURE_LIGHT: u8 = 1;
const OWN_LIGHT: u8 = 2;

impl Light {
    fn packed(self) -> [u8; 4] {
        match self {
            Self::Item((block, sky)) => [block, sky, ITEM_LIGHT, 0],
            Self::Figure((block, sky)) => [block, sky, FIGURE_LIGHT, 0],
            Self::Own => [0, 0, OWN_LIGHT, 0],
        }
    }
}

/// One copy of a model.
#[derive(Clone, Debug)]
pub struct Draw {
    pub model: Arc<Model>,
    /// Moves the model to its place around the camera, along the axes of the world. The hand is
    /// along those of the camera, which looks toward -Z.
    pub pose: Mat4,
    pub light: Light,
    /// A color that lies over the model, and how much of the model it hides.
    pub overlay: [u8; 4],
}

/// A copy of a model as the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    rows: [[f32; 4]; 3],
    overlay: [u8; 4],
    light: [u8; 4],
}

impl From<&Draw> for Instance {
    fn from(draw: &Draw) -> Self {
        let [x, y, z, _] = draw.pose.transpose().to_cols_array_2d();
        Self {
            rows: [x, y, z],
            overlay: draw.overlay,
            light: draw.light.packed(),
        }
    }
}

/// A model on the GPU, for as long as someone else still holds it.
struct GpuModel {
    source: Weak<Model>,
    layout: glow::VertexArray,
    vertices: glow::Buffer,
    pictures: glow::Texture,
}

pub struct ObjectRenderer {
    program: glow::Program,
    u_view_proj: Option<glow::UniformLocation>,
    u_world_axes: Option<glow::UniformLocation>,
    u_fog_range: Option<glow::UniformLocation>,
    u_fog_color: Option<glow::UniformLocation>,
    /// By the address of the model, which stays taken while `source` exists.
    models: HashMap<*const Model, GpuModel>,
    buffers: [glow::Buffer; INSTANCE_BUFFERS],
    next_buffer: usize,
    instances: Vec<Instance>,
}

impl ObjectRenderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let [y, x, z, ambient, _] = render_api::ACTOR_SHADE_COEFFICIENTS;
        let vec4 = |[x, y, z, w]: [f32; 4]| format!("vec4({x:?}, {y:?}, {z:?}, {w:?})");
        let header = format!(
            "#version 300 es
precision highp float;
const float FIGURE_LIGHT = {FIGURE_LIGHT}.0 - 0.5;
const float OWN_LIGHT = {OWN_LIGHT}.0 - 0.5;
const vec4 ITEM_SHADE = {};
const vec4 FIGURE_SHADE = {};
",
            vec4(ITEM_SHADE),
            vec4([y, x, z, ambient]),
        );
        // SAFETY: the context is current.
        unsafe {
            let program = link_program(
                gl,
                &format!("{header}{VERTEX_SHADER}"),
                &format!("{header}{FRAGMENT_SHADER}"),
            )?;
            gl.use_program(Some(program));
            for (name, unit) in [("u_pictures", 0), ("u_lightmap", 1)] {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit);
            }
            let uniform = |name| gl.get_uniform_location(program, name);
            Ok(Self {
                program,
                u_view_proj: uniform("u_view_proj"),
                u_world_axes: uniform("u_world_axes"),
                u_fog_range: uniform("u_fog_range"),
                u_fog_color: uniform("u_fog_color"),
                models: HashMap::new(),
                buffers: [
                    gl.create_buffer()?,
                    gl.create_buffer()?,
                    gl.create_buffer()?,
                    gl.create_buffer()?,
                ],
                next_buffer: 0,
                instances: Vec::new(),
            })
        }
    }

    /// Draws the objects of the world. Copies of a model that follow each other are fastest.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        view: &WorldView,
        draws: &[Draw],
    ) {
        self.forget_unused(gl);
        self.draw_all(gl, textures, view, Mat3::IDENTITY, draws);
    }

    /// Draws the hand over everything else, in a window `aspect` times as wide as it is high.
    pub fn draw_hand(
        &mut self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        hand: &Draw,
        world_from_camera: Mat3,
        aspect: f32,
    ) {
        let view = WorldView {
            camera: Vec3::ZERO,
            view_proj: glam::camera::rh::proj::opengl::perspective(
                HAND_VIEW_DEGREES.to_radians(),
                aspect.max(0.25),
                render_api::CAMERA_NEAR_PLANE_BLOCKS,
                HAND_DEPTH_BLOCKS,
            ),
            fog_range: [2.0 * HAND_DEPTH_BLOCKS, 3.0 * HAND_DEPTH_BLOCKS],
            fog_color: [0.0; 3],
        };
        // SAFETY: the context is current. Without its depth, the world cannot cut into the hand.
        unsafe {
            gl.depth_mask(true);
            gl.clear(glow::DEPTH_BUFFER_BIT);
        }
        let hand = std::slice::from_ref(hand);
        self.draw_all(gl, textures, &view, world_from_camera, hand);
    }

    fn draw_all(
        &mut self,
        gl: &glow::Context,
        textures: &GpuTerrainTextures,
        view: &WorldView,
        world_axes: Mat3,
        draws: &[Draw],
    ) {
        if draws.is_empty() {
            return;
        }
        self.instances.clear();
        self.instances.extend(draws.iter().map(Instance::from));
        self.next_buffer = (self.next_buffer + 1) % INSTANCE_BUFFERS;
        let buffer = self.buffers[self.next_buffer];
        textures.bind_lightmap(gl, 1);
        // SAFETY: the context is current, and the upload copies the slice.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(&self.instances),
                glow::DYNAMIC_DRAW,
            );
            gl.use_program(Some(self.program));
            gl.uniform_matrix_4_f32_slice(
                self.u_view_proj.as_ref(),
                false,
                &view.view_proj.to_cols_array(),
            );
            gl.uniform_matrix_3_f32_slice(
                self.u_world_axes.as_ref(),
                false,
                &world_axes.to_cols_array(),
            );
            gl.uniform_2_f32_slice(self.u_fog_range.as_ref(), &view.fog_range);
            gl.uniform_3_f32_slice(self.u_fog_color.as_ref(), &view.fog_color);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.cull_face(glow::BACK);
            gl.active_texture(glow::TEXTURE0);
        }
        let mut first = 0;
        for copies in draws.chunk_by(|one, next| Arc::ptr_eq(&one.model, &next.model)) {
            let model = &copies[0].model;
            if let Some(uploaded) = self.uploaded(gl, model) {
                let (layout, pictures) = (uploaded.layout, uploaded.pictures);
                // SAFETY: the context is current; the buffer holds `copies` from `first` on, and
                // the model's buffer holds its vertices.
                unsafe {
                    if model.closed {
                        gl.enable(glow::CULL_FACE);
                    } else {
                        gl.disable(glow::CULL_FACE);
                    }
                    gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(pictures));
                    gl.bind_vertex_array(Some(layout));
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                    point_at_instances(gl, first * size_of::<Instance>());
                    gl.draw_arrays_instanced(
                        glow::TRIANGLES,
                        0,
                        model.vertices.len() as i32,
                        copies.len() as i32,
                    );
                }
            }
            first += copies.len();
        }
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.bind_vertex_array(None);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
        }
    }

    /// `model` on the GPU, or `None` if it does not fit there.
    fn uploaded(&mut self, gl: &glow::Context, model: &Arc<Model>) -> Option<&GpuModel> {
        let uploaded = match self.models.entry(Arc::as_ptr(model)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(upload(gl, model).ok()?),
        };
        Some(uploaded)
    }

    /// Frees the models that nobody can draw any more.
    fn forget_unused(&mut self, gl: &glow::Context) {
        self.models.retain(|_, model| {
            let used = model.source.strong_count() > 0;
            if !used {
                model.free(gl);
            }
            used
        });
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        for (_, model) in self.models.drain() {
            model.free(gl);
        }
        // SAFETY: deletes this renderer's own objects once, with the context current.
        unsafe {
            for buffer in self.buffers {
                gl.delete_buffer(buffer);
            }
            gl.delete_program(self.program);
        }
    }
}

impl GpuModel {
    fn free(&self, gl: &glow::Context) {
        // SAFETY: the context is current, and the caller forgets these objects.
        unsafe {
            gl.delete_vertex_array(self.layout);
            gl.delete_buffer(self.vertices);
            gl.delete_texture(self.pictures);
        }
    }
}

fn upload(gl: &glow::Context, model: &Arc<Model>) -> Result<GpuModel, String> {
    let side = model.picture_side as i32;
    let pictures = model.pictures.len() / (side as usize * side as usize * 4).max(1);
    let stride = size_of::<ItemMeshVertex>() as i32;
    // SAFETY: the context is current; the calls copy the slices, whose sizes the attributes and
    // the texture's dimensions describe.
    unsafe {
        let uploaded = GpuModel {
            source: Arc::downgrade(model),
            layout: gl.create_vertex_array()?,
            vertices: gl.create_buffer()?,
            pictures: gl.create_texture()?,
        };
        gl.bind_vertex_array(Some(uploaded.layout));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(uploaded.vertices));
        gl.buffer_data_u8_slice(
            glow::ARRAY_BUFFER,
            bytemuck::cast_slice(&model.vertices),
            glow::STATIC_DRAW,
        );
        let floats = [
            (0, 3, offset_of!(ItemMeshVertex, position)),
            (1, 2, offset_of!(ItemMeshVertex, uv)),
            (2, 3, offset_of!(ItemMeshVertex, normal)),
        ];
        for (location, count, offset) in floats {
            gl.enable_vertex_attrib_array(location);
            let offset = offset as i32;
            gl.vertex_attrib_pointer_f32(location, count, glow::FLOAT, false, stride, offset);
        }
        gl.enable_vertex_attrib_array(3);
        let layer = offset_of!(ItemMeshVertex, layer) as i32;
        gl.vertex_attrib_pointer_i32(3, 1, glow::UNSIGNED_INT, stride, layer);
        gl.enable_vertex_attrib_array(4);
        let color = offset_of!(ItemMeshVertex, color) as i32;
        gl.vertex_attrib_pointer_f32(4, 4, glow::UNSIGNED_BYTE, true, stride, color);
        for location in 5..=9 {
            gl.enable_vertex_attrib_array(location);
            gl.vertex_attrib_divisor(location, 1);
        }
        gl.bind_vertex_array(None);

        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(uploaded.pictures));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.tex_image_3d(
            glow::TEXTURE_2D_ARRAY,
            0,
            glow::RGBA8 as i32,
            side,
            side,
            pictures as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&model.pictures)),
        );
        for (parameter, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D_ARRAY, parameter, value as i32);
        }
        Ok(uploaded)
    }
}

/// Reads the copies from byte `start` of the bound buffer on.
///
/// # Safety
/// The context is current, with the layout of a model and a buffer of instances bound.
unsafe fn point_at_instances(gl: &glow::Context, start: usize) {
    let stride = size_of::<Instance>() as i32;
    let at = |offset: usize| (start + offset) as i32;
    // SAFETY: the offsets are those of whole fields, as the caller's buffer has them.
    unsafe {
        for row in 0..3 {
            let offset = at(offset_of!(Instance, rows) + row * size_of::<[f32; 4]>());
            gl.vertex_attrib_pointer_f32(5 + row as u32, 4, glow::FLOAT, false, stride, offset);
        }
        let overlay = at(offset_of!(Instance, overlay));
        gl.vertex_attrib_pointer_f32(8, 4, glow::UNSIGNED_BYTE, true, stride, overlay);
        let light = at(offset_of!(Instance, light));
        gl.vertex_attrib_pointer_f32(9, 4, glow::UNSIGNED_BYTE, false, stride, light);
    }
}
