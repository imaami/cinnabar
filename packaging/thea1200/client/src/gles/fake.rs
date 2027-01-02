//! An OpenGL that only keeps buffers and textures in memory, for tests without a GPU.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_void};

/// What the calls on this thread left behind.
#[derive(Default)]
pub struct Gpu {
    names: u32,
    pub buffers: HashMap<u32, Vec<u8>>,
    pub textures: HashMap<u32, Picture>,
    /// How often a buffer or a texture got memory.
    pub allocations: usize,
    bound: HashMap<u32, u32>,
    attached: u32,
}

/// An RGBA texture.
pub struct Picture {
    pub size: [usize; 2],
    pub rgba8: Vec<u8>,
}

impl Picture {
    pub fn texel(&self, [x, y]: [usize; 2]) -> [u8; 4] {
        let start = (y * self.size[0] + x) * 4;
        self.rgba8[start..start + 4].try_into().unwrap()
    }

    /// Where in `rgba8` the rows of a rectangle lie.
    fn rows(&self, at: [i32; 2], size: [i32; 2]) -> Vec<std::ops::Range<usize>> {
        let ([x, y], [width, height]) =
            (at.map(|side| side as usize), size.map(|side| side as usize));
        assert!(x + width <= self.size[0] && y + height <= self.size[1]);
        let row = |row| (row * self.size[0] + x) * 4;
        (y..y + height)
            .map(|y| row(y)..row(y) + width * 4)
            .collect()
    }
}

thread_local! {
    static GPU: RefCell<Gpu> = RefCell::default();
}

/// Looks at what this thread's calls left behind.
pub fn gpu<R>(look: impl FnOnce(&mut Gpu) -> R) -> R {
    GPU.with_borrow_mut(look)
}

/// A context whose calls end up in this thread's [`gpu`]. Any call unknown here panics.
pub fn context() -> glow::Context {
    gpu(|gpu| *gpu = Gpu::default());
    // SAFETY: every function has the signature that OpenGL ES 3.0 gives it.
    unsafe { glow::Context::from_loader_function_cstr(function) }
}

fn function(name: &CStr) -> *const c_void {
    macro_rules! functions {
        ($($name:ident)*) => {
            match name.to_str().unwrap() {
                $(stringify!($name) => $name as *const c_void,)*
                _ => std::ptr::null(),
            }
        };
    }
    functions! {
        glGetString glGetIntegerv glGetError
        glGenBuffers glDeleteBuffers glBindBuffer glBufferData glBufferSubData
        glGenVertexArrays glDeleteVertexArrays glBindVertexArray
        glEnableVertexAttribArray glVertexAttribPointer glVertexAttribIPointer
        glGenTextures glDeleteTextures glActiveTexture glBindTexture glTexParameteri
        glTexStorage2D glTexSubImage2D glCopyTexSubImage2D
        glGenFramebuffers glDeleteFramebuffers glBindFramebuffer glFramebufferTexture2D
    }
}

/// # Safety
/// `names` has room for `count` names.
unsafe fn name_new(count: i32, names: *mut u32) {
    gpu(|gpu| {
        // SAFETY: the caller says so.
        for name in unsafe { std::slice::from_raw_parts_mut(names, count as usize) } {
            gpu.names += 1;
            *name = gpu.names;
        }
    });
}

/// # Safety
/// `names` points to `count` names.
unsafe fn listed(count: i32, names: *const u32) -> Vec<u32> {
    // SAFETY: the caller says so.
    unsafe { std::slice::from_raw_parts(names, count as usize) }.to_vec()
}

impl Gpu {
    fn buffer(&mut self, target: u32) -> &mut Vec<u8> {
        self.buffers.entry(self.bound[&target]).or_default()
    }

    fn picture(&mut self) -> &mut Picture {
        let name = self.bound[&glow::TEXTURE_2D];
        self.textures
            .get_mut(&name)
            .expect("a texture with storage")
    }
}

extern "system" fn glGetString(_: u32) -> *const u8 {
    c"OpenGL ES 3.0 in memory".as_ptr().cast()
}
unsafe extern "system" fn glGetIntegerv(_: u32, value: *mut i32) {
    // SAFETY: points to the one number that was asked for.
    unsafe { *value = 0 };
}
extern "system" fn glGetError() -> u32 {
    glow::NO_ERROR
}

