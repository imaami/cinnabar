//! Offline compatibility test for the THEA1200 branch.
//! Run `cargo run --release -p thea1200 -- --smoke` on a Linux SDL2 desktop.
//! Omit `--smoke` to time three synthetic loads. Exit 2 indicates a software renderer.
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "The USB report captures diagnostic output"
)]

mod geometry;
mod gles;
mod pbuffer;
mod scene;
mod window;

use glow::HasContext as _;
use std::ffi::OsString;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const SIZE: [i32; 2] = [640, 360];

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Mode {
    Window,
    Pbuffer,
    Copy,
}

fn options(args: impl IntoIterator<Item = OsString>) -> Option<(Mode, bool)> {
    let (mut mode, mut quick) = (Mode::Window, false);
    for arg in args {
        match arg.to_str()? {
            "--smoke" if !quick => quick = true,
            "--pbuffer" if mode == Mode::Window => mode = Mode::Pbuffer,
            "--copy" if mode == Mode::Window => mode = Mode::Copy,
            _ => return None,
        }
    }
    Some((mode, quick))
}

/// Print just graphics library names, never process addresses or environment contents.
fn libraries() {
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
        return;
    };
    let libs = maps
        .lines()
        .filter_map(|line| line.rsplit_once('/').map(|x| x.1))
        .filter(|file| {
            [
                "libEGL", "libGLES", "libMali", "libmali", "libSDL2", "libGLX", "libgbm", "libdrm",
            ]
            .iter()
            .any(|prefix| file.starts_with(prefix))
                || file.ends_with("_dri.so")
        })
        .collect::<std::collections::BTreeSet<_>>();
    for file in libs {
        println!("mapped={file}");
    }
}

/// Known CPU adapters cannot give us useful GPU timings.
fn software(renderer: &str) -> bool {
    let name = renderer.to_ascii_lowercase();
    "llvmpipe softpipe swrast swiftshader software lavapipe openswr"
        .split_ascii_whitespace()
        .chain(["mesa x11", "swr ("])
        .any(|id| name.contains(id))
}

/// Retain only memory counters. Skip fields that older Linux kernels lack.
fn memory() {
    for path in ["/proc/meminfo", "/proc/self/status"] {
        let Ok(data) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in data.lines() {
            if matches!(
                line.split_once(':').map(|x| x.0),
                Some(
                    "MemTotal"
                        | "MemAvailable"
                        | "MemFree"
                        | "Buffers"
                        | "Cached"
                        | "SReclaimable"
                        | "Shmem"
                        | "SwapFree"
                        | "VmHWM"
                        | "VmRSS"
                        | "VmSwap"
                )
            ) {
                println!("{line}");
            }
        }
    }
}

/// Log the actual ES context and the limits relevant to a future client backend.
fn identify(gl: &glow::Context) -> Result<bool, String> {
    let version = gl.version();
    // SAFETY: the owner has made this context current. SSBO limits require ES 3.1.
    unsafe {
        let renderer = gl.get_parameter_string(glow::RENDERER);
        println!(
            "vendor={} renderer={renderer} version={}",
            gl.get_parameter_string(glow::VENDOR),
            gl.get_parameter_string(glow::VERSION)
        );
        if !version.is_embedded || version.major < 2 || renderer.trim().is_empty() {
            return Err("Missing GLES 2 or newer renderer".into());
        }
        let extensions = gl.supported_extensions();
        for name in [
            "GL_EXT_texture_view",
            "GL_OES_texture_view",
            "GL_EXT_draw_elements_base_vertex",
            "GL_OES_draw_elements_base_vertex",
        ] {
            println!("{name}={}", extensions.contains(name));
        }
        if (version.major, version.minor) >= (3, 0) {
            println!(
                "max_texture_size={} max_array_texture_layers={} max_texture_image_units={}",
                gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE),
                gl.get_parameter_i32(glow::MAX_ARRAY_TEXTURE_LAYERS),
                gl.get_parameter_i32(glow::MAX_TEXTURE_IMAGE_UNITS),
            );
        }
        if (version.major, version.minor) >= (3, 1) {
            println!(
                "vertex_storage_blocks={} fragment_storage_blocks={}",
                gl.get_parameter_i32(glow::MAX_VERTEX_SHADER_STORAGE_BLOCKS),
                gl.get_parameter_i32(glow::MAX_FRAGMENT_SHADER_STORAGE_BLOCKS)
            );
        }
        Ok(software(&renderer))
    }
}

