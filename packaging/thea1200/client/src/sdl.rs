//! Dynamic SDL2 window, OpenGL ES 3.0 context, and raw input event host.
//!
//! Resolves `libSDL2-2.0.so.0` at runtime so cross-compiled ARM32 binaries run directly against
//! the console's Pandory Linux `malifb` SDL2 build without matching dev headers in the sysroot.

mod pads;

use libloading::Library;
pub use pads::PadModel;
use pads::{Pads, SdlGuid};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;

type Handle = *mut c_void;

const SDL_INIT_AUDIO: u32 = 0x0000_0010;
const SDL_INIT_VIDEO: u32 = 0x0000_0020;
const SDL_INIT_GAMECONTROLLER: u32 = 0x0000_2000;
const SDL_WINDOW_OPENGL: u32 = 0x0000_0002;
const SDL_WINDOW_RESIZABLE: u32 = 0x0000_0020;
const SDL_WINDOWPOS_CENTERED: i32 = 0x2fff_0000;
const AUDIO_S16LSB: u16 = 0x8010;

/// Output sample rate used when queuing stereo PCM16 audio to SDL2.
pub const AUDIO_SAMPLE_RATE: u32 = 44_100;

const SDL_GL_DOUBLEBUFFER: i32 = 5;
const SDL_GL_DEPTH_SIZE: i32 = 6;
const SDL_GL_CONTEXT_MAJOR_VERSION: i32 = 17;
const SDL_GL_CONTEXT_MINOR_VERSION: i32 = 18;
const SDL_GL_CONTEXT_PROFILE_MASK: i32 = 21;
const SDL_GL_CONTEXT_PROFILE_ES: i32 = 4;

const SDL_QUIT: u32 = 0x100;
const SDL_WINDOWEVENT: u32 = 0x200;
const SDL_KEYDOWN: u32 = 0x300;
const SDL_KEYUP: u32 = 0x301;
const SDL_TEXTINPUT: u32 = 0x303;
const SDL_MOUSEMOTION: u32 = 0x400;
const SDL_MOUSEBUTTONDOWN: u32 = 0x401;
const SDL_MOUSEBUTTONUP: u32 = 0x402;
const SDL_MOUSEWHEEL: u32 = 0x403;
const SDL_JOYDEVICEADDED: u32 = 0x605;
const SDL_CONTROLLERAXISMOTION: u32 = 0x650;
const SDL_CONTROLLERBUTTONDOWN: u32 = 0x651;
const SDL_CONTROLLERBUTTONUP: u32 = 0x652;
const SDL_CONTROLLERDEVICEADDED: u32 = 0x653;
const SDL_CONTROLLERDEVICEREMOVED: u32 = 0x654;

const SDL_WINDOWEVENT_SIZE_CHANGED: u8 = 6;
const SDL_WINDOWEVENT_FOCUS_LOST: u8 = 13;