unsafe extern "system" fn glGenBuffers(count: i32, names: *mut u32) {
    // SAFETY: as OpenGL requires.
    unsafe { name_new(count, names) };
}
unsafe extern "system" fn glDeleteBuffers(count: i32, names: *const u32) {
    // SAFETY: as OpenGL requires.
    let names = unsafe { listed(count, names) };
    gpu(|gpu| gpu.buffers.retain(|name, _| !names.contains(name)));
}
extern "system" fn glBindBuffer(target: u32, name: u32) {
    gpu(|gpu| gpu.bound.insert(target, name));
}
unsafe extern "system" fn glBufferData(target: u32, bytes: isize, data: *const c_void, usage: u32) {
    assert!(
        data.is_null() || usage == glow::STATIC_DRAW,
        "contents that change are written apart from the allocation"
    );
    let contents = if data.is_null() {
        vec![0; bytes as usize]
    } else {
        // SAFETY: as OpenGL requires.
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), bytes as usize) }.to_vec()
    };
    gpu(|gpu| {
        *gpu.buffer(target) = contents;
        gpu.allocations += 1;
    });
}
unsafe extern "system" fn glBufferSubData(
    target: u32,
    start: isize,
    bytes: isize,
    data: *const c_void,
) {
    // SAFETY: as OpenGL requires.
    let data = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), bytes as usize) };
    gpu(|gpu| gpu.buffer(target)[start as usize..][..data.len()].copy_from_slice(data));
}

unsafe extern "system" fn glGenVertexArrays(count: i32, names: *mut u32) {
    // SAFETY: as OpenGL requires.
    unsafe { name_new(count, names) };
}
extern "system" fn glDeleteVertexArrays(_: i32, _: *const u32) {}
extern "system" fn glBindVertexArray(_: u32) {}
extern "system" fn glEnableVertexAttribArray(_: u32) {}
extern "system" fn glVertexAttribPointer(_: u32, _: i32, _: u32, _: u8, _: i32, _: *const c_void) {}
extern "system" fn glVertexAttribIPointer(_: u32, _: i32, _: u32, _: i32, _: *const c_void) {}

unsafe extern "system" fn glGenTextures(count: i32, names: *mut u32) {
    // SAFETY: as OpenGL requires.
    unsafe { name_new(count, names) };
}
unsafe extern "system" fn glDeleteTextures(count: i32, names: *const u32) {
    // SAFETY: as OpenGL requires.
    let names = unsafe { listed(count, names) };
    gpu(|gpu| gpu.textures.retain(|name, _| !names.contains(name)));
}
extern "system" fn glActiveTexture(_: u32) {}
extern "system" fn glBindTexture(target: u32, name: u32) {
    gpu(|gpu| gpu.bound.insert(target, name));
}
extern "system" fn glTexParameteri(_: u32, _: u32, _: i32) {}
extern "system" fn glTexStorage2D(target: u32, _: i32, _: u32, width: i32, height: i32) {
    gpu(|gpu| {
        let size = [width as usize, height as usize];
        let rgba8 = vec![0; size[0] * size[1] * 4];
        gpu.textures
            .insert(gpu.bound[&target], Picture { size, rgba8 });
        gpu.allocations += 1;
    });
}
unsafe extern "system" fn glTexSubImage2D(
    _: u32,
    _: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    _: u32,
    _: u32,
    data: *const c_void,
) {
    let bytes = width as usize * height as usize * 4;
    // SAFETY: as OpenGL requires.
    let data = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), bytes) };
    gpu(|gpu| {
        let picture = gpu.picture();
        let rows = picture.rows([x, y], [width, height]);
        for (row, data) in rows.into_iter().zip(data.chunks(width as usize * 4)) {
            picture.rgba8[row].copy_from_slice(data);
        }
    });
}
extern "system" fn glCopyTexSubImage2D(
    _: u32,
    _: i32,
    to_x: i32,
    to_y: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    gpu(|gpu| {
        let source = &gpu.textures[&gpu.attached];
        let rows = source.rows([x, y], [width, height]).into_iter();
        let copied: Vec<_> = rows.map(|row| source.rgba8[row].to_vec()).collect();
        let picture = gpu.picture();
        let rows = picture.rows([to_x, to_y], [width, height]);
        for (row, data) in rows.into_iter().zip(copied) {
            picture.rgba8[row].copy_from_slice(&data);
        }
    });
}

unsafe extern "system" fn glGenFramebuffers(count: i32, names: *mut u32) {
    // SAFETY: as OpenGL requires.
    unsafe { name_new(count, names) };
}
extern "system" fn glDeleteFramebuffers(_: i32, _: *const u32) {}
extern "system" fn glBindFramebuffer(target: u32, name: u32) {
    gpu(|gpu| gpu.bound.insert(target, name));
}
extern "system" fn glFramebufferTexture2D(_: u32, _: u32, _: u32, name: u32, _: i32) {
    gpu(|gpu| gpu.attached = name);
}

impl Gpu {
    /// The framebuffer that drawing goes to or reading comes from, where 0 is the window's.
    pub fn framebuffer(&self, target: u32) -> u32 {
        self.bound.get(&target).copied().unwrap_or(0)
    }
}
