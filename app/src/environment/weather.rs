//! Client-side weather presentation: eased levels, lightning flash and the precipitation scene.

use bevy::{
    prelude::{DetectChangesMut, Local, Query, Res, ResMut, Time, Transform, With},
    time::Real,
};
use particle_routing::{LightningBolts, PrecipitationCadence};
use render_model::{
    PRECIPITATION_TICKS_PER_SECOND, PrecipitationMix, precipitation_forward_offset,
};
use render_scene::{
    AtmosphereFrame, LightningScene, PrecipitationMixResource, PrecipitationScene, RainSplashQueue,
    SkyKind,
};

use client_presentation::camera::FlyCamera;
use client_presentation::environment::weather::LightningFlashState;
use session_world::ClientWorld;

const MAX_QUEUED_SPLASHES: usize = 256;

const WEATHER_TEXTURES_FILENAME: &str = assets::carriers::WEATHER.output;
const WEATHER_TEXTURES_COMPILE_COMMAND: &str = "make weather-assets";

/// Loads the optional precipitation and End sky carrier next to the world carrier; an absent or
/// invalid carrier logs a notice and leaves the procedural fallbacks in place.
#[must_use]
pub(crate) fn load_optional_weather_textures(
    world_asset_path: &std::path::Path,
) -> render_scene::WeatherTextureAssets {
    let path = world_asset_path.with_file_name(WEATHER_TEXTURES_FILENAME);
    let decoded = std::fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            assets::weather_textures::decode_weather_textures(&bytes)
                .map_err(|error| error.to_string())
        });
    match decoded {
        Ok((textures, identity)) => {
            bevy::log::info!("loaded weather textures from {}", path.display());
            render_scene::WeatherTextureAssets::new(std::sync::Arc::new(textures), identity)
        }
        Err(error) => {
            bevy::log::warn!(
                "weather textures unavailable at {} ({error}); using procedural precipitation and End sky; build with {WEATHER_TEXTURES_COMPILE_COMMAND}",
                path.display()
            );
            render_scene::WeatherTextureAssets::default()
        }
    }
}

/// Ticks the vanilla precipitation layers, refreshes the occlusion grid and queues rain splashes.
///
/// Dry frames touch the scene and mix only when they still hold rain, so they are not
/// re-extracted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_precipitation_scene(
    frame: Res<AtmosphereFrame>,
    client_world: Res<ClientWorld>,
    camera: Query<&Transform, With<FlyCamera>>,
    time: Res<Time<Real>>,
    mut scene: ResMut<PrecipitationScene>,
    mut splashes: ResMut<RainSplashQueue>,
    mut mix: ResMut<PrecipitationMixResource>,
    mut cadence: Local<Option<PrecipitationCadence>>,
) {
    let level = frame.rain_level();
    let stream = client_world.stream();
    let camera = camera.single().ok();
    let (Some(stream), Some(camera), true) = (
        stream,
        camera,
        level > 0.0 && frame.sky_kind() == SkyKind::Overworld,
    ) else {
        if !scene.layers.is_empty() {
            scene.layers.clear();
        }
        mix.set_if_neq(PrecipitationMixResource(PrecipitationMix::default()));
        *cadence = None;
        return;
    };
    let cadence = cadence.get_or_insert_with(PrecipitationCadence::default);
    let ticks = time.elapsed_secs_f64() * PRECIPITATION_TICKS_PER_SECOND;
    if cadence.advance(stream, camera.translation.to_array(), level, ticks as u64) {
        mix.0 = cadence.mix();
        // Refreshed columns usually resample the same heights; only a changed grid is copied,
        // and the unchanged generation spares the render world an identical upload.
        if *scene.occlusion != *cadence.grid() {
            scene.occlusion = std::sync::Arc::new(cadence.grid().clone());
            scene.occlusion_generation = scene.occlusion_generation.wrapping_add(1);
        }
        if splashes.positions.len() > MAX_QUEUED_SPLASHES {
            splashes.positions.clear();
        }
        splashes.positions.extend_from_slice(cadence.splashes());
    }
    scene.forward_offset = precipitation_forward_offset(camera.forward().as_vec3().to_array());
    let PrecipitationScene {
        layers,
        forward_offset,
        ..
    } = &mut *scene;
    cadence.sim().frame(
        camera.translation.as_dvec3().to_array(),
        *forward_offset,
        ticks.fract() as f32,
        layers,
    );
}

/// Flashes the sky when a lightning-bolt actor first appears and draws live bolts.
///
/// The scene is marked changed only when it held or now holds bolt records, so frames
/// without lightning are not re-extracted.
pub(crate) fn update_lightning(
    client_world: Res<ClientWorld>,
    time: Res<Time<Real>>,
    mut flash: ResMut<LightningFlashState>,
    mut scene: ResMut<LightningScene>,
    mut bolts: Local<LightningBolts>,
) {
    let had_records = !scene.records.is_empty();
    let records = &mut scene.bypass_change_detection().records;
    if let Some(stream) = client_world.stream() {
        if bolts.show(stream, records) {
            flash.trigger(time.elapsed_secs_f64());
        }
    } else {
        records.clear();
        *bolts = LightningBolts::default();
    }
    if had_records || !scene.records.is_empty() {
        scene.set_changed();
    }
}
