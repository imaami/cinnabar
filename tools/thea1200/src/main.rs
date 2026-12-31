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
mod scene;
mod window;

use glow::HasContext as _;
use std::process::ExitCode;
use std::time::{Duration, Instant};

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
                Some("MemTotal" | "MemAvailable" | "MemFree" | "VmHWM" | "VmRSS" | "VmSwap")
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

/// One warm frame includes pixel verification. Timed swaps share the same
/// geometry, with a final drain included in throughput to bound queued work.
fn run(quick: bool) -> Result<bool, String> {
    println!("THEA1200 | {} | relief", std::env::consts::ARCH);
    memory();
    let win = window::Window::open()?;
    let gl = win.gl();
    let sw = identify(&gl)?;
    if sw {
        println!("CPU software renderer detected. Disregard performance results.");
    }
    let mut pipe = gles::Pipeline::new(&gl, win.size)?;
    let aspect = win.size[0] as f32 / win.size[1] as f32;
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
        pipe.verify(win.size)?;
        println!("Center readback passed");
        win.present()?;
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
            win.present()?;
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
            "frames={} elapsed_s={:.3} synthetic_fps={:.2} swap_loop_ms_p50={:.2} p95={:.2}",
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
    let mut args = std::env::args_os().skip(1);
    let quick = match args.next() {
        None => false,
        Some(arg) if arg == "--smoke" && args.next().is_none() => true,
        _ => {
            eprintln!("Usage: thea1200 [--smoke]");
            return ExitCode::from(64);
        }
    };
    match run(quick) {
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::from(2),
        Err(message) => {
            eprintln!("Test failed: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn recognize_software_even_in_a_composite_name() {
        assert!(super::software(
            "ANGLE (Google, Vulkan 1.3.0 SwiftShader Device)"
        ));
        assert!(super::software("Mesa llvmpipe (LLVM)"));
        assert!(!super::software("Mali-T720"));
    }
}
