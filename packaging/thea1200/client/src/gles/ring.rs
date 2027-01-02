//! Buffers that the game fills again while it runs.

use bytemuck::Pod;
use glow::HasContext as _;

/// Frames that can be under way at once: the GPU draws the others while one is uploaded.
const FRAMES: usize = 3;
const SMALLEST_BYTES: usize = 4 * 1024;

/// A buffer whose contents are replaced, at most once a frame.
///
/// Every frame under way has its own copy, so an upload never waits for the GPU, and every copy
/// keeps its memory. The console's driver takes new memory for each `glBufferData`, which freezes
/// a game that does so in every frame.
pub struct StreamBuffer {
    target: u32,
    copies: [Storage; FRAMES],
    current: usize,
}

#[derive(Clone, Copy)]
struct Storage {
    buffer: glow::Buffer,
    bytes: usize,
}

impl StreamBuffer {
    /// Makes an empty buffer for `target`, such as `glow::ARRAY_BUFFER`.
    pub fn new(gl: &glow::Context, target: u32) -> Result<Self, String> {
        // SAFETY: the context is current.
        let storage = || unsafe { gl.create_buffer() }.map(|buffer| Storage { buffer, bytes: 0 });
        Ok(Self {
            target,
            copies: [storage()?, storage()?, storage()?],
            current: 0,
        })
    }

    /// Replaces the contents with `parts`, one after the other, and leaves them bound.
    pub fn write(&mut self, gl: &glow::Context, parts: &[&[u8]]) {
        self.current = (self.current + 1) % FRAMES;
        let storage = &mut self.copies[self.current];
        let bytes = parts.iter().map(|part| part.len()).sum::<usize>();
        // SAFETY: the context is current, and the parts fit into the storage together.
        unsafe {
            gl.bind_buffer(self.target, Some(storage.buffer));
            if bytes > storage.bytes {
                storage.bytes = bytes.next_power_of_two().max(SMALLEST_BYTES);
                gl.buffer_data_size(self.target, storage.bytes as i32, glow::DYNAMIC_DRAW);
            }
            let mut start = 0;
            for part in parts.iter().filter(|part| !part.is_empty()) {
                gl.buffer_sub_data_u8_slice(self.target, start, part);
                start += part.len() as i32;
            }
        }
    }

    /// The buffer that has the current contents.
    pub fn buffer(&self) -> glow::Buffer {
        self.copies[self.current].buffer
    }

    /// Makes a vertex layout for each copy, which `describe` fills in with the copy bound.
    fn layouts(
        &self,
        gl: &glow::Context,
        describe: impl Fn(),
    ) -> Result<[glow::VertexArray; FRAMES], String> {
        let layout = |storage: &Storage| {
            // SAFETY: the context is current.
            unsafe {
                let layout = gl.create_vertex_array()?;
                gl.bind_vertex_array(Some(layout));
                gl.bind_buffer(self.target, Some(storage.buffer));
                describe();
                gl.bind_vertex_array(None);
                Ok::<_, String>(layout)
            }
        };
        let [first, second, third] = &self.copies;
        Ok([layout(first)?, layout(second)?, layout(third)?])
    }

    pub fn destroy(&self, gl: &glow::Context) {
        for storage in self.copies {
            // SAFETY: deletes this buffer's own copies, which nobody uses any more.
            unsafe { gl.delete_buffer(storage.buffer) };
        }
    }
}

/// One attribute of a vertex. Attributes follow each other without gaps.
#[derive(Clone, Copy)]
pub enum Attribute {
    Floats(i32),
    /// A word the shader reads as `uint`.
    Word,
}

impl Attribute {
    fn words(self) -> i32 {
        match self {
            Self::Floats(count) => count,
            Self::Word => 1,
        }
    }
}

/// Triangles or lines that are replaced as a whole.
pub struct VertexRing {
    vertices: StreamBuffer,
    layouts: [glow::VertexArray; FRAMES],
    count: i32,
}