fn run(mode: Mode, quick: bool) -> Result<bool, String> {
    println!(
        "THEA1200 | {} | relief | mode={mode:?}",
        std::env::consts::ARCH
    );
    memory();
    match mode {
        Mode::Window => {
            let mut win = window::Window::open(false)?;
            let gl = win.gl();
            measure(&gl, win.size, quick, || win.present(&gl))
        }
        Mode::Pbuffer | Mode::Copy => {
            let mut win = (mode == Mode::Copy)
                .then(|| window::Window::open(true))
                .transpose()?;
            let buffer = pbuffer::Pbuffer::open(SIZE)?;
            let gl = buffer.gl()?;
            if let Some(ref mut win) = win {
                println!("Presentation: GPU readback to SDL software window");
                measure(&gl, SIZE, quick, || win.present(&gl))
            } else {
                println!(
                    "Offscreen only. No TV presentation. Each frame waits for GPU completion."
                );
                measure(&gl, SIZE, quick, || {
                    // SAFETY: this thread owns the current pbuffer context.
                    unsafe { gl.finish() };
                    Ok(())
                })
            }
        }
    }
}

/// One warm frame includes pixel verification. Timed frames reuse geometry.
fn measure(
    gl: &glow::Context,
    size: [i32; 2],
    quick: bool,
    mut present: impl FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    libraries();
    let sw = identify(gl)?;
    if sw {
        println!("CPU software renderer detected. Disregard performance results.");
    }
    let mut pipe = gles::Pipeline::new(gl, size)?;
    let aspect = size[0] as f32 / size[1] as f32;
    let palette = scene::palette()?;
    for radius in [2, 3, 5] {
        let start = Instant::now();
        let data = scene::relief(&palette, radius);
        let mesh_time = start.elapsed();
        let count = data.len() / 4;
        let bytes = size_of_val(data.as_slice());
        pipe.upload(&data)?;
        drop(data);
        println!(
            "radius={radius} quads={count} vbo_bytes={bytes} mesh_ms={:.2} upload_ms={:.2}",
            mesh_time.as_secs_f64() * 1000.,
            (start.elapsed() - mesh_time).as_secs_f64() * 1000.
        );
        pipe.draw(scene::camera(0.35, aspect));
        pipe.verify(size)?;
        println!("Center readback passed");
        present()?;
        pipe.check()?;
        if quick {
            continue;
        }
        const MAX_FRAMES: usize = 240;
        let mut times = Vec::with_capacity(MAX_FRAMES);
        let begin = Instant::now();
        while times.len() < MAX_FRAMES && begin.elapsed() < Duration::from_secs(3) {
            let frame = Instant::now();
            let angle = 0.35 + times.len() as f32 * 0.014;
            pipe.draw(scene::camera(angle, aspect));
            present()?;
            times.push(frame.elapsed());
        }
        // SAFETY: the original context is still current.
        unsafe { gl.finish() };
        let duration = begin.elapsed();
        pipe.check()?;
        if times.is_empty() || duration.is_zero() {
            return Err("No timed frames".into());
        }
        times.sort_unstable();
        let percentile =
            |p: usize| times[(p * times.len()).div_ceil(100) - 1].as_secs_f64() * 1000.;
        println!(
            "frames={} elapsed_s={:.3} synthetic_fps={:.2} frame_loop_ms_p50={:.2} p95={:.2}",
            times.len(),
            duration.as_secs_f64(),
            times.len() as f64 / duration.as_secs_f64(),
            percentile(50usize),
            percentile(95usize)
        );
        memory();
    }
    Ok(sw)
}

fn main() -> ExitCode {
    let Some((mode, quick)) = options(std::env::args_os().skip(1)) else {
        eprintln!("Usage: thea1200 [--pbuffer | --copy] [--smoke]");
        return ExitCode::from(64);
    };
    match run(mode, quick) {
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::from(2),
        Err(message) if message == "Stopped by user" => ExitCode::from(130),
        Err(message) => {
            eprintln!("Test failed: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn display_modes_are_exclusive_and_smoke_is_independent() {
        let parse = |s: &str| super::options(s.split_whitespace().map(Into::into));
        assert_eq!(parse(""), Some((super::Mode::Window, false)));
        assert_eq!(parse("--smoke --copy"), Some((super::Mode::Copy, true)));
        assert_eq!(
            parse("--pbuffer --smoke"),
            Some((super::Mode::Pbuffer, true))
        );
        for args in [
            "--copy --pbuffer",
            "--smoke --smoke",
            "--copy --copy",
            "--oops",
        ] {
            assert_eq!(parse(args), None);
        }
    }

    #[test]
    fn recognize_software_even_in_a_composite_name() {
        assert!(super::software(
            "ANGLE (Google, Vulkan 1.3.0 SwiftShader Device)"
        ));
        assert!(super::software("Mesa llvmpipe (LLVM)"));
        assert!(!super::software("Mali-T720"));
    }
}
