//! SDL2 owns the window and EGL context. Resolve symbols on the target so a
//! cross build doesn't need matching development packages in the sysroot.

use glow::HasContext as _;
use libloading::Library;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;

type Handle = *mut c_void;
const VIDEO: u32 = 0x20;
const OPENGL: u32 = 2;
const SOFTWARE: u32 = 1;
const STREAMING: i32 = 1;
const FLIP_VERTICAL: i32 = 2;
// SDL_PIXELFORMAT_RGBA32 on little-endian Linux, with R in the first byte.
const RGBA32: u32 = if cfg!(target_endian = "little") {
    0x16762004
} else {
    0x16462004
};
const CENTER: i32 = 0x2fff0000;
const QUIT: u32 = 0x100;
const ESCAPE: usize = 41;

macro_rules! api {
    ($($name:ident($($arg:ty),*) -> $result:ty;)+) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) -> $result,)+
            _lib: Library,
        }

        impl Api {
            /// Retain the library for the lifetime of the SDL2 function pointers.
            fn load() -> Result<Self, String> {
                // SAFETY: only the system SDL2 ABI is requested with its C signatures.
                unsafe {
                    let lib = Library::new("libSDL2-2.0.so.0")
                        .or_else(|_| Library::new("libSDL2.so"))
                        .map_err(|e| format!("SDL2 unavailable for this ABI: {e}"))?;
                    Ok(Self {
                        $($name: *lib.get(stringify!($name).as_bytes())
                            .map_err(|e| e.to_string())?,)+
                        _lib: lib,
                    })
                }
            }
        }
    }
}

api! {
    SDL_SetHint(*const c_char, *const c_char) -> i32;
    SDL_Init(u32) -> i32;
    SDL_Quit() -> ();
    SDL_GetError() -> *const c_char;
    SDL_GetNumVideoDrivers() -> i32;
    SDL_GetVideoDriver(i32) -> *const c_char;
    SDL_CreateRenderer(Handle, i32, u32) -> Handle;
    SDL_DestroyRenderer(Handle) -> ();
    SDL_CreateTexture(Handle, u32, i32, i32, i32) -> Handle;
    SDL_UpdateTexture(Handle, Handle, *const c_void, i32) -> i32;
    SDL_RenderCopyEx(Handle, Handle, Handle, Handle, f64, Handle, i32) -> i32;
    SDL_RenderPresent(Handle) -> ();
    SDL_GetCurrentVideoDriver() -> *const c_char;
    SDL_GL_SetAttribute(i32, i32) -> i32;
    SDL_CreateWindow(*const c_char, i32, i32, i32, i32, u32) -> Handle;
    SDL_DestroyWindow(Handle) -> ();
    SDL_GL_CreateContext(Handle) -> Handle;
    SDL_GL_DeleteContext(Handle) -> ();
    SDL_GL_GetProcAddress(*const c_char) -> *const c_void;
    SDL_GL_GetDrawableSize(Handle, *mut i32, *mut i32) -> ();
    SDL_GL_SetSwapInterval(i32) -> i32;
    SDL_GL_GetSwapInterval() -> i32;
    SDL_GL_SwapWindow(Handle) -> ();
    SDL_PumpEvents() -> ();
    SDL_HasEvent(u32) -> i32;
    SDL_GetKeyboardState(*mut i32) -> *const u8;
}

pub struct Window {
    api: Api,
    handle: Handle,
    context: Handle,
    renderer: Handle,
    texture: Handle,
    pixels: Vec<u8>,
    pub size: [i32; 2],
}

