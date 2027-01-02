//! Vertices that change while the game runs.

use bytemuck::Pod;
use glow::HasContext as _;

/// Buffers used in turn, so that an upload never waits for the GPU to finish the last frame.
const SLOTS: usize = 3;

/// One attribute of a vertex. Attributes follow each other without gaps.
#[derive(Clone, Copy)]
pub enum Attribute {
    Floats(i32),
    /// A word the shader reads as `uint`.
    Word,
}

/// Triangles or lines that are replaced as a whole.
pub struct VertexRing {
    slots: Vec<(glow::VertexArray, glow::Buffer)>,
    current: usize,
    count: i32,
}

impl VertexRing {
    /// Makes room for vertices that consist of `attributes`, at shader locations from 0.
    pub fn new(gl: &glow::Context, attributes: &[Attribute]) -> Result<Self, String> {
        let words = |attribute: &Attribute| match attribute {
            Attribute::Floats(count) => *count,
            Attribute::Word => 1,
        };
        let stride = attributes.iter().map(words).sum::<i32>() * 4;
        let mut slots = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            // SAFETY: the context is current; the attributes describe whole 32-bit words.
            unsafe {
                let layout = gl.create_vertex_array()?;
                let buffer = gl.create_buffer()?;
                gl.bind_vertex_array(Some(layout));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                let mut offset = 0;
                for (location, attribute) in (0..).zip(attributes) {
                    gl.enable_vertex_attrib_array(location);
                    match attribute {
                        Attribute::Floats(count) => gl.vertex_attrib_pointer_f32(
                            location,
                            *count,
                            glow::FLOAT,
                            false,
                            stride,
                            offset,
                        ),
                        Attribute::Word => gl.vertex_attrib_pointer_i32(
                            location,
                            1,
                            glow::UNSIGNED_INT,
                            stride,
                            offset,
                        ),
                    }
                    offset += words(attribute) * 4;
                }
                gl.bind_vertex_array(None);
                slots.push((layout, buffer));
            }
        }
        Ok(Self {
            slots,
            current: 0,
            count: 0,
        })
    }

    /// Replaces the vertices.
    pub fn write<V: Pod>(&mut self, gl: &glow::Context, vertices: &[V]) {
        self.count = vertices.len() as i32;
        if vertices.is_empty() {
            return;
        }
        self.current = (self.current + 1) % self.slots.len();
        let (_, buffer) = self.slots[self.current];
        // SAFETY: the context is current, and the call copies the slice.
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(vertices),
                glow::DYNAMIC_DRAW,
            );
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Draws the triangles with the bound program.
    pub fn draw(&self, gl: &glow::Context) {
        self.draw_as(gl, glow::TRIANGLES);
    }

    /// Draws the vertices as `primitives` with the bound program.
    pub fn draw_as(&self, gl: &glow::Context, primitives: u32) {
        if self.is_empty() {
            return;
        }
        let (layout, _) = self.slots[self.current];
        // SAFETY: the context is current, and the buffer holds `count` vertices.
        unsafe {
            gl.bind_vertex_array(Some(layout));
            gl.draw_arrays(primitives, 0, self.count);
            gl.bind_vertex_array(None);
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: deletes this ring's own objects once, with the context current.
        unsafe {
            for (layout, buffer) in self.slots.drain(..) {
                gl.delete_vertex_array(layout);
                gl.delete_buffer(buffer);
            }
        }
    }
}