/// Fixed-size raw SDL2 event union (56 bytes on all SDL 2.0 ABIs).
#[repr(C, align(8))]
#[derive(Clone, Copy)]
union RawSdlEvent {
    kind: u32,
    window: SdlWindowEvent,
    key: SdlKeyboardEvent,
    text: SdlTextInputEvent,
    motion: SdlMouseMotionEvent,
    button: SdlMouseButtonEvent,
    wheel: SdlMouseWheelEvent,
    controller_axis: SdlControllerAxisEvent,
    controller_button: SdlControllerButtonEvent,
    controller_device: SdlControllerDeviceEvent,
    padding: [u8; 56],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlWindowEvent {
    kind: u32,
    timestamp: u32,
    window_id: u32,
    event: u8,
    _pad: [u8; 3],
    data1: i32,
    data2: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlKeysym {
    scancode: u32,
    sym: i32,
    mod_state: u16,
    _unused: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlKeyboardEvent {
    kind: u32,
    timestamp: u32,
    window_id: u32,
    state: u8,
    repeat: u8,
    _pad: [u8; 2],
    keysym: SdlKeysym,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlTextInputEvent {
    kind: u32,
    timestamp: u32,
    window_id: u32,
    text: TypedText,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlMouseMotionEvent {
    kind: u32,
    timestamp: u32,
    window_id: u32,
    which: u32,
    state: u32,
    x: i32,
    y: i32,
    xrel: i32,
    yrel: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlMouseButtonEvent {
    kind: u32,
    timestamp: u32,
    window_id: u32,
    which: u32,
    button: u8,
    state: u8,
    clicks: u8,
    _pad: u8,
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlMouseWheelEvent {
    kind: u32,
    timestamp: u32,
    window_id: u32,
    which: u32,
    x: i32,
    y: i32,
    direction: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlAudioSpec {
    freq: i32,
    format: u16,
    channels: u8,
    silence: u8,
    samples: u16,
    padding: u16,
    size: u32,
    callback: *const c_void,
    userdata: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlControllerAxisEvent {
    kind: u32,
    timestamp: u32,
    which: i32,
    axis: u8,
    _pad: [u8; 3],
    value: i16,
    _pad2: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlControllerButtonEvent {
    kind: u32,
    timestamp: u32,
    which: i32,
    button: u8,
    state: u8,
    _pad: [u8; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SdlControllerDeviceEvent {
    kind: u32,
    timestamp: u32,
    which: i32,
}

macro_rules! sdl_api {
    ($($name:ident($($arg:ty),*) -> $result:ty;)+) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) -> $result,)+
            _lib: Library,
        }

        impl Api {
            fn load() -> Result<Self, String> {
                // SAFETY: loads standard system SDL 2.0 ABI symbols matching these C signatures.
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
    };
}

sdl_api! {
    SDL_SetHint(*const c_char, *const c_char) -> i32;
    SDL_Init(u32) -> i32;
    SDL_InitSubSystem(u32) -> i32;
    SDL_Quit() -> ();
    SDL_GetError() -> *const c_char;
    SDL_GetNumVideoDrivers() -> i32;
    SDL_GetVideoDriver(i32) -> *const c_char;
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
    SDL_PollEvent(*mut RawSdlEvent) -> i32;
    SDL_SetRelativeMouseMode(i32) -> i32;
    SDL_ShowCursor(i32) -> i32;
    SDL_WarpMouseInWindow(Handle, i32, i32) -> ();
    SDL_StartTextInput() -> ();
    SDL_GetVersion(*mut [u8; 3]) -> ();
    SDL_free(*mut c_void) -> ();
    SDL_NumJoysticks() -> i32;
    SDL_JoystickNameForIndex(i32) -> *const c_char;
    SDL_JoystickGetDeviceGUID(i32) -> SdlGuid;
    SDL_JoystickOpen(i32) -> Handle;
    SDL_JoystickClose(Handle) -> ();
    SDL_JoystickInstanceID(Handle) -> i32;
    SDL_JoystickNumAxes(Handle) -> i32;
    SDL_JoystickNumButtons(Handle) -> i32;
    SDL_JoystickNumHats(Handle) -> i32;
    SDL_IsGameController(i32) -> i32;
    SDL_GameControllerAddMapping(*const c_char) -> i32;
    SDL_GameControllerOpen(i32) -> Handle;
    SDL_GameControllerClose(Handle) -> ();
    SDL_GameControllerMapping(Handle) -> *mut c_char;
    SDL_OpenAudioDevice(*const c_char, i32, *const SdlAudioSpec, *mut SdlAudioSpec, i32) -> u32;
    SDL_PauseAudioDevice(u32, i32) -> ();
    SDL_QueueAudio(u32, *const c_void, u32) -> i32;
    SDL_GetQueuedAudioSize(u32) -> u32;
    SDL_CloseAudioDevice(u32) -> ();
}

/// The text of one key press: UTF-8 up to its first zero byte.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TypedText([u8; 32]);

impl TypedText {
    /// The text a key press types, for tests.
    #[cfg(test)]
    pub fn of(text: &str) -> Self {
        let mut bytes = [0; 32];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Self(bytes)
    }

    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|byte| *byte == 0);
        std::str::from_utf8(&self.0[..end.unwrap_or(self.0.len())]).unwrap_or_default()
    }
}

/// Decoded SDL2 input and window lifecycle events consumed by the main loop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SdlEvent {
    Quit,
    FocusLost,
    Key {
        scancode: u16,
        pressed: bool,
        repeat: bool,
    },
    Text(TypedText),
    MouseMotion {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    MouseButton {
        button: u8,
        pressed: bool,
        x: f32,
        y: f32,
    },
    MouseWheel {
        dy: i32,
    },
    ControllerAdded {
        instance_id: i32,
        model: PadModel,
    },
    ControllerRemoved {
        instance_id: i32,
    },
    ControllerAxis {
        instance_id: i32,
        axis: u8,
        value: f32,
    },
    ControllerButton {
        instance_id: i32,
        button: u8,
        pressed: bool,
    },
}

/// Decides whether `SDL_VIDEODRIVER=malifb` should be preferred when no display server is running.
pub fn should_prefer_malifb(
    sdl_driver_env: Option<&str>,
    display_env: Option<&str>,
    wayland_env: Option<&str>,
    available_drivers: &[String],
) -> bool {
    sdl_driver_env.is_none_or(str::is_empty)
        && display_env.is_none_or(str::is_empty)
        && wayland_env.is_none_or(str::is_empty)
        && available_drivers.iter().any(|name| name == "malifb")
}

pub struct Window {
    api: Api,
    handle: Handle,
    context: Handle,
    audio_device: u32,
    pads: Pads,
    pub driver: String,
    pub size: [i32; 2],
    pub swap_interval: i32,
}

impl Window {
    /// Opens an SDL2 OpenGL ES 3.0 window, preferring `malifb` when no X11/Wayland session runs.
    pub fn open(title: &str, requested_size: [i32; 2]) -> Result<Self, String> {
        let api = Api::load()?;
        let mut window = Self {
            api,
            handle: ptr::null_mut(),
            context: ptr::null_mut(),
            audio_device: 0,
            pads: Pads::default(),
            driver: String::new(),
            size: [0, 0],
            swap_interval: 0,
        };
        let title_c = CString::new(title).map_err(|e| e.to_string())?;
        let s = &window.api;
        // SAFETY: main-thread SDL2 calls; handles are validated before use and owned by `Window`.
        unsafe {
            let error = || {
                CStr::from_ptr((s.SDL_GetError)())
                    .to_string_lossy()
                    .into_owned()
            };
            let mut available = Vec::new();
            for index in 0..(s.SDL_GetNumVideoDrivers)() {
                let ptr = (s.SDL_GetVideoDriver)(index);
                if !ptr.is_null() {
                    available.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
                }
            }
            if should_prefer_malifb(
                std::env::var("SDL_VIDEODRIVER").ok().as_deref(),
                std::env::var("DISPLAY").ok().as_deref(),
                std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
                &available,
            ) {
                (s.SDL_SetHint)(c"SDL_VIDEODRIVER".as_ptr(), c"malifb".as_ptr());
            }
            (s.SDL_SetHint)(c"SDL_VIDEO_X11_FORCE_EGL".as_ptr(), c"1".as_ptr());
            let mut displays = ["DISPLAY", "WAYLAND_DISPLAY"]
                .map(std::env::var_os)
                .into_iter();
            if displays.all(|display| display.is_none_or(|name| name.is_empty())) {
                // SDL keeps quiet about gamepads while no window has the focus, and without a
                // desktop nothing may give it to one.
                let hint = c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS";
                (s.SDL_SetHint)(hint.as_ptr(), c"1".as_ptr());
            }
            if (s.SDL_Init)(SDL_INIT_VIDEO | SDL_INIT_GAMECONTROLLER) != 0 {
                return Err(error());
            }
            let current = (s.SDL_GetCurrentVideoDriver)();
            if current.is_null() {
                return Err(error());
            }
            window.driver = CStr::from_ptr(current).to_string_lossy().into_owned();
            if matches!(window.driver.as_str(), "dummy" | "offscreen") {
                return Err("no visible SDL2 display driver available".to_owned());
            }
            // Request OpenGL ES 3.0; fall back from 24-bit to 16-bit depth if needed on fbdev.
            let mut created = false;
            for depth in [24, 16] {
                for (attr, value) in [
                    (SDL_GL_DOUBLEBUFFER, 1),
                    (SDL_GL_DEPTH_SIZE, depth),
                    (SDL_GL_CONTEXT_MAJOR_VERSION, 3),
                    (SDL_GL_CONTEXT_MINOR_VERSION, 0),
                    (SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_ES),
                ] {
                    if (s.SDL_GL_SetAttribute)(attr, value) != 0 {
                        return Err(error());
                    }
                }
                let handle = (s.SDL_CreateWindow)(
                    title_c.as_ptr(),
                    SDL_WINDOWPOS_CENTERED,
                    SDL_WINDOWPOS_CENTERED,
                    requested_size[0],
                    requested_size[1],
                    SDL_WINDOW_OPENGL | SDL_WINDOW_RESIZABLE,
                );
                if handle.is_null() {
                    continue;
                }
                let context = (s.SDL_GL_CreateContext)(handle);
                if context.is_null() {
                    (s.SDL_DestroyWindow)(handle);
                    continue;
                }
                window.handle = handle;
                window.context = context;
                created = true;
                break;
            }
            if !created {
                return Err(format!("OpenGL ES 3.0 window creation failed: {}", error()));
            }
            let [w, h] = &mut window.size;
            (s.SDL_GL_GetDrawableSize)(window.handle, w, h);
            if *w < 1 || *h < 1 {
                return Err("empty OpenGL ES drawable".to_owned());
            }
            let _ = (s.SDL_GL_SetSwapInterval)(1);
            window.swap_interval = (s.SDL_GL_GetSwapInterval)();
            (s.SDL_StartTextInput)();
            window.open_connected_pads();
            window.try_open_audio();
        }
        Ok(window)
    }

    /// Returns whether an SDL2 stereo PCM16 audio playback device was opened.
    pub fn has_audio(&self) -> bool {
        self.audio_device != 0
    }

    /// Bytes currently queued in SDL2's audio playback ring.
    pub fn queued_audio_bytes(&self) -> u32 {
        if self.audio_device == 0 {
            return 0;
        }
        // SAFETY: `self.audio_device` is a live SDL2 playback device opened on this thread.
        unsafe { (self.api.SDL_GetQueuedAudioSize)(self.audio_device) }
    }

    /// Appends interleaved stereo `i16` samples (44.1 kHz) to SDL2's audio playback queue.
    pub fn queue_audio(&self, stereo_pcm16: &[i16]) {
        if self.audio_device == 0 || stereo_pcm16.is_empty() {
            return;
        }
        let bytes = bytemuck::cast_slice::<i16, u8>(stereo_pcm16);
        let Ok(len) = u32::try_from(bytes.len()) else {
            return;
        };
        // SAFETY: `bytes` is valid for `len` bytes during the synchronous copy inside SDL2.
        unsafe {
            let _ = (self.api.SDL_QueueAudio)(self.audio_device, bytes.as_ptr().cast(), len);
        }
    }

    /// SAFETY: caller holds initialized SDL2 library on the main thread.
    unsafe fn try_open_audio(&mut self) {
        // SAFETY: best-effort audio initialization; failure leaves `audio_device = 0`.
        unsafe {
            if (self.api.SDL_InitSubSystem)(SDL_INIT_AUDIO) != 0 {
                return;
            }
            let desired = SdlAudioSpec {
                freq: AUDIO_SAMPLE_RATE as i32,
                format: AUDIO_S16LSB,
                channels: 2,
                silence: 0,
                samples: 1024,
                padding: 0,
                size: 0,
                callback: ptr::null(),
                userdata: ptr::null_mut(),
            };
            let mut obtained = desired;
            let dev = (self.api.SDL_OpenAudioDevice)(ptr::null(), 0, &desired, &mut obtained, 0);
            if dev != 0 {
                (self.api.SDL_PauseAudioDevice)(dev, 0);
                self.audio_device = dev;
            }
        }
    }

    /// Creates a `glow` GLES dispatch table backed by this current context.
    pub fn gl(&self) -> glow::Context {
        // SAFETY: SDL made `self.context` current on the calling main thread.
        unsafe {
            glow::Context::from_loader_function_cstr(|name| {
                (self.api.SDL_GL_GetProcAddress)(name.as_ptr())
            })
        }
    }

    /// Toggles relative mouse capture for first-person look.
    pub fn set_relative_mouse(&self, enabled: bool) {
        // SAFETY: SDL video subsystem is initialized on the calling main thread.
        unsafe {
            let _ = (self.api.SDL_SetRelativeMouseMode)(i32::from(enabled));
            let _ = (self.api.SDL_ShowCursor)(i32::from(!enabled));
        }
    }

    /// Puts the mouse pointer in the middle of the window and returns where that is.
    pub fn center_mouse(&self) -> [f32; 2] {
        let [x, y] = self.size.map(|side| side / 2);
        // SAFETY: `self.handle` is live until `Window` drops.
        unsafe { (self.api.SDL_WarpMouseInWindow)(self.handle, x, y) };
        [x as f32, y as f32]
    }

    /// Presents the current backbuffer.
    pub fn swap(&self) {
        // SAFETY: `self.handle` is live until `Window` drops.
        unsafe {
            (self.api.SDL_GL_SwapWindow)(self.handle);
        }
    }

    /// Drains all queued SDL2 events into `out`.
    pub fn poll_events(&mut self, out: &mut Vec<SdlEvent>) {
        out.clear();
        let mut raw = RawSdlEvent { padding: [0; 56] };
        // SAFETY: main-thread SDL2 event polling; union fields match the `kind` discriminator.
        unsafe {
            while (self.api.SDL_PollEvent)(&mut raw) != 0 {
                match raw.kind {
                    SDL_QUIT => out.push(SdlEvent::Quit),
                    SDL_WINDOWEVENT => match raw.window.event {
                        SDL_WINDOWEVENT_SIZE_CHANGED => {
                            let [mut w, mut h] = [0, 0];
                            (self.api.SDL_GL_GetDrawableSize)(self.handle, &mut w, &mut h);
                            if w > 0 && h > 0 {
                                self.size = [w, h];
                            }
                        }
                        SDL_WINDOWEVENT_FOCUS_LOST => out.push(SdlEvent::FocusLost),
                        _ => {}
                    },
                    SDL_KEYDOWN | SDL_KEYUP => {
                        if let Ok(scancode) = u16::try_from(raw.key.keysym.scancode) {
                            out.push(SdlEvent::Key {
                                scancode,
                                pressed: raw.kind == SDL_KEYDOWN,
                                repeat: raw.key.repeat != 0,
                            });
                        }
                    }
                    SDL_TEXTINPUT => out.push(SdlEvent::Text(raw.text.text)),
                    SDL_MOUSEMOTION => out.push(SdlEvent::MouseMotion {
                        x: raw.motion.x as f32,
                        y: raw.motion.y as f32,
                        dx: raw.motion.xrel as f32,
                        dy: raw.motion.yrel as f32,
                    }),
                    SDL_MOUSEBUTTONDOWN | SDL_MOUSEBUTTONUP => out.push(SdlEvent::MouseButton {
                        button: raw.button.button,
                        pressed: raw.kind == SDL_MOUSEBUTTONDOWN,
                        x: raw.button.x as f32,
                        y: raw.button.y as f32,
                    }),
                    SDL_MOUSEWHEEL => {
                        let sign = if raw.wheel.direction == 1 { -1 } else { 1 };
                        let dy = raw.wheel.y.saturating_mul(sign);
                        if dy != 0 {
                            out.push(SdlEvent::MouseWheel { dy });
                        }
                    }
                    SDL_JOYDEVICEADDED | SDL_CONTROLLERDEVICEADDED => {
                        let index = raw.controller_device.which;
                        if let Some((instance_id, model)) = self.pads.open(&self.api, index) {
                            out.push(SdlEvent::ControllerAdded { instance_id, model });
                        }
                    }
                    SDL_CONTROLLERDEVICEREMOVED => {
                        let instance_id = raw.controller_device.which;
                        self.pads.close(&self.api, instance_id);
                        out.push(SdlEvent::ControllerRemoved { instance_id });
                    }
                    SDL_CONTROLLERAXISMOTION if self.pads.steers(raw.controller_axis.which) => {
                        let raw_val = raw.controller_axis.value;
                        let normalized = if raw_val < 0 {
                            (f32::from(raw_val) / 32768.0).clamp(-1.0, 1.0)
                        } else {
                            (f32::from(raw_val) / 32767.0).clamp(-1.0, 1.0)
                        };
                        out.push(SdlEvent::ControllerAxis {
                            instance_id: raw.controller_axis.which,
                            axis: raw.controller_axis.axis,
                            value: normalized,
                        });
                    }
                    SDL_CONTROLLERBUTTONDOWN | SDL_CONTROLLERBUTTONUP => {
                        let instance_id = raw.controller_button.which;
                        let pressed = raw.kind == SDL_CONTROLLERBUTTONDOWN;
                        let button = raw.controller_button.button;
                        out.push(SdlEvent::ControllerButton {
                            instance_id,
                            button: self.pads.button(instance_id, button, pressed),
                            pressed,
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    /// The connected gamepads, by the numbers their events carry.
    pub fn gamepads(&self) -> Vec<(i32, PadModel)> {
        self.pads.models()
    }

    /// SAFETY: caller holds initialized SDL2 game-controller subsystem on main thread.
    unsafe fn open_connected_pads(&mut self) {
        // SAFETY: forwarded from caller invariant.
        unsafe {
            let mut version = [0; 3];
            (self.api.SDL_GetVersion)(&mut version);
            let count = (self.api.SDL_NumJoysticks)();
            let [major, minor, patch] = version;
            println!("gamepads: {count} found by SDL {major}.{minor}.{patch}");
            for index in 0..count {
                let _ = self.pads.open(&self.api, index);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: each live handle belongs exclusively to this `Window` and is freed once.
        unsafe {
            let _ = (self.api.SDL_SetRelativeMouseMode)(0);
            if self.audio_device != 0 {
                (self.api.SDL_CloseAudioDevice)(self.audio_device);
            }
            self.pads.close_all(&self.api);
            if !self.context.is_null() {
                (self.api.SDL_GL_DeleteContext)(self.context);
            }
            if !self.handle.is_null() {
                (self.api.SDL_DestroyWindow)(self.handle);
            }
            (self.api.SDL_Quit)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_malifb_only_when_headless_and_unoverridden() {
        let with_malifb = vec!["x11".into(), "malifb".into(), "dummy".into()];
        let without_malifb = vec!["x11".into(), "dummy".into()];

        assert!(should_prefer_malifb(None, None, None, &with_malifb));
        assert!(!should_prefer_malifb(Some("x11"), None, None, &with_malifb));
        assert!(!should_prefer_malifb(None, Some(":0"), None, &with_malifb));
        assert!(!should_prefer_malifb(
            None,
            None,
            Some("wayland-0"),
            &with_malifb
        ));
        assert!(!should_prefer_malifb(None, None, None, &without_malifb));
    }
}
