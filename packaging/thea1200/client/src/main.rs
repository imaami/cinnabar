//! Bevy-free, wgpu-free OpenGL ES 3.0 Bedrock client for THEA1200 (ARM32 Mali-T720, 471 MiB RAM).
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "CLI entry prints help, GPU/RAM diagnostics and fatal startup errors on the console"
)]

mod cli;
mod gles;
mod input;
mod mesh_expand;
mod offline;
mod sdl;
mod session;
mod world_renderer;

use anyhow::{Context, Result};
use assets::RuntimeAssets;
use cli::{ClientArgs, ParseOutcome, RunMode, RunTarget};
use gles::terrain::TerrainPipeline;
use gles::textures::GpuTerrainTextures;
use render_model::LightmapInputs;
use session::client::{LiveSessionConfig, run_live};
use session::core_process::{CoreConnection, OwnedCore};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use world_renderer::{DESKTOP_VBO_BUDGET_BYTES, LOW_MEMORY_VBO_BUDGET_BYTES, WorldRenderer};

const LOW_MEMORY_HOST_BYTES: u64 = 1_536 * 1024 * 1024;

fn main() -> ExitCode {
    match ClientArgs::parse_env() {
        Ok(ParseOutcome::Help) => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Ok(ParseOutcome::Run(args)) => match run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("cinnabar-thea1200 failed: {error:#}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}\n\n{}", cli::HELP);
            ExitCode::from(2)
        }
    }
}

fn run(args: ClientArgs) -> Result<()> {
    println!(
        "cinnabar-thea1200 | arch={} | render_distance={} | {}",
        std::env::consts::ARCH,
        args.render_distance,
        gles::memory_summary()
    );

    let (runtime_assets, assets_dir) = load_world_assets(&args)?;
    let mut window = sdl::Window::open("Cinnabar | THEA1200", args.size)
        .map_err(|e| anyhow::anyhow!("SDL2 window init failed: {e}"))?;
    let gl = window.gl();
    let gpu = gles::probe_gpu(&gl).map_err(|e| anyhow::anyhow!("GLES probe failed: {e}"))?;
    println!(
        "video={} drawable={}x{} swap_interval={} vendor={} renderer={} version={}",
        window.driver,
        window.size[0],
        window.size[1],
        window.swap_interval,
        gpu.vendor,
        gpu.renderer,
        gpu.version
    );
    println!(
        "limits: max_tex={} max_array_layers={} tex_units={} vs_ssbo={} fs_ssbo={} base_vertex={} texture_view={}",
        gpu.max_texture_size,
        gpu.max_array_layers,
        gpu.max_texture_units,
        gpu.vertex_storage_blocks,
        gpu.fragment_storage_blocks,
        gpu.has_base_vertex,
        gpu.has_texture_view
    );
    if gpu.is_software {
        println!("WARNING: CPU software OpenGL ES renderer detected.");
    }

    let pipeline = TerrainPipeline::new(&gl).map_err(anyhow::Error::msg)?;
    let textures = GpuTerrainTextures::upload(
        &gl,
        &runtime_assets,
        gpu.max_array_layers,
        LightmapInputs::default(),
    )
    .map_err(anyhow::Error::msg)?;
    println!(
        "textures: shards={} uploaded_kib={}",
        textures.plan.shards().len(),
        textures.uploaded_bytes / 1024
    );

    let total_ram = gles::total_memory_bytes();
    let vbo_budget = if total_ram > 0 && total_ram < LOW_MEMORY_HOST_BYTES {
        LOW_MEMORY_VBO_BUDGET_BYTES
    } else {
        DESKTOP_VBO_BUDGET_BYTES
    };
    let mut renderer = WorldRenderer::new(vbo_budget);

    let outcome = match args.target {
        RunTarget::Offline => {
            let radius = i32::from(args.render_distance.min(5));
            let (quads, elapsed) =
                offline::populate_world(&gl, &mut renderer, &runtime_assets, &textures, radius)?;
            println!(
                "offline world ready: radius={} sub_chunks={} quads={} vbo_bytes={} build_upload_ms={:.1} {}",
                radius,
                renderer.resident_sub_chunks(),
                quads,
                renderer.total_vbo_bytes(),
                elapsed.as_secs_f64() * 1000.0,
                gles::memory_summary()
            );
            offline::run_offline(
                &mut window,
                &gl,
                &pipeline,
                &textures,
                &mut renderer,
                radius as u8,
                args.mode,
            )
        }
        RunTarget::Address(address) => {
            let core = OwnedCore::spawn_for_address(
                args.core.as_deref(),
                &address,
                args.auth_cache.as_deref(),
            )?;
            run_live(
                &mut window,
                &gl,
                &pipeline,
                &textures,
                &mut renderer,
                runtime_assets,
                CoreConnection::Owned(core),
                LiveSessionConfig {
                    display_name: args.display_name,
                    server_address: address,
                    render_distance: args.render_distance,
                    assets_dir,
                    smoke: args.mode == RunMode::Smoke,
                },
            )
        }
        RunTarget::SocketDir(dir) => run_live(
            &mut window,
            &gl,
            &pipeline,
            &textures,
            &mut renderer,
            runtime_assets,
            CoreConnection::External(dir),
            LiveSessionConfig {
                display_name: args.display_name,
                server_address: String::new(),
                render_distance: args.render_distance,
                assets_dir,
                smoke: args.mode == RunMode::Smoke,
            },
        ),
    };

    renderer.clear(&gl);
    textures.destroy(&gl);
    pipeline.destroy(&gl);
    outcome
}

