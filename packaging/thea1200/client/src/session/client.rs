//! Live Bedrock session loop: sky, terrain, entities, held block, HUD, menus, and SDL2 audio.

use crate::audio::SoundMixer;
use crate::cli::{LocalGameMode, LocalWorldOptions};
use crate::controls;
use crate::gles::WorldView;
use crate::gles::screens::ScreenPainter;
use crate::gles::sky::{Backdrop, Sky, SkyArtwork};
use crate::gles::terrain::TerrainPipeline;
use crate::gles::textures::GpuTerrainTextures;
use crate::gles::ui::Ui2dRenderer;
use crate::hud::{DebugOverlayInfo, HudAssets, draw_hud, draw_loading_screen, draw_wait};
use crate::input::{InputFocus, InputHost};
use crate::memory;
use crate::menu::{MenuCommand, MenuState, PauseView};
use crate::options::Options;
use crate::screens::{self, Devices, Screens};
use crate::sdl::Window;
use crate::session::artwork::{self, Artwork};
use crate::session::core_process::{CoreConnection, OwnedCore};
use crate::session::frame_log::FrameLog;
use crate::session::happenings::Happenings;
use crate::session::hearing::Hearing;
use crate::session::items::PlayerItems;
use crate::session::lighting::{EyeBrightness, WorldLight};
use crate::session::local_server::OwnedLocalServer;
use crate::session::objects::Objects;
use crate::session::out_of_memory;
use crate::session::painter::{Moment, Terrain, WorldPainter};
use crate::session::reach::Reach;
use crate::session::tick_input::TickInput;
use crate::session::world_state::{ActiveWorld, BootstrapParams};
use crate::session::{
    FIELD_OF_VIEW_DEGREES, apply_look_delta, backdrop, camera_from_world, camera_view_proj,
    item_facts,
};
use crate::skin;
use crate::world_renderer::{Drawn, WorldRenderer};
use crate::worlds::{WorldEntry, device_profile_file, open_world, save_world};
use anyhow::{Result, bail, ensure};
use assets::RuntimeAssets;
use client_session::{NetworkConfig, NetworkControlEvent, PreparedSession};
use glam::Vec3;
use launcher::menu::MenuAction;
use meshing::CameraMedium;
use protocol::{ClientRandomId, LoginSettings, PlayerInputMode};
use protocol_ids::Effect;
use simulation_clock::identity::SessionGeneration;
use sound_routing::{Listener, SoundRequest};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const MAX_MESH_JOBS_PER_POLL: usize = 16;

/// Configuration required to connect to a live Bedrock server or owned local world.
pub struct LiveSessionConfig {
    pub display_name: String,
    pub server_address: String,
    pub render_distance: u8,
    pub assets_dir: Option<PathBuf>,
    pub smoke: bool,
    pub local: Option<LocalWorld>,
}

/// A saved world and the server that runs it.
pub struct LocalWorld {
    server: OwnedLocalServer,
    saved: WorldEntry,
}

impl LocalWorld {
    /// Changes the world's settings and records them for the next time it opens.
    fn update(&mut self, change: impl FnOnce(&mut WorldEntry)) {
        change(&mut self.saved);
        if let Err(error) = save_world(&self.saved) {
            eprintln!("world settings not saved: {error:#}");
        }
    }
}

/// Stops or restarts the whole world, which only an owned server allows.
fn set_paused(local: Option<&mut LocalWorld>, world: Option<&mut ActiveWorld>, paused: bool) {
    let Some(local) = local else {
        return;
    };
    local.server.set_paused(paused);
    if let Some(active) = world {
        active.clock.set_paused(paused, Instant::now());
    }
}

