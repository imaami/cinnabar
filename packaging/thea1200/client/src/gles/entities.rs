//! OpenGL ES 3.0 renderer for block selection outlines, mining cracks, dropped items,
//! remote actors/mobs and the first-person held arm or block.

use crate::gles::textures::GpuTerrainTextures;
use assets::{BlockFace, NetworkIdMode, RuntimeAssets, VisualKind};
use bytemuck::{Pod, Zeroable};
use client_world::{DroppedItemView, WorldAuthority};
use glam::{Mat4, Vec3};
use glow::HasContext as _;
use std::f32::consts::PI;

const COLOR_VERT: &str = r#"#version 300 es
precision highp float;

uniform mat4 u_view_proj;
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec4 a_color;

out vec4 v_color;

void main() {
    gl_Position = u_view_proj * vec4(a_pos, 1.0);
    v_color = a_color;
}
"#;

const COLOR_FRAG: &str = r#"#version 300 es
precision highp float;

in vec4 v_color;
out vec4 o_color;

void main() {
    o_color = v_color;
}
"#;

const HAND_VERT: &str = r#"#version 300 es
precision highp float;

uniform mat4 u_mvp;
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in float a_layer;
layout(location = 3) in float a_shade;

out vec2 v_uv;
flat out float v_layer;
out float v_shade;

void main() {
    gl_Position = u_mvp * vec4(a_pos, 1.0);
    v_uv = a_uv;
    v_layer = a_layer;
    v_shade = a_shade;
}
"#;

const HAND_FRAG: &str = r#"#version 300 es
precision highp float;
precision highp sampler2DArray;

uniform sampler2DArray u_textures;
uniform vec3 u_tint;

in vec2 v_uv;
flat in float v_layer;
in float v_shade;
out vec4 o_color;

