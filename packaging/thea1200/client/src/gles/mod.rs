//! OpenGL ES 3.0 diagnostics, texture array management, and terrain rendering.

pub mod block_entities;
pub mod entities;
pub mod objects;
pub mod particles;
pub mod ring;
pub mod screens;
pub mod sky;
pub mod terrain;
pub mod textures;
pub mod ui;

use glam::{Mat4, Vec3};
use glow::HasContext as _;

/// How one frame looks at the world.
#[derive(Clone, Copy, Debug)]
pub struct WorldView {
    pub camera: Vec3,
    /// Projects positions relative to the camera.
    pub view_proj: Mat4,
    /// The distances at which fog starts and hides everything.
    pub fog_range: [f32; 2],
    pub fog_color: [f32; 3],
}

/// Queried GLES device identity and hardware limits relevant to texture sharding and budgets.
#[derive(Clone, Debug)]
pub struct GpuInfo {
    pub vendor: String,
    pub renderer: String,
    pub version: String,
    pub max_texture_size: u32,
    pub max_array_layers: u32,
    pub max_texture_units: u32,
    pub vertex_storage_blocks: i32,
    pub fragment_storage_blocks: i32,
    pub has_texture_view: bool,
    pub has_base_vertex: bool,
    pub is_software: bool,
}

/// Identifies known CPU rasterizers so performance reports never misattribute software timings.
pub fn is_software_renderer(renderer: &str) -> bool {
    let lower = renderer.to_ascii_lowercase();
    [
        "llvmpipe",
        "softpipe",
        "swrast",
        "swiftshader",
        "software",
        "lavapipe",
        "openswr",
        "mesa x11",
        "swr (",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Probes the current OpenGL ES 3.0+ context and enforces minimum required capabilities.
pub fn probe_gpu(gl: &glow::Context) -> Result<GpuInfo, String> {
    let version = gl.version();
    // SAFETY: caller made the OpenGL ES context current on this thread.
    unsafe {
        let vendor = gl.get_parameter_string(glow::VENDOR);
        let renderer = gl.get_parameter_string(glow::RENDERER);
        let version_str = gl.get_parameter_string(glow::VERSION);
        if !version.is_embedded || version.major < 3 || renderer.trim().is_empty() {
            return Err(format!(
                "OpenGL ES 3.0+ required, found {version_str:?} ({renderer:?})"
            ));
        }
        let max_texture_size = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(256) as u32;
        let max_array_layers = gl.get_parameter_i32(glow::MAX_ARRAY_TEXTURE_LAYERS).max(1) as u32;
        let max_texture_units = gl.get_parameter_i32(glow::MAX_TEXTURE_IMAGE_UNITS).max(1) as u32;
        let extensions = gl.supported_extensions();
        let has_texture_view = extensions.contains("GL_EXT_texture_view")
            || extensions.contains("GL_OES_texture_view");
        let has_base_vertex = extensions.contains("GL_EXT_draw_elements_base_vertex")
            || extensions.contains("GL_OES_draw_elements_base_vertex");
        let (vertex_storage_blocks, fragment_storage_blocks) =
            if (version.major, version.minor) >= (3, 1) {
                (
                    gl.get_parameter_i32(glow::MAX_VERTEX_SHADER_STORAGE_BLOCKS),
                    gl.get_parameter_i32(glow::MAX_FRAGMENT_SHADER_STORAGE_BLOCKS),
                )
            } else {
                (0, 0)
            };
        let is_software = is_software_renderer(&renderer);
        Ok(GpuInfo {
            vendor,
            renderer,
            version: version_str,
            max_texture_size,
            max_array_layers,
            max_texture_units,
            vertex_storage_blocks,
            fragment_storage_blocks,
            has_texture_view,
            has_base_vertex,
            is_software,
        })
    }
}

/// Reads total Linux physical memory in bytes from `/proc/meminfo`, or 0 if unavailable.
pub fn total_memory_bytes() -> u64 {
    let Ok(text) = std::fs::read_to_string("/proc/meminfo") else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kib = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            return kib.saturating_mul(1024);
        }
    }
    0
}

/// Formats selected Linux RAM and process RSS counters as one diagnostic line.
pub fn memory_summary() -> String {
    let mut parts = Vec::new();
    for path in ["/proc/meminfo", "/proc/self/status"] {
        let Ok(data) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in data.lines() {
            if let Some((key, value)) = line.split_once(':')
                && matches!(
                    key,
                    "MemTotal" | "MemAvailable" | "MemFree" | "VmHWM" | "VmRSS"
                )
            {
                parts.push(format!("{key}={}", value.trim()));
            }
        }
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_software_renderers_without_flagging_mali() {
        assert!(is_software_renderer("llvmpipe (LLVM 19.1.1, 256 bits)"));
        assert!(is_software_renderer("Mesa softpipe"));
        assert!(!is_software_renderer("Mali-T720"));
    }
}