/// Spawns an owned local world server + `bedrock-core` and runs one live session until quit.
#[allow(clippy::too_many_arguments)]
pub fn run_local_world(
    window: &mut Window,
    gl: &glow::Context,
    pipeline: &TerrainPipeline,
    textures: &GpuTerrainTextures,
    renderer: &mut WorldRenderer,
    runtime_assets: Arc<RuntimeAssets>,
    opts: &LocalWorldOptions,
    core_override: Option<&Path>,
    display_name: String,
    render_distance: u8,
    assets_dir: Option<PathBuf>,
    smoke: bool,
    audio: &mut SoundMixer,
) -> Result<()> {
    let saved = open_world(opts);
    let server = OwnedLocalServer::spawn(opts.server.as_deref(), &saved, render_distance)?;
    let address = server.address().to_owned();
    println!(
        "local world ready: dir={} addr={} mode={}",
        saved.dir.display(),
        address,
        saved.mode.as_flag()
    );
    let core = OwnedCore::spawn_for_address(core_override, &address, None, &device_profile_file())?;
    run_live(
        window,
        gl,
        pipeline,
        textures,
        renderer,
        runtime_assets,
        CoreConnection::Owned(core),
        LiveSessionConfig {
            display_name,
            server_address: address,
            render_distance,
            assets_dir,
            smoke,
            local: Some(LocalWorld { server, saved }),
        },
        audio,
    )
}