void main() {
    vec4 tex = texture(u_textures, vec3(v_uv, v_layer));
    if (tex.a < 0.1) {
        discard;
    }
    o_color = vec4(tex.rgb * u_tint * v_shade, tex.a);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ColorVertex {
    pos: [f32; 3],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct HandCubeVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    layer: f32,
    shade: f32,
}

// 6 slots for color (up to 2 uploads/frame * 3 frames in flight) and 3 for the held block.
const COLOR_RING_SLOTS: usize = 6;
const HAND_RING_SLOTS: usize = 3;
const INITIAL_COLOR_VBO_BYTES: usize = 32 * 1024;
const INITIAL_HAND_VBO_BYTES: usize = 4 * 1024;

/// Renders selection outlines, mining cracks, dropped items, remote actors and the held hand/block.
pub struct EntityRenderer {
    color_program: glow::Program,
    color_vaos: [glow::VertexArray; COLOR_RING_SLOTS],
    color_vbos: [glow::Buffer; COLOR_RING_SLOTS],
    color_caps: [usize; COLOR_RING_SLOTS],
    color_ring: usize,
    u_color_vp: glow::UniformLocation,

    hand_program: glow::Program,
    hand_vaos: [glow::VertexArray; HAND_RING_SLOTS],
    hand_vbos: [glow::Buffer; HAND_RING_SLOTS],
    hand_caps: [usize; HAND_RING_SLOTS],
    hand_ring: usize,
    u_hand_mvp: glow::UniformLocation,
    u_hand_tint: glow::UniformLocation,

    lines: Vec<ColorVertex>,
    tris: Vec<ColorVertex>,
    hand_verts: Vec<HandCubeVertex>,
    dropped_scratch: Vec<DroppedItemView>,
}

impl EntityRenderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: current GLES 3.0 context on the owning main thread.
        unsafe {
            let color_program = link_program(gl, COLOR_VERT, COLOR_FRAG)?;
            let u_color_vp = gl
                .get_uniform_location(color_program, "u_view_proj")
                .ok_or("missing u_view_proj")?;
            let c_stride = size_of::<ColorVertex>() as i32;
            let mut color_vaos_vec = Vec::with_capacity(COLOR_RING_SLOTS);
            let mut color_vbos_vec = Vec::with_capacity(COLOR_RING_SLOTS);
            for _ in 0..COLOR_RING_SLOTS {
                let vao = gl.create_vertex_array()?;
                let vbo = gl.create_buffer()?;
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_size(
                    glow::ARRAY_BUFFER,
                    INITIAL_COLOR_VBO_BYTES as i32,
                    glow::DYNAMIC_DRAW,
                );
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, c_stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, c_stride, 12);
                color_vaos_vec.push(vao);
                color_vbos_vec.push(vbo);
            }
            let color_vaos: [glow::VertexArray; COLOR_RING_SLOTS] =
                color_vaos_vec.try_into().expect("fixed ring size");
            let color_vbos: [glow::Buffer; COLOR_RING_SLOTS] =
                color_vbos_vec.try_into().expect("fixed ring size");

            let hand_program = link_program(gl, HAND_VERT, HAND_FRAG)?;
            gl.use_program(Some(hand_program));
            gl.uniform_1_i32(
                gl.get_uniform_location(hand_program, "u_textures").as_ref(),
                0,
            );
            let u_hand_mvp = gl
                .get_uniform_location(hand_program, "u_mvp")
                .ok_or("missing u_mvp")?;
            let u_hand_tint = gl
                .get_uniform_location(hand_program, "u_tint")
                .ok_or("missing u_tint")?;
            let h_stride = size_of::<HandCubeVertex>() as i32;
            let mut hand_vaos_vec = Vec::with_capacity(HAND_RING_SLOTS);
            let mut hand_vbos_vec = Vec::with_capacity(HAND_RING_SLOTS);
            for _ in 0..HAND_RING_SLOTS {
                let vao = gl.create_vertex_array()?;
                let vbo = gl.create_buffer()?;
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_size(
                    glow::ARRAY_BUFFER,
                    INITIAL_HAND_VBO_BYTES as i32,
                    glow::DYNAMIC_DRAW,
                );
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, h_stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, h_stride, 12);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, h_stride, 20);
                gl.enable_vertex_attrib_array(3);
                gl.vertex_attrib_pointer_f32(3, 1, glow::FLOAT, false, h_stride, 24);
                hand_vaos_vec.push(vao);
                hand_vbos_vec.push(vbo);
            }
            let hand_vaos: [glow::VertexArray; HAND_RING_SLOTS] =
                hand_vaos_vec.try_into().expect("fixed ring size");
            let hand_vbos: [glow::Buffer; HAND_RING_SLOTS] =
                hand_vbos_vec.try_into().expect("fixed ring size");

            Ok(Self {
                color_program,
                color_vaos,
                color_vbos,
                color_caps: [INITIAL_COLOR_VBO_BYTES; COLOR_RING_SLOTS],
                color_ring: 0,
                u_color_vp,
                hand_program,
                hand_vaos,
                hand_vbos,
                hand_caps: [INITIAL_HAND_VBO_BYTES; HAND_RING_SLOTS],
                hand_ring: 0,
                u_hand_mvp,
                u_hand_tint,
                lines: Vec::with_capacity(64),
                tris: Vec::with_capacity(512),
                hand_verts: Vec::with_capacity(64),
                dropped_scratch: Vec::new(),
            })
        }
    }

    /// Draws the targeted block wireframe outline, survival mining crack box, dropped items, and actors.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_world_entities(
        &mut self,
        gl: &glow::Context,
        view_proj: Mat4,
        camera_pos: Vec3,
        authority: &WorldAuthority,
        selected_block: Option<[i32; 3]>,
        mining_crack: Option<([i32; 3], f32)>,
        partial_tick: f32,
        elapsed_seconds: f32,
    ) {
        self.lines.clear();
        self.tris.clear();

        // 1. Targeted block selection wireframe outline.
        if let Some([bx, by, bz]) = selected_block {
            let min = Vec3::new(bx as f32, by as f32, bz as f32) - camera_pos - Vec3::splat(0.004);
            let max = min + Vec3::splat(1.008);
            push_wire_box(&mut self.lines, min, max, [0.05, 0.05, 0.05, 0.85]);
        }

        // 2. Survival mining crack progress overlay.
        if let Some(([bx, by, bz], progress)) = mining_crack
            && progress > 0.01
        {
            let inset = (1.0 - progress.clamp(0.05, 1.0)) * 0.42;
            let base = Vec3::new(bx as f32, by as f32, bz as f32) - camera_pos;
            push_crack_faces(
                &mut self.tris,
                base,
                inset,
                [0.04, 0.04, 0.04, 0.25 + 0.50 * progress],
            );
        }

        // 3. Dropped item entities (spinning, gently bobbing 3D cubes).
        self.dropped_scratch.clear();
        authority.dropped_items_into(partial_tick, &mut self.dropped_scratch);
        for item in &self.dropped_scratch {
            let bob = (item.age_ticks * 0.1 + item.bob_phase).sin() * 0.08 * item.bob_multiplier;
            let center = Vec3::new(
                item.position[0] - camera_pos.x,
                item.position[1] - camera_pos.y + 0.22 + bob,
                item.position[2] - camera_pos.z,
            );
            if center.length_squared() > 96.0 * 96.0 {
                continue;
            }
            let rot = Mat4::from_rotation_y(item.yaw_radians + elapsed_seconds * 1.5);
            let color = item_accent_color(item.item.identifier.as_deref().unwrap_or(""));
            push_rotated_box(&mut self.tris, center, Vec3::splat(0.14), rot, color);
        }

        // 4. Remote actors / mobs / players (box-rigged shaded figures).
        let local_id = authority.local_player_runtime_id();
        for (actor, life) in authority.actor_lives() {
            if actor.runtime_id == local_id || life.dead {
                continue;
            }
            if matches!(
                &actor.kind,
                protocol::ActorKind::Entity { identifier } if identifier.as_ref() == "minecraft:item"
            ) {
                continue;
            }
            let feet = Vec3::from_array(actor.position) - camera_pos;
            if feet.length_squared() > 110.0 * 110.0 {
                continue;
            }
            let yaw = (180.0 - actor.yaw).to_radians();
            let rot = Mat4::from_rotation_y(yaw);
            let is_player = matches!(actor.kind, protocol::ActorKind::Player { .. });
            let (body_col, head_col) = if is_player {
                ([0.22, 0.56, 0.72, 1.0], [0.87, 0.72, 0.58, 1.0])
            } else {
                ([0.62, 0.60, 0.56, 1.0], [0.76, 0.72, 0.66, 1.0])
            };
            // Torso + legs
            push_rotated_box(
                &mut self.tris,
                feet + Vec3::new(0.0, 0.65, 0.0),
                Vec3::new(0.24, 0.65, 0.14),
                rot,
                body_col,
            );
            // Head
            push_rotated_box(
                &mut self.tris,
                feet + Vec3::new(0.0, 1.52, 0.0),
                Vec3::splat(0.22),
                rot,
                head_col,
            );
        }

        if self.tris.is_empty() && self.lines.is_empty() {
            return;
        }
        let tri_count = self.tris.len() as i32;
        let line_first = tri_count;
        let line_count = self.lines.len() as i32;
        // Pack triangles and lines consecutively into one ring-VBO upload per frame.
        self.tris.extend_from_slice(&self.lines);
        let slot = self.color_ring;
        self.color_ring = (self.color_ring + 1) % COLOR_RING_SLOTS;
        let bytes: &[u8] = bytemuck::cast_slice(&self.tris);

        // SAFETY: active GLES 3.0 context with owned ring buffers/program.
        unsafe {
            gl.use_program(Some(self.color_program));
            gl.bind_vertex_array(Some(self.color_vaos[slot]));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.color_vbos[slot]));
            if bytes.len() > self.color_caps[slot] {
                let new_cap = bytes.len().next_power_of_two().max(INITIAL_COLOR_VBO_BYTES);
                gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::DYNAMIC_DRAW);
                self.color_caps[slot] = new_cap;
            }
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_color_vp),
                false,
                &view_proj.to_cols_array(),
            );
            gl.enable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);

            if tri_count > 0 {
                gl.disable(glow::CULL_FACE);
                gl.depth_mask(true);
                gl.draw_arrays(glow::TRIANGLES, 0, tri_count);
            }
            if line_count > 0 {
                gl.depth_mask(false);
                gl.line_width(2.0);
                gl.draw_arrays(glow::LINES, line_first, line_count);
                gl.depth_mask(true);
            }
            gl.disable(glow::BLEND);
        }
    }

    /// Draws the first-person held block or arm in the lower-right viewport corner.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_first_person_hand(
        &mut self,
        gl: &glow::Context,
        aspect: f32,
        assets: &RuntimeAssets,
        mode: NetworkIdMode,
        textures: &GpuTerrainTextures,
        held_identifier: Option<&str>,
        held_block_runtime_id: i32,
        swing_progress: f32,
        walk_bob: f32,
    ) {
        let proj = glam::camera::rh::proj::opengl::perspective(
            55_f32.to_radians(),
            aspect.max(0.25),
            0.05,
            8.0,
        );
        let swing_sin = (swing_progress * PI).sin();
        let swing_sq = (swing_progress.sqrt() * PI).sin();
        let bob_x = (walk_bob * 1.0).sin() * 0.025;
        let bob_y = (walk_bob * 2.0).sin().abs() * 0.022;

        let model = Mat4::from_translation(Vec3::new(
            0.52 + bob_x - swing_sq * 0.28,
            -0.52 - bob_y + swing_sin * 0.14,
            -0.95 - swing_sin * 0.18,
        )) * Mat4::from_rotation_y((-38.0_f32 + swing_sq * 30.0).to_radians())
            * Mat4::from_rotation_x((-12.0_f32 - swing_sin * 55.0).to_radians())
            * Mat4::from_rotation_z((swing_sq * 18.0).to_radians());
        let mvp = proj * model;

        // Try rendering a real textured block cube from `RuntimeAssets` when holding a block.
        if let Some((shard, face_layers)) =
            resolve_held_block_faces(assets, mode, textures, held_block_runtime_id)
        {
            self.hand_verts.clear();
            push_textured_cube(&mut self.hand_verts, 0.22, face_layers);
            let slot = self.hand_ring;
            self.hand_ring = (self.hand_ring + 1) % HAND_RING_SLOTS;
            let bytes: &[u8] = bytemuck::cast_slice(&self.hand_verts);
            // SAFETY: active GLES 3.0 context; depth cleared so held block never clips terrain.
            unsafe {
                gl.clear(glow::DEPTH_BUFFER_BIT);
                gl.enable(glow::DEPTH_TEST);
                gl.depth_mask(true);
                gl.enable(glow::CULL_FACE);
                gl.cull_face(glow::BACK);
                gl.disable(glow::BLEND);
                gl.use_program(Some(self.hand_program));
                gl.bind_vertex_array(Some(self.hand_vaos[slot]));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.hand_vbos[slot]));
                if bytes.len() > self.hand_caps[slot] {
                    let new_cap = bytes.len().next_power_of_two().max(INITIAL_HAND_VBO_BYTES);
                    gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::DYNAMIC_DRAW);
                    self.hand_caps[slot] = new_cap;
                }
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
                gl.uniform_matrix_4_f32_slice(Some(&self.u_hand_mvp), false, &mvp.to_cols_array());
                gl.uniform_3_f32(Some(&self.u_hand_tint), 1.0, 1.0, 1.0);
                textures.bind_shard(gl, 0, shard);
                gl.draw_arrays(glow::TRIANGLES, 0, self.hand_verts.len() as i32);
            }
            return;
        }

        // Otherwise draw the classic right arm (plus a simple tinted tool bar if holding an item).
        self.tris.clear();
        let arm_color = [0.85, 0.68, 0.54, 1.0];
        let sleeve_color = [0.18, 0.55, 0.68, 1.0];
        push_rotated_box(
            &mut self.tris,
            Vec3::new(0.06, -0.02, 0.08),
            Vec3::new(0.11, 0.11, 0.26),
            Mat4::IDENTITY,
            arm_color,
        );
        push_rotated_box(
            &mut self.tris,
            Vec3::new(0.06, -0.02, 0.30),
            Vec3::new(0.12, 0.12, 0.10),
            Mat4::IDENTITY,
            sleeve_color,
        );
        if let Some(id) = held_identifier {
            let color = item_accent_color(id);
            push_rotated_box(
                &mut self.tris,
                Vec3::new(-0.04, 0.14, -0.14),
                Vec3::new(0.03, 0.22, 0.03),
                Mat4::from_rotation_x(0.35),
                [0.48, 0.32, 0.16, 1.0],
            );
            push_rotated_box(
                &mut self.tris,
                Vec3::new(-0.04, 0.30, -0.10),
                Vec3::new(0.14, 0.05, 0.04),
                Mat4::from_rotation_x(0.35),
                color,
            );
        }
        let slot = self.color_ring;
        self.color_ring = (self.color_ring + 1) % COLOR_RING_SLOTS;
        let bytes: &[u8] = bytemuck::cast_slice(&self.tris);
        // SAFETY: active GLES 3.0 context.
        unsafe {
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.use_program(Some(self.color_program));
            gl.bind_vertex_array(Some(self.color_vaos[slot]));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.color_vbos[slot]));
            if bytes.len() > self.color_caps[slot] {
                let new_cap = bytes.len().next_power_of_two().max(INITIAL_COLOR_VBO_BYTES);
                gl.buffer_data_size(glow::ARRAY_BUFFER, new_cap as i32, glow::DYNAMIC_DRAW);
                self.color_caps[slot] = new_cap;
            }
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            gl.uniform_matrix_4_f32_slice(Some(&self.u_color_vp), false, &mvp.to_cols_array());
            gl.draw_arrays(glow::TRIANGLES, 0, self.tris.len() as i32);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        // SAFETY: deletes owned GL handles once at shutdown.
        unsafe {
            for vbo in self.hand_vbos {
                gl.delete_buffer(vbo);
            }
            for vao in self.hand_vaos {
                gl.delete_vertex_array(vao);
            }
            gl.delete_program(self.hand_program);
            for vbo in self.color_vbos {
                gl.delete_buffer(vbo);
            }
            for vao in self.color_vaos {
                gl.delete_vertex_array(vao);
            }
            gl.delete_program(self.color_program);
        }
    }
}

