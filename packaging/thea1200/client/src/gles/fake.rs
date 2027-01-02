//! An OpenGL that only keeps buffers in memory, for tests without a GPU.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_void};

/// What the calls on this thread left behind.
#[derive(Default)]
pub struct Gpu {
    names: u32,
    pub buffers: HashMap<u32, Vec<u8>>,
    /// How often a buffer got memory.
    pub allocations: usize,
    bound: HashMap<u32, u32>,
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
extern "system" fn glBufferData(target: u32, bytes: isize, data: *const c_void, _: u32) {
    assert!(
        data.is_null(),
        "contents are written apart from the allocation"
    );
    gpu(|gpu| {
        *gpu.buffer(target) = vec![0; bytes as usize];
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