/// Loads compiled world assets if explicitly supplied or present on disk; falls back to an
/// original procedural palette in `--offline` mode or diagnostic assets when carriers are absent.
fn load_world_assets(args: &ClientArgs) -> Result<(Arc<RuntimeAssets>, Option<PathBuf>)> {
    if let Some(path) = &args.assets {
        let loaded = load_verified_world_carrier(path)?;
        return Ok((loaded, path.parent().map(Path::to_path_buf)));
    }
    if args.target == RunTarget::Offline {
        return Ok((Arc::new(offline::offline_assets()?), None));
    }
    let default_path = find_default_world_carrier();
    if let Some(path) = default_path {
        let loaded = load_verified_world_carrier(&path)?;
        return Ok((loaded, path.parent().map(Path::to_path_buf)));
    }
    println!(
        "notice: compiled world carrier `{}` not found; using diagnostic textures (run `make assets` to build carriers)",
        assets::carriers::WORLD.output
    );
    Ok((Arc::new(RuntimeAssets::registry_only()), None))
}

fn find_default_world_carrier() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os(assets::carriers::startup::ASSET_PATH_ENVIRONMENT) {
        let candidate = PathBuf::from(env_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for rel in [
            Path::new("assets").join(assets::carriers::WORLD.output),
            PathBuf::from(assets::carriers::WORLD.output),
        ] {
            let candidate = parent.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let checkout =
        PathBuf::from(assets::carriers::COMPILED_DIR).join(assets::carriers::WORLD.output);
    checkout.is_file().then_some(checkout)
}

fn load_verified_world_carrier(path: &Path) -> Result<Arc<RuntimeAssets>> {
    let bytes = std::fs::read(path).with_context(|| {
        format!(
            "read world carrier {} (run `make assets` to rebuild)",
            path.display()
        )
    })?;
    let runtime = RuntimeAssets::decode(&bytes).with_context(|| {
        format!(
            "decode world carrier {} (run `make assets` to rebuild)",
            path.display()
        )
    })?;
    let expected = assets::pinned_world_provenance();
    if runtime.provenance().block_registry_sha256 != expected.block_registry_sha256 {
        anyhow::bail!(
            "world carrier {} does not match pinned block registry; run `make assets` to rebuild",
            path.display()
        );
    }
    Ok(Arc::new(runtime))
}