fn resolve_held_block_faces(
    assets: &RuntimeAssets,
    mode: NetworkIdMode,
    textures: &GpuTerrainTextures,
    block_runtime_id: i32,
) -> Option<(u16, [f32; 6])> {
    if block_runtime_id <= 0 {
        return None;
    }
    let resolved_block = assets.resolve_known(mode, block_runtime_id as u32)?;
    if resolved_block.kind() != VisualKind::Cube {
        return None;
    }
    let mut shard = None;
    let mut layers = [0.0f32; 6];
    for (i, face) in BlockFace::ALL.iter().enumerate() {
        let mat = assets.material(resolved_block.face(*face).material_id());
        let resolved = textures.plan.resolve(assets, mat.texture);
        if let Some(expected) = shard {
            if resolved.shard != expected {
                return None;
            }
        } else {
            shard = Some(resolved.shard);
        }
        layers[i] = f32::from(resolved.local_layer);
    }
    Some((shard?, layers))
}

fn push_textured_cube(out: &mut Vec<HandCubeVertex>, half: f32, face_layers: [f32; 6]) {
    // Faces: 0=-X, 1=+X, 2=-Y, 3=+Y, 4=-Z, 5=+Z
    let faces: [([[f32; 3]; 4], f32, usize); 6] = [
        (
            [
                [-half, -half, -half],
                [-half, -half, half],
                [-half, half, half],
                [-half, half, -half],
            ],
            0.65,
            0,
        ),
        (
            [
                [half, -half, half],
                [half, -half, -half],
                [half, half, -half],
                [half, half, half],
            ],
            0.65,
            1,
        ),
        (
            [
                [-half, -half, -half],
                [half, -half, -half],
                [half, -half, half],
                [-half, -half, half],
            ],
            0.50,
            2,
        ),
        (
            [
                [-half, half, half],
                [half, half, half],
                [half, half, -half],
                [-half, half, -half],
            ],
            1.00,
            3,
        ),
        (
            [
                [half, -half, -half],
                [-half, -half, -half],
                [-half, half, -half],
                [half, half, -half],
            ],
            0.80,
            4,
        ),
        (
            [
                [-half, -half, half],
                [half, -half, half],
                [half, half, half],
                [-half, half, half],
            ],
            0.80,
            5,
        ),
    ];
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    for (pts, shade, face_idx) in faces {
        let layer = face_layers[face_idx];
        let v: [HandCubeVertex; 4] = std::array::from_fn(|i| HandCubeVertex {
            pos: pts[i],
            uv: uvs[i],
            layer,
            shade,
        });
        out.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);
    }
}