impl VertexRing {
    /// Makes room for vertices that consist of `attributes`, at shader locations from 0.
    pub fn new(gl: &glow::Context, attributes: &[Attribute]) -> Result<Self, String> {
        let vertices = StreamBuffer::new(gl, glow::ARRAY_BUFFER)?;
        let stride = attributes.iter().map(|one| one.words()).sum::<i32>() * 4;
        let layouts = vertices.layouts(gl, || {
            let mut offset = 0;
            for (location, attribute) in (0..).zip(attributes) {
                // SAFETY: the context is current; the attributes describe whole 32-bit words.
                unsafe {
                    gl.enable_vertex_attrib_array(location);
                    match *attribute {
                        Attribute::Floats(count) => gl.vertex_attrib_pointer_f32(
                            location,
                            count,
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
                }
                offset += attribute.words() * 4;
            }
        })?;
        Ok(Self {
            vertices,
            layouts,
            count: 0,
        })
    }

    /// Replaces the vertices.
    pub fn write<V: Pod>(&mut self, gl: &glow::Context, vertices: &[V]) {
        self.count = vertices.len() as i32;
        if !vertices.is_empty() {
            self.vertices.write(gl, &[bytemuck::cast_slice(vertices)]);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Lets the next draw calls read the vertices.
    pub fn bind(&self, gl: &glow::Context) {
        // SAFETY: the context is current.
        unsafe { gl.bind_vertex_array(Some(self.layouts[self.vertices.current])) };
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
        self.bind(gl);
        // SAFETY: the context is current, and the buffer holds `count` vertices.
        unsafe {
            gl.draw_arrays(primitives, 0, self.count);
            gl.bind_vertex_array(None);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        for layout in self.layouts {
            // SAFETY: deletes this ring's own layouts, which nobody uses any more.
            unsafe { gl.delete_vertex_array(layout) };
        }
        self.vertices.destroy(gl);
    }
}

/// Triangles that share corners, both replaced as a whole.
pub struct IndexedRing {
    vertices: StreamBuffer,
    indices: StreamBuffer,
    layouts: [glow::VertexArray; FRAMES],
}

impl IndexedRing {
    /// `describe` tells the bound layout what the vertices of the bound buffer look like.
    pub fn new(gl: &glow::Context, describe: impl Fn()) -> Result<Self, String> {
        let vertices = StreamBuffer::new(gl, glow::ARRAY_BUFFER)?;
        let indices = StreamBuffer::new(gl, glow::ELEMENT_ARRAY_BUFFER)?;
        let layouts = vertices.layouts(gl, describe)?;
        for (layout, storage) in layouts.iter().zip(&indices.copies) {
            // SAFETY: the context is current; a layout remembers its bound indices.
            unsafe {
                gl.bind_vertex_array(Some(*layout));
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(storage.buffer));
                gl.bind_vertex_array(None);
            }
        }
        Ok(Self {
            vertices,
            indices,
            layouts,
        })
    }

    pub fn write<V: Pod>(&mut self, gl: &glow::Context, vertices: &[V], indices: &[u32]) {
        // SAFETY: the context is current. No layout may take the indices for its own.
        unsafe { gl.bind_vertex_array(None) };
        self.vertices.write(gl, &[bytemuck::cast_slice(vertices)]);
        self.indices.write(gl, &[bytemuck::cast_slice(indices)]);
    }

    /// Lets the next draw calls read the triangles.
    pub fn bind(&self, gl: &glow::Context) {
        // SAFETY: the context is current. Both buffers are always written together.
        unsafe { gl.bind_vertex_array(Some(self.layouts[self.vertices.current])) };
    }

    pub fn destroy(&self, gl: &glow::Context) {
        for layout in self.layouts {
            // SAFETY: deletes this ring's own layouts, which nobody uses any more.
            unsafe { gl.delete_vertex_array(layout) };
        }
        self.vertices.destroy(gl);
        self.indices.destroy(gl);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gles::fake::{self, gpu};

    /// The contents that the GPU would draw next.
    fn shown(buffer: &StreamBuffer, bytes: usize) -> Vec<u8> {
        gpu(|gpu| gpu.buffers[&buffer.buffer().0.get()][..bytes].to_vec())
    }

    /// The console froze when every frame made its driver allocate buffers anew.
    #[test]
    fn replacing_the_contents_every_frame_takes_no_new_memory() {
        let gl = fake::context();
        let mut ring = VertexRing::new(&gl, &[Attribute::Floats(3), Attribute::Word]).unwrap();
        let mut triangles = IndexedRing::new(&gl, || {}).unwrap();
        // Particles come and go, so no two frames have the same size.
        let size = |frame: usize| 300 + frame * 37 % 200;
        let mut draw = |frame: usize| {
            let vertices = vec![[frame as f32; 4]; size(frame)];
            ring.write(&gl, &vertices);
            let expected = bytemuck::cast_slice::<_, u8>(&vertices);
            assert_eq!(shown(&ring.vertices, expected.len()), expected);
            let indices: Vec<_> = (0..size(frame) as u32).collect();
            triangles.write(&gl, &vertices, &indices);
            let expected = bytemuck::cast_slice::<_, u8>(&indices);
            assert_eq!(shown(&triangles.indices, expected.len()), expected);
        };
        (0..FRAMES).for_each(&mut draw);
        let allocations = gpu(|gpu| gpu.allocations);
        assert_eq!(allocations, 3 * FRAMES);
        (FRAMES..600).for_each(&mut draw);
        assert_eq!(gpu(|gpu| gpu.allocations), allocations);
    }

    #[test]
    fn a_frame_under_way_keeps_its_contents() {
        let gl = fake::context();
        let mut buffer = StreamBuffer::new(&gl, glow::ARRAY_BUFFER).unwrap();
        buffer.write(&gl, &[&[1; 8], &[], &[2; 4]]);
        let first = buffer.buffer();
        assert_eq!(shown(&buffer, 12), [1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2]);
        buffer.write(&gl, &[&[3; 4]]);
        buffer.write(&gl, &[&[4; 5000]]);
        assert_ne!(buffer.buffer(), first);
        let kept = gpu(|gpu| gpu.buffers[&first.0.get()][..8].to_vec());
        assert_eq!(kept, [1; 8]);
        buffer.destroy(&gl);
        assert!(gpu(|gpu| gpu.buffers.is_empty()));
    }
}