/// Runs a live Bedrock session against `core` until quit.
#[allow(clippy::too_many_arguments)]
pub fn run_live(
    window: &mut Window,
    gl: &glow::Context,
    pipeline: &TerrainPipeline,
    textures: &GpuTerrainTextures,
    renderer: &mut WorldRenderer,
    runtime_assets: Arc<RuntimeAssets>,
    mut core: CoreConnection,
    mut config: LiveSessionConfig,
    audio: &mut SoundMixer,
) -> Result<()> {
    let sky_artwork = SkyArtwork::load(config.assets_dir.as_deref());
    let mut ui_renderer = Ui2dRenderer::new(gl).map_err(anyhow::Error::msg)?;
    let mut screen_painter = ScreenPainter::new(gl).map_err(anyhow::Error::msg)?;
    let mut hud_assets = HudAssets::load(gl, &ui_renderer, config.assets_dir.as_deref());
    let player_skin = skin::load(config.assets_dir.as_deref());
    let assets_dir = config.assets_dir.as_deref();
    let item_facts = assets_dir.and_then(item_facts::load);
    let Artwork {
        block_entities,
        objects,
        particles,
        mut screens,
    } = artwork::load(
        config.assets_dir.as_deref(),
        hud_assets.pictures.clone().zip(hud_assets.icons.clone()),
        player_skin.shown.rgba8.as_slice().into(),
        item_facts.clone(),
    );
    let objects = Objects::new(hud_assets.icons.clone(), objects, player_skin.arm);
    let mut world_painter = WorldPainter::new(gl, &sky_artwork, block_entities, objects, particles)
        .map_err(anyhow::Error::msg)?;
    let language = config
        .assets_dir
        .as_deref()
        .and_then(screens::load_language);

    let local_world = config.local.is_some();
    let net_config = NetworkConfig {
        socket_dir: core.socket_dir().to_owned(),
        session_generation: SessionGeneration::new(1),
        display_name: config.display_name.clone(),
        client_random_id: ClientRandomId::new(i64::from(std::process::id()).max(1)).unwrap(),
        client_blob_cache: None,
        packet_capture: None,
        player_skin: player_skin.shown,
        login_settings: LoginSettings {
            // Unix local-server sockets have no host:port; use ":0" (matching vanilla LAN logins)
            // so gophertunnel's ClientData validation passes with zero DNS or loopback lookup.
            server_address: if config.server_address.starts_with("unix:") {
                String::from(":0")
            } else {
                config.server_address.clone()
            },
            memory_tier: protocol::login_memory_tier(memory::total_bytes()),
            view_distance_chunks: config.render_distance,
            device_view_distance_chunks: config.render_distance,
            resource_pack_cache_dir: core.pack_cache().map(Path::to_path_buf),
            ..Default::default()
        },
    };
    let mut network = client_session::spawn_network(
        net_config,
        |handoff, data, cancelled| {
            if cancelled() {
                return None;
            }
            let prep = pack_runtime::prepare_session_packs(handoff, data, 0);
            let count = match &prep.admission {
                resource_pack::PackAdmission::None => 0,
                resource_pack::PackAdmission::Validated(stack) => stack.packs().len(),
            };
            prep.prepare_application(
                |_| {
                    (!cancelled()).then_some(PreparedSession {
                        custom_blocks: prep.inputs.blocks.clone(),
                        packs_applied: prep.has_applied_packs(),
                        packs: count,
                    })
                },
                |_| {},
            )
            .map(|result| result.map_err(|e| format!("{e:?}")))
        },
        Default::default(),
        None,
    )?;

    let mut world: Option<ActiveWorld> = None;
    let mut input = InputHost::with_gamepads(window.gamepads());
    let mut presses = TickInput::default();
    let mut menu = MenuState::default();
    let mut options = Options::load();
    let mut events = Vec::new();
    let mut wants_mouse = !config.smoke;
    let mut mouse_captured = false;
    let mut on_screen = false;
    let started = Instant::now();
    let mut last_frame = started;
    let mut frame_log = FrameLog::new(started, memory::disk_reads());
    let mut show_debug = false;
    let mut shown_light = None;
    let mut eye_brightness = EyeBrightness::default();
    let mut smoothed_fps = 50.0f32;
    let mut reach = Reach::new(f32::from(config.render_distance).max(3.0) * 16.0);
    let scarce = memory::is_scarce();

    let mut result = (|| -> Result<()> {
        loop {
            let now = Instant::now();
            let dt = now
                .duration_since(last_frame)
                .as_secs_f32()
                .clamp(0.001, 0.1);
            last_frame = now;
            if let Some(line) = frame_log.next_frame(now, memory::disk_reads()) {
                println!("{line}: {}", memory::summary());
            }
            let spare = || scarce.then(memory::spare_bytes).flatten();
            if let Some(news) = reach.follow(now, spare) {
                println!("{news}: {}", memory::summary());
            }
            let view_blocks = reach.blocks();
            smoothed_fps = smoothed_fps * 0.9 + (1.0 / dt) * 0.1;

            let was_open = menu.is_open();
            let focus = input_focus(&menu, world.as_ref());
            let was_on_screen =
                std::mem::replace(&mut on_screen, matches!(focus, InputFocus::Screen { .. }));
            if was_on_screen && !on_screen {
                // Lists of items leave a lot behind.
                memory::release_unused();
            }
            if mouse_captured != (wants_mouse && focus == InputFocus::Game) {
                mouse_captured = !mouse_captured;
                window.set_relative_mouse(mouse_captured);
                if focus != InputFocus::Game && !was_open {
                    input.mouse_pos = window.center_mouse();
                }
            }
            window.poll_events(&mut events);
            input.ingest_live(&events, mouse_captured, focus);
            input.repeat_steps(dt);
            if input.toggle_debug_requested {
                show_debug = !show_debug;
            }
            let mut toggle_inventory = false;
            if input.toggle_pause_requested && !config.smoke {
                menu.toggle_pause();
                audio.click();
                set_paused(config.local.as_mut(), world.as_mut(), menu.is_open());
            } else if input.toggle_inventory_requested && !config.smoke {
                if menu.is_open() {
                    menu.toggle_pause();
                    set_paused(config.local.as_mut(), world.as_mut(), false);
                }
                toggle_inventory = true;
            } else if input.toggle_capture_requested && focus == InputFocus::Game {
                wants_mouse = !wants_mouse;
            }

            let saved = config.local.as_ref().map(|local| &local.saved);
            let view = PauseView {
                local_world,
                creative: world
                    .as_ref()
                    .is_some_and(|active| active.items.is_creative()),
                always_day: saved.is_some_and(|saved| saved.always_day),
                weather: saved.is_some_and(|saved| saved.weather),
                brightness: options.brightness,
            };
            let pointer = input.mouse_pointer_visible.then_some(input.mouse_pos);
            if let Some(cmd) = menu.update(&input.menu_events, pointer, window.size, view) {
                audio.click();
                match cmd {
                    MenuCommand::Resume => {
                        set_paused(config.local.as_mut(), world.as_mut(), false);
                    }
                    MenuCommand::OpenInventory => {
                        set_paused(config.local.as_mut(), world.as_mut(), false);
                        toggle_inventory = true;
                    }
                    MenuCommand::ToggleGameMode => {
                        let mode = if view.creative {
                            LocalGameMode::Survival
                        } else {
                            LocalGameMode::Creative
                        };
                        if let (Some(active), Some(local)) = (&mut world, &mut config.local) {
                            active.send_chat(&format!("/gamemode {}", mode.as_flag()), &network);
                            local.update(|saved| saved.mode = mode);
                        }
                    }
                    MenuCommand::SetAlwaysDay(always_day) => {
                        if let (Some(active), Some(local)) = (&mut world, &mut config.local) {
                            let command = if always_day { "set noon" } else { "cycle" };
                            active.send_chat(&format!("/time {command}"), &network);
                            local.update(|saved| saved.always_day = always_day);
                        }
                    }
                    MenuCommand::SetWeather(weather) => {
                        if let (Some(active), Some(local)) = (&mut world, &mut config.local) {
                            let command = if weather { "cycle" } else { "clear" };
                            active.send_chat(&format!("/weather {command}"), &network);
                            local.update(|saved| saved.weather = weather);
                        }
                    }
                    MenuCommand::SetTime(name) => {
                        if let (Some(active), Some(local)) = (&mut world, &mut config.local) {
                            // Setting the time also stops it.
                            active.send_chat(&format!("/time set {name}"), &network);
                            active.send_chat("/time cycle", &network);
                            local.update(|saved| saved.always_day = false);
                        }
                    }
                    MenuCommand::SetBrightness(brightness) => options.brightness = brightness,
                    MenuCommand::Quit => {
                        set_paused(config.local.as_mut(), world.as_mut(), false);
                        break;
                    }
                }
            }

            if was_open && !menu.is_open() {
                options.store();
            }

            if let Some(death) = world.as_mut().and_then(|active| active.death.as_mut())
                && let Some(screens) = screens.loaded()
                && !was_open
                && !menu.is_open()
                && let Some(chosen) =
                    death.drive(&input.menu_events, pointer, |at| screens.menu_button_at(at))
            {
                audio.click();
                if chosen == MenuAction::OpenDeathGameMenu {
                    menu.toggle_pause();
                    set_paused(config.local.as_mut(), world.as_mut(), true);
                }
            }

            let (actions, look_delta) = input.sample(dt);
            if input.quit_requested {
                ensure!(!config.smoke, "live smoke interrupted");
                break;
            }

            frame_log.did("for input", Instant::now());

            // 1. Drain control events (bootstrap, send confirmations, disconnects).
            loop {
                use tokio::sync::mpsc::error::TryRecvError;
                let control = match network.control_events_mut().try_recv() {
                    Ok(control) => control,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => bail!("network worker stopped"),
                };
                match control {
                    NetworkControlEvent::Bootstrap {
                        session_generation,
                        identity,
                        world: bootstrap,
                        player_rotation,
                        custom_blocks,
                        inventory,
                        item_registry,
                        player_game_mode,
                        world_default_game_mode,
                        player_game_mode_uses_world_default,
                        server_authoritative_block_breaking,
                        rewind_history_size,
                        base_game_version,
                        overworld_range,
                        offhand_parity,
                        environment,
                        death_rules,
                        ..
                    } => {
                        let mut active = ActiveWorld::from_bootstrap(
                            BootstrapParams {
                                session_generation,
                                identity,
                                world: bootstrap,
                                player_rotation,
                                custom_blocks,
                                inventory,
                                item_registry,
                                player_game_mode,
                                world_default_game_mode,
                                player_game_mode_uses_world_default,
                                server_authoritative_block_breaking,
                                rewind_history_size,
                                base_game_version,
                                overworld_range,
                                offhand_parity,
                                environment,
                                render_distance: config.render_distance,
                            },
                            Arc::clone(&runtime_assets),
                            config.assets_dir.as_deref(),
                            &network,
                        )?;
                        active.items.ui.apply_death_rules(death_rules);
                        if let Some(language) = &language {
                            active.items.ui.set_lang_catalog(Arc::clone(language));
                        }
                        if let Some(facts) = &item_facts {
                            item_facts::install(&mut active, facts);
                        }
                        world = Some(active);
                        ensure!(network.finish_loading(), "loading queue full");
                        network.flush_frame();
                    }
                    NetworkControlEvent::SubChunkRequestSent { receipt, sent_at } => {
                        if let Some(active) = &mut world {
                            active
                                .stream
                                .acknowledge_sub_chunk_request_sent(&receipt, sent_at);
                        }
                    }
                    NetworkControlEvent::PhysicsPacketSent { identity } => {
                        if let Some(active) = &mut world {
                            active.ticker.acknowledge_physics_send(identity);
                        }
                    }
                    NetworkControlEvent::PhysicsPacketCancelled {
                        identity,
                        definitely_unsent,
                    } => {
                        if let Some(active) = &mut world {
                            active
                                .ticker
                                .resolve_cancelled_physics_send(identity, definitely_unsent);
                        }
                    }
                    NetworkControlEvent::Failed { message, .. }
                    | NetworkControlEvent::ChatPacketSendFailed { message, .. } => {
                        bail!("session failed: {message}");
                    }
                    NetworkControlEvent::Transferred { target, .. } => {
                        bail!(
                            "server transferred session to {}:{} (transfers not yet wired)",
                            target.host,
                            target.port
                        );
                    }
                    NetworkControlEvent::Stopped { .. } => bail!("session ended"),
                    NetworkControlEvent::StartupInitializationSent
                    | NetworkControlEvent::ChatPacketSent { .. }
                    | NetworkControlEvent::BlobCacheTelemetry { .. } => {}
                }
            }

            // 2. Drain world ingress, poll meshes, advance 20 Hz gameplay & interaction ticks.
            let mut camera_pos = Vec3::ZERO;
            let mut rotation = [0.0_f32; 2];
            let mut underwater = false;
            let mut time_ticks = 6000i64;
            let mut partial_tick = 0.0f32;
            let mut happenings = Happenings::default();
            let mut backdrop = Backdrop::open(time_ticks, view_blocks);

            if let Some(active) = &mut world {
                active.items.ui.set_input_mode(actions.input_mode);
                if toggle_inventory {
                    active.toggle_inventory();
                }
                match focus {
                    InputFocus::Game => {
                        apply_look_delta(&mut active.rotation, look_delta);
                        active.handle_hotbar_input(&actions, input.scroll_steps, &network);
                    }
                    InputFocus::Screen { .. } if let Some(screens) = screens.loaded() => {
                        let devices = Devices {
                            input: &input.screen,
                            sticks: input.sticks(),
                            mouse: input.mouse_pos,
                            window: window.size,
                            now_millis: active.items.ui_millis(now),
                            seconds: dt,
                        };
                        let PlayerItems { player, ui, .. } = &mut active.items;
                        screens.drive(player, ui, &devices);
                    }
                    _ => {}
                }
                for (name, volume, pitch) in client_ui::sound_requests::take_sounds() {
                    audio.start(&SoundRequest::new(name).scaled(volume, pitch));
                }
                active.interactions.advance_visuals(dt);
                active.stream.advance_block_cracks(dt);
                active.items.prune_transient(now);
                active.drain_ingress(&mut network)?;

                let _ = active
                    .stream
                    .poll(active.curr_eye.to_array(), MAX_MESH_JOBS_PER_POLL);
                if let Some(fatal) = active.stream.take_fatal_error() {
                    bail!("world stream fatal error: {fatal}");
                }
                while let Some(cd) = active.stream.pop_item_cooldown(u64::MAX) {
                    active.interactions.start_cooldown(
                        active.stream.authority(),
                        cd,
                        active.ticker.completed_tick(),
                    );
                }
                for control in active.stream.take_committed_controls() {
                    if active.apply_control(control, &network) {
                        renderer.clear(gl);
                        audio.leave_world();
                        active.hearing = Hearing::default();
                    }
                }
                for ui_event in active.stream.take_committed_ui() {
                    active.items.commit_ui_event(ui_event, now);
                }
                active.follow_sign(&network);
                active.follow_sleep(&network);
                if active.items.screen_open() && screens.is_missing() {
                    let file = assets::carriers::UI.output;
                    let reason = format!("THIS SCREEN NEEDS assets/{file}");
                    active.items.refuse_screen(reason, now);
                }
                if let Some(death) = &mut active.death
                    && screens.is_missing()
                {
                    death.respawn();
                }
                let _ = active.stream.take_committed_camera();
                let _ = active.stream.take_actor_clip_effects();
                let _ = active.stream.take_equipment_notices();
                let _ = active.stream.take_local_server_swings();
                let _ = active.stream.take_disabled_mods();
                while active.stream.pop_primitive_shapes().is_some() {}

                active.flush_sub_chunk_requests(&network)?;
                active.upload_pending_meshes(gl, renderer, textures)?;

                let occupied =
                    menu.is_open() || active.death.is_some() || active.items.screen_open();
                if occupied {
                    presses = TickInput::default();
                } else {
                    presses.add(&actions, input.drop_item_requested);
                }
                for _ in 0..active.clock.take_due(Instant::now()) {
                    let (actions, drop_item) = presses.take(&actions);
                    active.step_tick(&actions, drop_item, occupied, &network)?;
                }
                network.flush_frame();

                let render_now = Instant::now();
                partial_tick = active.clock.partial(render_now);
                let storm = active.weather.storm(partial_tick);
                let night_vision = active.items.has_effect(Effect::NightVision);
                let light = WorldLight::new(
                    active.stream.current_dimension(),
                    active.world_time_ticks,
                    options.brightness,
                    night_vision,
                )
                .under(&storm);
                if shown_light != Some(light) {
                    textures.update_lightmap(gl, light.lightmap());
                    shown_light = Some(light);
                }

                let standing = (active.interpolated_eye(render_now), active.rotation);
                (camera_pos, rotation) = active.view_from_bed().unwrap_or(standing);
                time_ticks = active.world_time_ticks;
                let levels = active.stream.light_level_at(camera_pos.to_array());
                let brightness = eye_brightness.follow(light.brightness_at(levels), dt);
                let place = active.place(camera_pos, brightness, storm);
                backdrop = backdrop::behind(&place, sky_artwork.atmosphere.as_ref(), view_blocks);
                underwater = place.medium == CameraMedium::Water;
                audio.listener = Listener {
                    position: camera_pos.to_array(),
                    right: camera_from_world(rotation).row(0).to_array(),
                };
                happenings = active.take_happenings();
                let tables = audio.tables();
                for order in active.hear(&happenings, &tables, || audio.roll()) {
                    audio.follow(&order);
                }

                let input_mode = match actions.input_mode {
                    semantic_input::InputMode::GamePad => PlayerInputMode::GamePad,
                    semantic_input::InputMode::Touch => PlayerInputMode::Touch,
                    semantic_input::InputMode::KeyboardMouse => PlayerInputMode::Mouse,
                };
                active.interactions.refresh_target(
                    active.stream.authority(),
                    &active.physics_tables,
                    &active.items,
                    &active.physics,
                    active.rotation,
                    input_mode,
                );
            }

            frame_log.did("for the world", Instant::now());

            // 3. Render current frame: Sky -> Terrain -> Entities/Outline -> Hand -> HUD/Menu.
            let [w, h] = window.size;
            let aspect = w as f32 / h.max(1) as f32;
            let far = match backdrop.sky {
                // The sky looks like whatever this leaves out.
                Sky::Fog => backdrop.fog_range[1],
                Sky::Open | Sky::End => view_blocks + 48.0,
            };
            let vp = camera_view_proj(rotation, FIELD_OF_VIEW_DEGREES.to_radians(), aspect, far);
            pipeline.clear_frame(gl, window.size, backdrop.horizon);

            let mut drawn = Drawn::default();
            if let Some(active) = &mut world {
                let terrain = Terrain {
                    renderer,
                    pipeline,
                    textures,
                    assets: &runtime_assets,
                };
                let moment = Moment {
                    view: WorldView {
                        camera: camera_pos,
                        view_proj: vp,
                        fog_range: backdrop.fog_range,
                        fog_color: backdrop.horizon,
                    },
                    cut: reach.cut(),
                    rotation,
                    backdrop,
                    aspect,
                    partial_tick,
                    seconds: started.elapsed().as_secs_f32(),
                    frame_seconds: dt,
                    happenings: &happenings,
                };
                let font = screens.loaded().map(|screens| Arc::clone(screens.font()));
                drawn = world_painter.draw(gl, active, terrain, font.as_deref(), &moment);
                frame_log.drew(drawn.quads);
                frame_log.did("to draw the world", Instant::now());

                ui_renderer.begin(gl, window.size);
                if drawn.calls == 0 && renderer.resident_sub_chunks() == 0 {
                    if let Some(screens) = screens.loaded() {
                        // Behind the loading screen the closed inventory gets ready, or its
                        // first opening would pause the game. An opening reports any error.
                        let size = window.size;
                        let _ = draw_screen(gl, screens, &mut screen_painter, active, size, now);
                    }
                    draw_loading_screen(
                        gl,
                        &mut ui_renderer,
                        window.size,
                        "BUILDING TERRAIN...",
                        "GENERATING LOCAL WORLD CHUNKS",
                    );
                } else if (active.death.is_some()
                    || active.items.screen_open()
                    || screens.loaded().is_some_and(|screens| {
                        screens.darkened_by_sleep(active.items.ui_millis(now))
                    }))
                    && !menu.is_open()
                    && let Some(screens) = screens.loaded()
                {
                    let size = window.size;
                    match draw_screen(gl, screens, &mut screen_painter, active, size, now) {
                        Ok(()) => {
                            let items = &active.items;
                            let at = match active.death {
                                Some(_) => pointer,
                                None => items
                                    .screen_open()
                                    .then(|| screens.pointer(&items.ui, size, input.mouse_pos)),
                            };
                            if let Some(at) = at {
                                ui_renderer.cursor(gl, at);
                            }
                        }
                        Err(error) => {
                            eprintln!("a screen closes because it cannot be drawn: {error:#}");
                            let reason = String::from("THIS SCREEN CANNOT BE SHOWN");
                            active.items.refuse_screen(reason, now);
                            if let Some(death) = &mut active.death {
                                death.respawn();
                            }
                        }
                    }
                } else {
                    let mode_label = if active.items.is_creative() {
                        "CREATIVE"
                    } else {
                        "SURVIVAL"
                    };
                    let dbg = show_debug.then_some(DebugOverlayInfo {
                        fps: smoothed_fps,
                        position: camera_pos,
                        chunks: renderer.resident_sub_chunks(),
                        vbo_kib: renderer.total_vbo_bytes() / 1024,
                        mode_label,
                        time_ticks,
                        target_block: active.interactions.target().map(|target| target.block),
                    });
                    let pad = input.gamepad_in_use();
                    if active.death.is_none() {
                        draw_hud(
                            gl,
                            &mut ui_renderer,
                            &hud_assets,
                            &active.items,
                            window.size,
                            (!menu.is_open()).then(|| controls::hint(pad)),
                            underwater,
                            dbg.as_ref(),
                        );
                    }
                    let opened = active.death.is_some() || active.items.screen_open();
                    if opened && !menu.is_open() && !screens.is_missing() {
                        draw_wait(gl, &mut ui_renderer, window.size);
                    }
                    menu.draw(gl, &mut ui_renderer, window.size, view);
                    if menu.is_open() {
                        controls::draw_guide(gl, &mut ui_renderer, window.size, pad);
                    }
                    if menu.is_open() && input.mouse_pointer_visible {
                        ui_renderer.cursor(gl, input.mouse_pos);
                    }
                }
                ui_renderer.end(gl);
            } else {
                ui_renderer.begin(gl, window.size);
                draw_loading_screen(
                    gl,
                    &mut ui_renderer,
                    window.size,
                    "STARTING WORLD...",
                    if local_world {
                        "CONNECTING TO LOCAL MINECRAFT WORLD"
                    } else {
                        "CONNECTING TO BEDROCK SERVER"
                    },
                );
                ui_renderer.end(gl);
            }

            frame_log.did("to draw screens", Instant::now());
            audio.pump(window, now);

            if config.smoke && drawn.calls > 0 {
                let pixel = pipeline
                    .verify_center_pixel(gl, window.size)
                    .map_err(anyhow::Error::msg)?;
                let (hotbar_items, creative_items) = world
                    .as_ref()
                    .map(|active| {
                        let hb = active
                            .items
                            .hotbar_views()
                            .iter()
                            .filter(|s| s.is_some())
                            .count();
                        let ledger = active.items.player.inventory.ledger();
                        (
                            hb,
                            ledger.creative_catalog().map_or(0, |list| list.items.len()),
                        )
                    })
                    .unwrap_or((0, 0));
                window.swap();
                println!(
                    "live smoke: spans={} hotbar_items={hotbar_items} creative_catalog={creative_items} center={pixel:?}",
                    drawn.calls
                );
                break;
            }
            frame_log.did("for sound", Instant::now());
            window.swap();
            frame_log.did("in the graphics driver", Instant::now());
        }
        Ok(())
    })();

    // The server still runs, so this tells how much memory a world leaves.
    println!("the world closes: {}", memory::summary());
    network.shutdown();
    options.store();
    if let Some(mut local) = config.local.take() {
        pipeline.clear_frame(gl, window.size, [0.10, 0.14, 0.18]);
        ui_renderer.begin(gl, window.size);
        draw_loading_screen(
            gl,
            &mut ui_renderer,
            window.size,
            "SAVING WORLD...",
            "PLEASE DO NOT SWITCH OFF YET",
        );
        ui_renderer.end(gl);
        window.swap();
        // Stopping the server writes the world, for which it needs memory.
        drop(world);
        renderer.clear(gl);
        memory::release_unused();
        result = result
            .map_err(|error| out_of_memory::explain(error, core.was_killed(), &mut local.server));
        drop(local);
    }
    hud_assets.destroy(gl);
    screen_painter.destroy(gl);
    ui_renderer.destroy(gl);
    world_painter.destroy(gl);
    result
}

/// Lays out and draws the open screen or that of a dead player. With neither it prepares the
/// inventory.
fn draw_screen(
    gl: &glow::Context,
    screens: &mut Screens,
    painter: &mut ScreenPainter,
    active: &mut ActiveWorld,
    size: [i32; 2],
    now: Instant,
) -> Result<()> {
    let now_millis = active.items.ui_millis(now);
    let inventory = active.stream.authority().inventory_ui();
    let PlayerItems { player, ui, .. } = &mut active.items;
    screens.show_menu(active.death.map(|death| death.view()));
    let frame = screens.frame(player, ui, Some(inventory), now_millis, size)?;
    let seconds = now_millis as f32 / 1_000.0;
    painter
        .draw(gl, &frame, screens.glint(), seconds)
        .map_err(anyhow::Error::msg)
}

/// What the devices drive this frame.
fn input_focus(menu: &MenuState, world: Option<&ActiveWorld>) -> InputFocus {
    match world {
        _ if menu.is_open() => InputFocus::Menu,
        Some(active) if active.death.is_some() => InputFocus::Menu,
        Some(active) if active.items.screen_open() => InputFocus::Screen {
            typing: active.items.typing(),
        },
        _ => InputFocus::Game,
    }
}