fn push_wire_box(out: &mut Vec<ColorVertex>, min: Vec3, max: Vec3, color: [f32; 4]) {
    let c = [
        [min.x, min.y, min.z],
        [max.x, min.y, min.z],
        [max.x, max.y, min.z],
        [min.x, max.y, min.z],
        [min.x, min.y, max.z],
        [max.x, min.y, max.z],
        [max.x, max.y, max.z],
        [min.x, max.y, max.z],
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in edges {
        out.push(ColorVertex { pos: c[a], color });
        out.push(ColorVertex { pos: c[b], color });
    }
}

fn push_crack_faces(out: &mut Vec<ColorVertex>, base: Vec3, inset: f32, color: [f32; 4]) {
    let lo = inset;
    let hi = 1.0 - inset;
    let eps = 0.005;
    let quads = [
        [
            [lo, lo, -eps],
            [hi, lo, -eps],
            [hi, hi, -eps],
            [lo, hi, -eps],
        ],
        [
            [lo, lo, 1.0 + eps],
            [hi, lo, 1.0 + eps],
            [hi, hi, 1.0 + eps],
            [lo, hi, 1.0 + eps],
        ],
        [
            [-eps, lo, lo],
            [-eps, lo, hi],
            [-eps, hi, hi],
            [-eps, hi, lo],
        ],
        [
            [1.0 + eps, lo, lo],
            [1.0 + eps, lo, hi],
            [1.0 + eps, hi, hi],
            [1.0 + eps, hi, lo],
        ],
        [
            [lo, 1.0 + eps, lo],
            [hi, 1.0 + eps, lo],
            [hi, 1.0 + eps, hi],
            [lo, 1.0 + eps, hi],
        ],
        [
            [lo, -eps, lo],
            [hi, -eps, lo],
            [hi, -eps, hi],
            [lo, -eps, hi],
        ],
    ];
    for q in quads {
        let v: [ColorVertex; 4] = std::array::from_fn(|i| ColorVertex {
            pos: [base.x + q[i][0], base.y + q[i][1], base.z + q[i][2]],
            color,
        });
        out.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);
    }
}

