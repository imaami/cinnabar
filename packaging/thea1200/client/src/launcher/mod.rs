//! Graphical GLES 3.0 Title Screen and World Picker for THEA1200 (keyboard, mouse, or gamepad).

mod draw;
mod state;
mod worlds;

use crate::audio::{SoundEffect, SoundMixer};
use crate::cli::LocalWorldOptions;
use crate::gles::sky::{SkyRenderer, sky_colors};
use crate::gles::terrain::TerrainPipeline;
use crate::gles::ui::Ui2dRenderer;
use crate::input::InputHost;
use crate::sdl::Window;
use crate::session::camera_view_proj;
use anyhow::Result;
use assets::RuntimeAtmosphereAssets;
use draw::draw_launcher;
use glam::Vec3;
use state::{LauncherState, StepAction};
use std::path::Path;
use std::time::Instant;
use worlds::default_worlds_root;

/// Outcome returned by the graphical Title Screen loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherChoice {
    Play(LocalWorldOptions),
    Quit,
}

/// Runs the full-screen graphical Title Screen and World Picker until the player launches or quits.
pub fn run_launcher(
    window: &mut Window,
    gl: &glow::Context,
    pipeline: &TerrainPipeline,
    assets_dir: Option<&Path>,
    server_override: Option<&Path>,
    initial_notice: Option<String>,
) -> Result<LauncherChoice> {
    let atmosphere = assets_dir
        .and_then(|dir| std::fs::read(dir.join(assets::carriers::ATMOSPHERE.output)).ok())
        .and_then(|bytes| RuntimeAtmosphereAssets::decode(&bytes).ok());
    let mut sky = SkyRenderer::new(gl, atmosphere.as_ref()).map_err(anyhow::Error::msg)?;
    let mut ui = Ui2dRenderer::new(gl).map_err(anyhow::Error::msg)?;
    let mut audio = SoundMixer::load(assets_dir);
    let mut input = InputHost::default();
    let mut events = Vec::new();
    let mut launcher = LauncherState::new(default_worlds_root(), initial_notice);

    window.set_relative_mouse(false);
    let started = Instant::now();
    let choice = loop {
        window.poll_events(&mut events);
        input.ingest_launcher(&events);
        if input.quit_requested {
            break LauncherChoice::Quit;
        }
        match launcher.handle_events(&input.menu_events, window.size) {
            StepAction::None => {}
            StepAction::ClickSound => audio.play(SoundEffect::UiClick, 0.8),
            StepAction::Launch(entry) => {
                audio.play(SoundEffect::UiClick, 0.9);
                let detail = format!("LOADING {}", entry.name.to_ascii_uppercase());
                pipeline.clear_frame(gl, window.size, [0.10, 0.14, 0.18]);
                ui.begin(gl, window.size);
                crate::hud::draw_loading_screen(
                    gl,
                    &mut ui,
                    window.size,
                    "STARTING WORLD...",
                    &detail,
                );
                ui.end(gl);
                window.swap();
                break LauncherChoice::Play(LocalWorldOptions {
                    world_dir: Some(entry.dir),
                    server: server_override.map(Path::to_path_buf),
                    game_mode: entry.mode,
                    flat: entry.flat,
                });
            }
            StepAction::Quit => break LauncherChoice::Quit,
        }

        let elapsed = started.elapsed().as_secs_f32();
        let [w, h] = window.size;
        let aspect = w as f32 / h.max(1) as f32;
        let time_ticks = 4800i64;
        let (_, horizon) = sky_colors(time_ticks, false);
        let yaw = (elapsed * 3.5).rem_euclid(360.0);
        let vp = camera_view_proj(-8.0, yaw, 70_f32.to_radians(), aspect, 256.0);

        pipeline.clear_frame(gl, window.size, horizon);
        sky.draw(
            gl,
            vp,
            Vec3::new(0.0, 96.0, 0.0),
            time_ticks,
            false,
            elapsed,
        );
        ui.begin(gl, window.size);
        draw_launcher(
            &launcher,
            gl,
            &mut ui,
            window.size,
            input.mouse_pos,
            input.mouse_pointer_visible,
        );
        ui.end(gl);
        audio.pump(window);
        window.swap();
    };

    ui.destroy(gl);
    sky.destroy(gl);
    Ok(choice)
}
