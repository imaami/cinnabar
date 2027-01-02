//! Offline meshed-terrain runner for hardware verification without a Bedrock server.

use crate::cli::RunMode;
use crate::gles::WorldView;
use crate::gles::terrain::{OPAQUE_PASSES, TRANSLUCENT_PASSES, TerrainPipeline};
use crate::gles::textures::GpuTerrainTextures;
use crate::input::InputHost;
use crate::mesh_expand::expand_chunk_mesh;
use crate::sdl::Window;
use crate::session::{apply_look_delta, camera_view_proj};
use crate::world_renderer::WorldRenderer;
use anyhow::{Result, bail};
use assets::{
    BlockFlags, BlockOverlay, BlockVisual, ContributorRole, LightProperties, Material,
    NetworkIdMode, RuntimeAssets, TextureArray, TextureMip, TextureRef, VisualKind, VisualSupport,
};
use glam::Vec3;
use glow::HasContext as _;
use meshing::{
    BlockClassifier, FullBrightLightSampler, MeshScratch, PackedBiomeRecord,
    mesh_sub_chunk_in_neighbourhood_with_scratch,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use world::{MeshNeighbourhood, SUB_CHUNK_SIDE as SIDE, SubChunk, SubChunkKey};

const CLEAR_SKY: [f32; 3] = [0.46, 0.70, 0.92];

/// Builds an original 3-material terrain overlay (grass, stone, sand) when no
/// compiled world carrier is present so offline hardware tests exercise real textured cubes.
pub fn offline_assets() -> Result<RuntimeAssets> {
    let base = RuntimeAssets::diagnostic();
    let tiles = [
        ([95u8, 168, 72], [72u8, 134, 54]),
        ([132u8, 136, 144], [104u8, 108, 116]),
        ([198u8, 174, 112], [172u8, 148, 92]),
    ];
    let texture = build_mipmapped_tile_array(&tiles);
    let make_cube = |material_id: u32| {
        let mut cube = BlockVisual::diagnostic(
            BlockFlags::CUBE_GEOMETRY | BlockFlags::OCCLUDES_FULL_FACE,
            ContributorRole::Primary,
        );
        cube.kind = VisualKind::Cube;
        cube.support = VisualSupport::VanillaFallback;
        cube.faces = [material_id; 6];
        cube
    };
    let overlay_page = base.texture_pages().len() as u32;
    let overlay = BlockOverlay {
        visuals: vec![make_cube(0), make_cube(1), make_cube(2)],
        light_properties: vec![LightProperties::OPAQUE_DARK; 3],
        materials: vec![
            Material {
                texture: TextureRef::new(overlay_page, 0).map_err(|e| anyhow::anyhow!("{e}"))?,
                ..Material::unvaried()
            },
            Material {
                texture: TextureRef::new(overlay_page, 1).map_err(|e| anyhow::anyhow!("{e}"))?,
                ..Material::unvaried()
            },
            Material {
                texture: TextureRef::new(overlay_page, 2).map_err(|e| anyhow::anyhow!("{e}"))?,
                ..Material::unvaried()
            },
        ],
        base_texture_pages: overlay_page,
        textures: vec![texture],
        ..Default::default()
    };
    base.with_block_overlay(1, &overlay)
        .map_err(|e| anyhow::anyhow!("build offline terrain overlay: {e}"))
}

fn build_mipmapped_tile_array(tiles: &[([u8; 3], [u8; 3])]) -> TextureArray {
    let layers = tiles.len();
    let mut mip0 = Vec::with_capacity(layers * 16 * 16 * 4);
    for &(base_rgb, border_rgb) in tiles {
        for y in 0..16 {
            for x in 0..16 {
                let edge = x == 0 || y == 0 || x == 15 || y == 15;
                let checker = ((x / 4) + (y / 4)) & 1 == 0;
                let c = if edge {
                    border_rgb
                } else if checker {
                    base_rgb
                } else {
                    base_rgb.map(|ch| ch.saturating_sub(14))
                };
                mip0.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    }
    let mut mips = Vec::with_capacity(5);
    let mut size = 16usize;
    let mut prev = mip0;
    loop {
        mips.push(TextureMip {
            size: size as u32,
            rgba8: prev.clone().into_boxed_slice(),
        });
        if size == 1 {
            break;
        }
        let next_size = size / 2;
        let mut next = Vec::with_capacity(layers * next_size * next_size * 4);
        let prev_layer_stride = size * size * 4;
        for layer in 0..layers {
            let src = &prev[layer * prev_layer_stride..(layer + 1) * prev_layer_stride];
            for y in 0..next_size {
                for x in 0..next_size {
                    let mut sum = [0u32; 4];
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let idx = ((y * 2 + dy) * size + (x * 2 + dx)) * 4;
                            for c in 0..4 {
                                sum[c] += u32::from(src[idx + c]);
                            }
                        }
                    }
                    next.extend_from_slice(&[
                        (sum[0] / 4) as u8,
                        (sum[1] / 4) as u8,
                        (sum[2] / 4) as u8,
                        (sum[3] / 4) as u8,
                    ]);
                }
            }
        }
        size = next_size;
        prev = next;
    }
    TextureArray {
        layers: layers as u32,
        mips: mips.into(),
    }
}

fn generate_section(origin_x: i32, origin_z: i32) -> SubChunk {
    let mut cells = [0u32; world::BLOCKS_PER_SUB_CHUNK];
    for (col_idx, column) in cells.as_chunks_mut::<SIDE>().0.iter_mut().enumerate() {
        let lx = (col_idx / SIDE) as i32;
        let lz = (col_idx % SIDE) as i32;
        let wx = (origin_x + lx) as f32;
        let wz = (origin_z + lz) as f32;
        let wave = (wx * 0.14).sin() * (wz * 0.12).cos() + 0.5 * ((wx + wz) * 0.23).sin();
        let top = (7.5 + 4.0 * wave).round().clamp(1.0, (SIDE - 1) as f32) as usize;
        for (y, cell) in column.iter_mut().enumerate().take(top) {
            *cell = if y + 1 == top {
                if top <= 5 { 3 } else { 1 }
            } else {
                2
            };
        }
    }
    SubChunk::from_runtime_ids(&cells)
}

/// Populates `renderer` with a `(2*radius + 1)^2` meshed procedural terrain grid.
pub fn populate_world(
    gl: &glow::Context,
    renderer: &mut WorldRenderer,
    assets: &RuntimeAssets,
    textures: &GpuTerrainTextures,
    radius: i32,
) -> Result<(usize, Duration)> {
    let started = Instant::now();
    let mut sections = BTreeMap::new();
    for cz in -radius..=radius {
        for cx in -radius..=radius {
            sections.insert(
                (cx, cz),
                generate_section(cx * SIDE as i32, cz * SIDE as i32),
            );
        }
    }
    let biome = PackedBiomeRecord::fallback();
    let tints = assets
        .biome_assets()
        .resolve_live(&[])
        .map_err(|e| anyhow::anyhow!("resolve offline biome tints: {e}"))?;
    let mut scratch = MeshScratch::default();
    let classifier = BlockClassifier::new(0);
    let mut quads = 0usize;

    for (&(cx, cz), center) in &sections {
        let origin = [cx * SIDE as i32, 0, cz * SIDE as i32];
        let mut neighbours = MeshNeighbourhood::new(center).with_block_origin(origin);
        for dz in -1i8..=1 {
            for dx in -1i8..=1 {
                if let Some(other) = sections.get(&(cx + i32::from(dx), cz + i32::from(dz))) {
                    neighbours.insert([dx, 0, dz], other);
                }
            }
        }
        let mesh = mesh_sub_chunk_in_neighbourhood_with_scratch(
            &classifier,
            assets,
            NetworkIdMode::Sequential,
            &neighbours,
            &FullBrightLightSampler,
            Default::default(),
            &mut scratch,
        );
        quads += mesh.quad_count();
        let key = SubChunkKey::new(0, cx, 0, cz);
        let expanded = expand_chunk_mesh(key, &mesh, assets, &textures.plan, &biome, &tints);
        renderer
            .upsert(gl, key, expanded, Vec3::ZERO)
            .map_err(anyhow::Error::msg)?;
    }
    Ok((quads, started.elapsed()))
}

/// Runs the interactive offline fly-around (or two verified frames in `--smoke` mode).
pub fn run_offline(
    window: &mut Window,
    gl: &glow::Context,
    pipeline: &TerrainPipeline,
    textures: &GpuTerrainTextures,
    renderer: &mut WorldRenderer,
    render_distance: u8,
    mode: RunMode,
) -> Result<()> {
    let mut input = InputHost::with_gamepads(window.gamepads());
    let mut events = Vec::new();
    let mut checked_frames = 0;
    let interactive = mode == RunMode::Interactive;
    let mut mouse_captured = interactive;
    let mut sweep = Sweep::default();
    if mouse_captured {
        window.set_relative_mouse(true);
    }

    let mut camera_pos = Vec3::new(0.0, 22.0, -24.0);
    let mut rotation = [28.0_f32, 0.0_f32]; // Look slightly down across the terrain center.
    let mut last_frame = Instant::now();
    let fog_end = f32::from(render_distance).max(3.0) * 16.0;
    let fog_range = [fog_end * 0.65, fog_end];

    loop {
        let now = Instant::now();
        let dt = now
            .duration_since(last_frame)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        last_frame = now;

        window.poll_events(&mut events);
        input.ingest(&events, mouse_captured);
        if interactive && input.toggle_capture_requested {
            mouse_captured = !mouse_captured;
            window.set_relative_mouse(mouse_captured);
        }
        let (snapshot, look_delta) = input.sample(dt);
        if input.quit_requested || InputHost::controller_quit_pressed(&snapshot) {
            if !interactive {
                bail!("offline check interrupted");
            }
            break;
        }
        if interactive {
            apply_look_delta(&mut rotation, look_delta);

            let dir = sim::view_direction(rotation[0], rotation[1]);
            let forward = Vec3::new(dir.x as f32, dir.y as f32, dir.z as f32).normalize_or_zero();
            let right = Vec3::new(-forward.z, 0.0, forward.x).normalize_or_zero();
            let speed = if snapshot.phases[semantic_input::Action::Sprint as usize].held {
                24.0
            } else {
                10.0
            };
            let vertical = f32::from(
                snapshot.phases[semantic_input::Action::Jump as usize].held as i8
                    - snapshot.phases[semantic_input::Action::Sneak as usize].held as i8,
            );
            camera_pos += (forward * snapshot.movement[1]
                + right * snapshot.movement[0]
                + Vec3::Y * vertical)
                * speed
                * dt;
        } else if checked_frames == 2 {
            rotation[1] = sweep.yaw();
        }

        let [w, h] = window.size;
        let aspect = w as f32 / h.max(1) as f32;
        let vp = camera_view_proj(rotation, 70_f32.to_radians(), aspect, fog_end + 32.0);
        pipeline.clear_frame(gl, window.size, CLEAR_SKY);
        let terrain = renderer.visible(
            WorldView {
                camera: camera_pos,
                view_proj: vp,
                fog_range,
                fog_color: CLEAR_SKY,
            },
            f32::INFINITY,
            None,
        );
        let spans = [OPAQUE_PASSES, TRANSLUCENT_PASSES]
            .map(|passes| terrain.draw(gl, pipeline, textures, passes).calls)
            .into_iter()
            .sum::<usize>();
        if !interactive && checked_frames < 2 {
            let pixel = pipeline
                .verify_center_pixel(gl, window.size)
                .map_err(anyhow::Error::msg)?;
            let sky = CLEAR_SKY.map(|c| (c * 255.0).round() as u8);
            let diff: i32 = pixel[..3]
                .iter()
                .zip(sky)
                .map(|(&p, s)| (i32::from(p) - i32::from(s)).abs())
                .sum();
            if diff < 12 {
                bail!("smoke check failed: center pixel {pixel:?} matched clear sky {sky:?}");
            }
            checked_frames += 1;
            window.swap();
            println!("offline smoke frame {checked_frames}: center={pixel:?}");
            if checked_frames == 2 {
                if mode == RunMode::Smoke {
                    return Ok(());
                }
                sweep.start(gl);
                continue;
            }
            // Swap can discard depth. Force a known near plane and the mask
            // left by the blend pass, so a missed clear reliably hides terrain.
            // SAFETY: this test runs on the render thread with the window current.
            unsafe {
                gl.depth_mask(true);
                gl.clear_depth_f32(0.0);
                gl.clear(glow::DEPTH_BUFFER_BIT);
                gl.clear_depth_f32(1.0);
                gl.depth_mask(false);
            }
            continue;
        }
        if interactive {
            window.swap();
        } else {
            let swap = Instant::now();
            window.swap();
            if sweep.record(gl, now, swap, spans)? {
                break;
            }
        }
    }
    Ok(())
}

/// A repeatable offline camera sweep. Timing includes presentation and event
/// handling. Only the two boundaries synchronize the CPU with the GPU.
#[derive(Default)]
struct Sweep {
    start: Option<Instant>,
    frame_times: Vec<Duration>,
    swap_times: Vec<Duration>,
    spans: usize,
}

impl Sweep {
    const FRAMES: usize = 150;

    fn start(&mut self, gl: &glow::Context) {
        self.frame_times.reserve_exact(Self::FRAMES);
        self.swap_times.reserve_exact(Self::FRAMES);
        // SAFETY: the render thread owns this current context.
        unsafe { gl.finish() };
        self.start = Some(Instant::now());
    }

    fn yaw(&self) -> f32 {
        let fraction = self.frame_times.len() as f32 / Self::FRAMES as f32;
        35.0 * (std::f32::consts::TAU * fraction).sin()
    }

    /// Return true once the final sample has been presented and reported.
    fn record(
        &mut self,
        gl: &glow::Context,
        frame: Instant,
        swap: Instant,
        spans: usize,
    ) -> Result<bool> {
        let end = Instant::now();
        self.frame_times.push(end - frame);
        self.swap_times.push(end - swap);
        self.spans += spans;
        if self.frame_times.len() < Self::FRAMES {
            return Ok(false);
        }
        // SAFETY: the render thread owns this current context.
        let error = unsafe {
            gl.finish();
            gl.get_error()
        };
        if error != glow::NO_ERROR {
            bail!("GLES error during benchmark: 0x{error:x}");
        }
        let elapsed = self
            .start
            .take()
            .ok_or_else(|| anyhow::anyhow!("sweep did not start"))?
            .elapsed();
        self.frame_times.sort_unstable();
        self.swap_times.sort_unstable();
        let ms = |times: &[Duration], p: usize| {
            times[(times.len() * p).div_ceil(100) - 1].as_secs_f64() * 1000.0
        };
        println!(
            "offline frames={} fps={:.2} frame_ms_p50={:.2} frame_ms_p95={:.2} swap_ms_p50={:.2} swap_ms_p95={:.2} spans={} {}",
            Self::FRAMES,
            Self::FRAMES as f64 / elapsed.as_secs_f64(),
            ms(&self.frame_times, 50),
            ms(&self.frame_times, 95),
            ms(&self.swap_times, 50),
            ms(&self.swap_times, 95),
            self.spans,
            crate::memory::summary(),
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_assets_builds_valid_mipmapped_overlay() {
        let assets = offline_assets().expect("offline overlay must validate");
        assert!(assets.texture_pages().len() >= 2);
        assert!(assets.materials().len() >= 4);
    }
}