fn push_rotated_box(
    out: &mut Vec<ColorVertex>,
    center: Vec3,
    half: Vec3,
    rot: Mat4,
    base_color: [f32; 4],
) {
    let faces: [([Vec3; 4], f32); 6] = [
        (
            [
                Vec3::new(-half.x, -half.y, half.z),
                Vec3::new(half.x, -half.y, half.z),
                Vec3::new(half.x, half.y, half.z),
                Vec3::new(-half.x, half.y, half.z),
            ],
            0.85,
        ),
        (
            [
                Vec3::new(half.x, -half.y, -half.z),
                Vec3::new(-half.x, -half.y, -half.z),
                Vec3::new(-half.x, half.y, -half.z),
                Vec3::new(half.x, half.y, -half.z),
            ],
            0.80,
        ),
        (
            [
                Vec3::new(-half.x, half.y, half.z),
                Vec3::new(half.x, half.y, half.z),
                Vec3::new(half.x, half.y, -half.z),
                Vec3::new(-half.x, half.y, -half.z),
            ],
            1.00,
        ),
        (
            [
                Vec3::new(-half.x, -half.y, -half.z),
                Vec3::new(half.x, -half.y, -half.z),
                Vec3::new(half.x, -half.y, half.z),
                Vec3::new(-half.x, -half.y, half.z),
            ],
            0.55,
        ),
        (
            [
                Vec3::new(-half.x, -half.y, -half.z),
                Vec3::new(-half.x, -half.y, half.z),
                Vec3::new(-half.x, half.y, half.z),
                Vec3::new(-half.x, half.y, -half.z),
            ],
            0.68,
        ),
        (
            [
                Vec3::new(half.x, -half.y, half.z),
                Vec3::new(half.x, -half.y, -half.z),
                Vec3::new(half.x, half.y, -half.z),
                Vec3::new(half.x, half.y, half.z),
            ],
            0.68,
        ),
    ];
    for (pts, shade) in faces {
        let color = [
            base_color[0] * shade,
            base_color[1] * shade,
            base_color[2] * shade,
            base_color[3],
        ];
        let v: [ColorVertex; 4] = std::array::from_fn(|i| ColorVertex {
            pos: (center + rot.transform_vector3(pts[i])).to_array(),
            color,
        });
        out.extend_from_slice(&[v[0], v[1], v[2], v[0], v[2], v[3]]);
    }
}

/// Deterministic recognizable fallback color for items/blocks without an icon texture.
pub fn item_accent_color(id: &str) -> [f32; 4] {
    let mut hash: u32 = 2_166_136_261;
    for byte in id.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    let hue = (hash % 360) as f32;
    let sat = 0.45 + ((hash >> 9) & 0x3f) as f32 / 63.0 * 0.35;
    let val = 0.58 + ((hash >> 15) & 0x3f) as f32 / 63.0 * 0.32;
    let c = val * sat;
    let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
    let m = val - c;
    let (r, g, b) = match (hue as u32) / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m, 1.0]
}

unsafe fn link_program(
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
                return Err(format!("entity shader compile failed: {log}"));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("entity shader link failed: {log}"));
        }
        Ok(program)
    }
}
