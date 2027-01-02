//! Draws simple figures for players and creatures, and the frame and cracks on the block that the
//! player aims at.

use crate::gles::WorldView;
use crate::gles::ring::{Attribute, VertexRing};
use crate::gles::ui::link_program;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use glow::HasContext as _;
use sim::Aabb;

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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ColorVertex {
    pos: [f32; 3],
    color: [f32; 4],
}

/// The fields of `ColorVertex`.
const COLOR_VERTEX: [Attribute; 2] = [Attribute::Floats(3), Attribute::Floats(4)];

/// Someone who has no better model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Figure {
    /// Around the camera.
    pub feet: Vec3,
    /// Bedrock's, in degrees.
    pub yaw: f32,
    pub is_player: bool,
}

pub struct EntityRenderer {
    color_program: glow::Program,
    u_color_vp: glow::UniformLocation,
    figures: VertexRing,
    cracks: VertexRing,
    outline: VertexRing,
    tris: Vec<ColorVertex>,
}

impl EntityRenderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        // SAFETY: current GLES 3.0 context on the owning main thread.
        let (color_program, u_color_vp) = unsafe {
            let color_program = link_program(gl, COLOR_VERT, COLOR_FRAG)?;
            let u_color_vp = gl
                .get_uniform_location(color_program, "u_view_proj")
                .ok_or("missing u_view_proj")?;
            (color_program, u_color_vp)
        };
        Ok(Self {
            color_program,
            u_color_vp,
            figures: VertexRing::new(gl, &COLOR_VERTEX)?,
            cracks: VertexRing::new(gl, &COLOR_VERTEX)?,
            outline: VertexRing::new(gl, &COLOR_VERTEX)?,
            tris: Vec::with_capacity(512),
        })
    }

    /// Draws a body and a head for each of `figures`. Translucent terrain belongs after them.
    pub fn draw_figures(
        &mut self,
        gl: &glow::Context,
        view: &WorldView,
        figures: impl IntoIterator<Item = Figure>,
    ) {
        self.tris.clear();
        for figure in figures {
            let turned = Mat4::from_rotation_y((180.0 - figure.yaw).to_radians());
            let (body, head) = if figure.is_player {
                ([0.22, 0.56, 0.72, 1.0], [0.87, 0.72, 0.58, 1.0])
            } else {
                ([0.62, 0.60, 0.56, 1.0], [0.76, 0.72, 0.66, 1.0])
            };
            for (height, half, color) in [
                (0.65, Vec3::new(0.24, 0.65, 0.14), body),
                (1.52, Vec3::splat(0.22), head),
            ] {
                let middle = figure.feet + Vec3::Y * height;
                push_rotated_box(&mut self.tris, middle, half, turned, color);
            }
        }
        if self.tris.is_empty() {
            return;
        }
        self.figures.write(gl, &self.tris);
        self.bind_colored(gl, view.view_proj);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
        }
        self.figures.draw(gl);
    }

    /// Draws the frame `outline` and how far `crack` has broken its block.
    pub fn draw_target(
        &mut self,
        gl: &glow::Context,
        view: &WorldView,
        outline: Option<Aabb>,
        crack: Option<([i32; 3], f32)>,
    ) {
        let corner =
            |block: [i32; 3]| Vec3::from_array(block.map(|axis| axis as f32)) - view.camera;
        self.tris.clear();
        if let Some((block, progress)) = crack
            && progress > 0.01
        {
            let inset = (1.0 - progress.clamp(0.05, 1.0)) * 0.42;
            let color = [0.04, 0.04, 0.04, 0.25 + 0.50 * progress];
            push_crack_faces(&mut self.tris, corner(block), inset, color);
        }
        self.cracks.write(gl, &self.tris);
        self.tris.clear();
        if let Some(Aabb { min, max }) = outline {
            let corner = |at: sim::Vec3| glam::DVec3::new(at.x, at.y, at.z).as_vec3() - view.camera;
            let gap = Vec3::splat(0.004);
            push_wire_box(
                &mut self.tris,
                corner(min) - gap,
                corner(max) + gap,
                [0.05, 0.05, 0.05, 0.85],
            );
        }
        self.outline.write(gl, &self.tris);
        if self.cracks.is_empty() && self.outline.is_empty() {
            return;
        }
        self.bind_colored(gl, view.view_proj);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            gl.line_width(2.0);
        }
        self.cracks.draw(gl);
        self.outline.draw_as(gl, glow::LINES);
        // SAFETY: plain state changes on the current context.
        unsafe {
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
    }

    fn bind_colored(&self, gl: &glow::Context, view_proj: Mat4) {
        // SAFETY: the context is current, and the program is this renderer's.
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE);
            gl.use_program(Some(self.color_program));
            gl.uniform_matrix_4_f32_slice(
                Some(&self.u_color_vp),
                false,
                &view_proj.to_cols_array(),
            );
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        for ring in [&mut self.figures, &mut self.cracks, &mut self.outline] {
            ring.destroy(gl);
        }
        // SAFETY: deletes this renderer's own program once, with the context current.
        unsafe { gl.delete_program(self.color_program) };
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
