//! Bevy-free, wgpu-free OpenGL ES 3.0 Bedrock client for THEA1200 (ARM32 Mali-T720, 471 MiB RAM).
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "CLI entry prints help, GPU/RAM diagnostics and fatal startup errors on the console"
)]

mod audio;
mod cli;
mod console;
mod gles;
mod hud;
mod input;
mod launcher;
mod loader;
mod menu;
mod mesh_expand;
mod model;
mod offline;
mod options;
#[cfg(test)]
mod packaging_tests;
mod screens;
mod sdl;
mod session;
mod skin;
mod world_renderer;
mod worlds;

use anyhow::{Context, Result};
use assets::RuntimeAssets;
use audio::SoundMixer;
use cli::{ClientArgs, ParseOutcome, RunMode, RunTarget};
use gles::terrain::TerrainPipeline;
use gles::textures::GpuTerrainTextures;
use launcher::LauncherChoice;
use render_model::LightmapInputs;
use session::client::{LiveSessionConfig, run_live, run_local_world};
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
    let _console_guard = console::ConsoleGuard::acquire(&window.driver);
    let gl = window.gl();
    let gpu = gles::probe_gpu(&gl).map_err(|e| anyhow::anyhow!("GLES probe failed: {e}"))?;
    println!(
        "video={} drawable={}x{} swap_interval={} audio={} vendor={} renderer={} version={}",
        window.driver,
        window.size[0],
        window.size[1],
        window.swap_interval,
        window.has_audio(),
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
    let mut audio = SoundMixer::load(assets_dir.as_deref());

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
        RunTarget::Launcher { server: server_bin } => {
            let mut launcher_notice: Option<String> = None;
            loop {
                match launcher::run_launcher(
                    &mut window,
                    &gl,
                    &pipeline,
                    assets_dir.as_deref(),
                    server_bin.as_deref(),
                    launcher_notice.take(),
                    &mut audio,
                )? {
                    LauncherChoice::Quit => break Ok(()),
                    LauncherChoice::Play(opts) => {
                        if let Err(err) = run_local_world(
                            &mut window,
                            &gl,
                            &pipeline,
                            &textures,
                            &mut renderer,
                            Arc::clone(&runtime_assets),
                            &opts,
                            args.core.as_deref(),
                            args.display_name.clone(),
                            args.render_distance,
                            assets_dir.clone(),
                            false,
                            &mut audio,
                        ) {
                            eprintln!("session ended with error: {err:#}");
                            launcher_notice = Some(format!("WORLD FAILED: {err:#}"));
                        }
                        renderer.clear(&gl);
                        audio.leave_world();
                    }
                }
            }
        }
        RunTarget::LocalWorld(ref opts) => run_local_world(
            &mut window,
            &gl,
            &pipeline,
            &textures,
            &mut renderer,
            runtime_assets,
            opts,
            args.core.as_deref(),
            args.display_name,
            args.render_distance,
            assets_dir,
            args.mode == RunMode::Smoke,
            &mut audio,
        ),
        RunTarget::Address(address) => {
            let core = OwnedCore::spawn_for_address(
                args.core.as_deref(),
                &address,
                args.auth_cache.as_deref(),
                &worlds::device_profile_file(),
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
                    local: None,
                },
                &mut audio,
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
                server_address: String::from("127.0.0.1:19132"),
                render_distance: args.render_distance,
                assets_dir,
                smoke: args.mode == RunMode::Smoke,
                local: None,
            },
            &mut audio,
        ),
    };

    renderer.clear(&gl);
    textures.destroy(&gl);
    pipeline.destroy(&gl);
    outcome
}

/// Loads compiled world assets (`vanilla-v2259.mcbea`) when present, or diagnostic assets otherwise.
fn load_world_assets(args: &ClientArgs) -> Result<(Arc<RuntimeAssets>, Option<PathBuf>)> {
    if let Some(path) = &args.assets {
        let assets = decode_world_carrier(path)?;
        return Ok((Arc::new(assets), path.parent().map(Path::to_path_buf)));
    }
    if args.target == RunTarget::Offline {
        return Ok((Arc::new(offline::offline_assets()?), None));
    }

    let filename = assets::carriers::WORLD.output;
    let mut dir_candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dir_candidates.push(parent.join("assets"));
        dir_candidates.push(parent.to_path_buf());
    }
    dir_candidates.push(PathBuf::from(assets::carriers::COMPILED_DIR));
    dir_candidates.push(PathBuf::from("assets"));

    for dir in &dir_candidates {
        let carrier = dir.join(filename);
        if carrier.is_file() {
            println!("loading compiled world assets from {}", carrier.display());
            let assets = decode_world_carrier(&carrier)?;
            return Ok((Arc::new(assets), Some(dir.clone())));
        }
    }
    let fallback_dir = dir_candidates.into_iter().find(|d| d.is_dir());
    println!(
        "note: `{filename}` not found; using diagnostic textures (run `make assets` on a PC and copy compiled carriers into `assets/` for full Minecraft artwork)"
    );
    Ok((Arc::new(RuntimeAssets::diagnostic()), fallback_dir))
}

fn decode_world_carrier(path: &Path) -> Result<RuntimeAssets> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("read world assets carrier {}", path.display()))?;
    RuntimeAssets::decode(&bytes)
        .map_err(|e| anyhow::anyhow!("decode world assets {}: {e}", path.display()))
}