impl Window {
    /// Request native GLES or a software window that receives RGBA readbacks.
    pub fn open(copy: bool) -> Result<Self, String> {
        let api = Api::load()?;
        let mut window = Self {
            api,
            handle: ptr::null_mut(),
            context: ptr::null_mut(),
            renderer: ptr::null_mut(),
            texture: ptr::null_mut(),
            pixels: Vec::new(),
            size: [0; 2],
        };
        let s = &window.api;
        // SAFETY: main-thread SDL2 calls. Validate handles before use and retain both in Window.
        unsafe {
            let error = || {
                CStr::from_ptr((s.SDL_GetError)())
                    .to_string_lossy()
                    .into_owned()
            };
            for i in 0..(s.SDL_GetNumVideoDrivers)() {
                let name = (s.SDL_GetVideoDriver)(i);
                if !name.is_null() {
                    println!("SDL2 available={}", CStr::from_ptr(name).to_string_lossy());
                }
            }
            if copy {
                (s.SDL_SetHint)(c"SDL_FRAMEBUFFER_ACCELERATION".as_ptr(), c"0".as_ptr());
            }
            // On GLES-only X11 systems the default path may require a missing libGL.
            (s.SDL_SetHint)(c"SDL_VIDEO_X11_FORCE_EGL".as_ptr(), c"1".as_ptr());
            if (s.SDL_Init)(VIDEO) != 0 {
                return Err(error());
            }
            let driver = (s.SDL_GetCurrentVideoDriver)();
            if driver.is_null() {
                return Err(error());
            }
            let driver = CStr::from_ptr(driver).to_string_lossy();
            println!("SDL2 video={driver}");
            if matches!(driver.as_ref(), "dummy" | "offscreen") {
                return Err("No visible display backend".into());
            }
            if !copy {
                // SDL_GL_DOUBLEBUFFER, DEPTH_SIZE, CONTEXT_MAJOR/MINOR_VERSION and PROFILE_ES.
                for (key, value) in [(5, 1), (6, 16), (17, 2), (18, 0), (21, 4)] {
                    if (s.SDL_GL_SetAttribute)(key, value) != 0 {
                        return Err(error());
                    }
                }
            }
            let [width, height] = crate::SIZE;
            window.handle = (s.SDL_CreateWindow)(
                c"THEA1200 | GLES relief test".as_ptr(),
                CENTER,
                CENTER,
                width,
                height,
                if copy { 0 } else { OPENGL },
            );
            if window.handle.is_null() {
                return Err(error());
            }
            if copy {
                window.size = crate::SIZE;
                window.renderer = (s.SDL_CreateRenderer)(window.handle, -1, SOFTWARE);
                if window.renderer.is_null() {
                    return Err(format!("SDL_CreateRenderer: {}", error()));
                }
                window.texture =
                    (s.SDL_CreateTexture)(window.renderer, RGBA32, STREAMING, width, height);
                if window.texture.is_null() {
                    return Err(format!("SDL_CreateTexture: {}", error()));
                }
                window.pixels = vec![0; (width * height * 4) as usize];
                return Ok(window);
            }
            window.context = (s.SDL_GL_CreateContext)(window.handle);
            if window.context.is_null() {
                return Err(error());
            }
            let [w, h] = &mut window.size;
            (s.SDL_GL_GetDrawableSize)(window.handle, w, h);
            if *w < 1 || *h < 1 {
                return Err("Empty drawable".into());
            }
            (s.SDL_GL_SetSwapInterval)(0);
            let interval = (s.SDL_GL_GetSwapInterval)();
            println!("Drawable={w}x{h} swap_interval={interval}");
        }
        Ok(window)
    }

    /// The caller keeps this window current until the returned GL dispatch table drops.
    pub fn gl(&self) -> glow::Context {
        // SAFETY: SDL made our context current. The table is private to the main thread.
        unsafe {
            glow::Context::from_loader_function_cstr(|p| {
                (self.api.SDL_GL_GetProcAddress)(p.as_ptr())
            })
        }
    }

    /// Present and stop on Escape or a window close request.
    pub fn present(&mut self, gl: &glow::Context) -> Result<(), String> {
        // SAFETY: SDL owns the live handle and keyboard state. Check its length before indexing.
        unsafe {
            if self.renderer.is_null() {
                (self.api.SDL_GL_SwapWindow)(self.handle);
            } else {
                // A fixed-size pbuffer and matching 32-bit texture share the RGBA byte order.
                // SDL's software renderer flips bottom-up GL scanlines for the X11 window.
                let [w, h] = crate::SIZE;
                let dst = glow::PixelPackData::Slice(Some(&mut self.pixels));
                gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, dst);
                let null = ptr::null_mut();
                let src = self.pixels.as_ptr().cast();
                if (self.api.SDL_UpdateTexture)(self.texture, null, src, 4 * w) != 0
                    || (self.api.SDL_RenderCopyEx)(
                        self.renderer,
                        self.texture,
                        null,
                        null,
                        0.,
                        null,
                        FLIP_VERTICAL,
                    ) != 0
                {
                    let err = CStr::from_ptr((self.api.SDL_GetError)()).to_string_lossy();
                    return Err(format!("SDL copy: {err}"));
                }
                (self.api.SDL_RenderPresent)(self.renderer);
            }
            (self.api.SDL_PumpEvents)();
            let mut keys = 0;
            let state = (self.api.SDL_GetKeyboardState)(&mut keys);
            if (self.api.SDL_HasEvent)(QUIT) != 0
                || (!state.is_null() && keys > ESCAPE as i32 && *state.add(ESCAPE) != 0)
            {
                return Err("Stopped by user".into());
            }
            Ok(())
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if self.handle.is_null() || (self.context.is_null() && self.renderer.is_null()) {
            crate::libraries();
        }
        // SAFETY: each non-null handle is owned by this instance and released once.
        unsafe {
            if !self.context.is_null() {
                (self.api.SDL_GL_DeleteContext)(self.context);
            }
            if !self.renderer.is_null() {
                // SDL_DestroyRenderer also releases its associated textures.
                (self.api.SDL_DestroyRenderer)(self.renderer);
            }
            if !self.handle.is_null() {
                (self.api.SDL_DestroyWindow)(self.handle);
            }
            (self.api.SDL_Quit)();
        }
    }
}
