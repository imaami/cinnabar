//! Measure EGL on the driver's default display, without an SDL native window.
//! Only a private pixel buffer is created. There is no framebuffer or DRM takeover.

use khronos_egl as egl;
use libloading::Library;
use std::ffi::c_void;
use std::ptr;

type Api = egl::DynamicInstance<egl::EGL1_3>;

pub struct Pbuffer {
    api: Api,
    display: egl::Display,
    surface: Option<egl::Surface>,
    context: Option<egl::Context>,
    gles: Library,
}

fn stage(action: &str) -> impl Fn(egl::Error) -> String + '_ {
    move |err| format!("{action}: {err:?} (0x{:04x})", egl::Int::from(err))
}

/// Try the standard SONAMEs and the combined library used on some older boards.
fn load<T, E: std::fmt::Display>(
    names: &[&str],
    open: impl Fn(&str) -> Result<T, E>,
) -> Result<T, String> {
    let mut errors = Vec::new();
    for &name in names {
        match open(name) {
            Ok(lib) => {
                println!("Loaded {name}");
                return Ok(lib);
            }
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    Err(errors.join(", "))
}

impl Pbuffer {
    pub fn open([w, h]: [i32; 2]) -> Result<Self, String> {
        // SAFETY: Linux EGL and GLES system libraries, loaded by standard SONAME.
        let api = load(&["libEGL.so.1", "libEGL.so", "libMali.so"], |name| unsafe {
            Api::load_required_from_filename(name)
        })?;
        // Identify the loaded driver even if no connection can be established.
        crate::libraries();
        // SAFETY: EGL_DEFAULT_DISPLAY is the defined null display selector.
        let display = unsafe { api.get_display(egl::DEFAULT_DISPLAY) }.ok_or_else(|| {
            api.get_error()
                .map(stage("eglGetDisplay(DEFAULT)"))
                .unwrap_or_else(|| "eglGetDisplay(DEFAULT): no display, no error code".into())
        })?;
        let (major, minor) = api.initialize(display).map_err(stage("eglInitialize"))?;
        let gles = load(&["libGLESv2.so.2", "libGLESv2.so", "libMali.so"], |name| {
            // SAFETY: Keep GLES symbols live until the current context is released.
            unsafe { Library::new(name) }
        })
        .inspect_err(|_| {
            let _ = api.terminate(display);
        })?;
        let mut target = Self {
            api,
            display,
            gles,
            surface: None,
            context: None,
        };
        let api = &target.api;
        let vendor = api
            .query_string(Some(display), egl::VENDOR)
            .map_err(stage("eglQueryString"))?;
        println!(
            "egl_display=DEFAULT EGL={major}.{minor} vendor={}",
            vendor.to_string_lossy()
        );
        api.bind_api(egl::OPENGL_ES_API)
            .map_err(stage("eglBindAPI"))?;
        let attributes = [
            egl::SURFACE_TYPE,
            egl::PBUFFER_BIT,
            egl::RENDERABLE_TYPE,
            egl::OPENGL_ES2_BIT,
            egl::RED_SIZE,
            5,
            egl::GREEN_SIZE,
            6,
            egl::BLUE_SIZE,
            5,
            egl::DEPTH_SIZE,
            16,
            egl::NONE,
        ];
        let config = api
            .choose_first_config(display, &attributes)
            .map_err(stage("eglChooseConfig"))?
            .ok_or("eglChooseConfig: no GLES 2 pbuffer with RGB565 or better and 16-bit depth")?;
        let size = [egl::WIDTH, w, egl::HEIGHT, h, egl::NONE];
        target.surface = Some(
            api.create_pbuffer_surface(display, config, &size)
                .map_err(stage("eglCreatePbufferSurface"))?,
        );
        target.context = Some(
            api.create_context(
                display,
                config,
                None,
                &[egl::CONTEXT_CLIENT_VERSION, 2, egl::NONE],
            )
            .map_err(stage("eglCreateContext"))?,
        );
        api.make_current(display, target.surface, target.surface, target.context)
            .map_err(stage("eglMakeCurrent"))?;
        println!("Pbuffer={w}x{h}");
        Ok(target)
    }

    /// The caller drops the GL table before this pbuffer and its dynamic libraries.
    pub fn gl(&self) -> Result<glow::Context, String> {
        // SAFETY: this thread has a current ES context. Core entry points come
        // from the GLES library itself, including on EGL 1.4 and older.
        unsafe {
            self.gles
                .get::<*const c_void>(b"glGetString\0")
                .map_err(|e| e.to_string())?;
            Ok(glow::Context::from_loader_function_cstr(|name| {
                self.gles
                    .get::<*const c_void>(name.to_bytes_with_nul())
                    .map_or(ptr::null(), |f| *f)
            }))
        }
    }
}

impl Drop for Pbuffer {
    fn drop(&mut self) {
        if let Some(ctx) = self.context {
            let _ = self.api.make_current(self.display, None, None, None);
            let _ = self.api.destroy_context(self.display, ctx);
        }
        if let Some(surface) = self.surface {
            let _ = self.api.destroy_surface(self.display, surface);
        }
        let _ = self.api.terminate(self.display);
    }
}
