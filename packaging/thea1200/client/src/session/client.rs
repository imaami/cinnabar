//! Live Bedrock session loop: sky, terrain, entities, held block, HUD, menus, and SDL2 audio.

use crate::audio::{SoundEffect, SoundMixer};
use crate::cli::{LocalGameMode, LocalWorldOptions};
use crate::gles::entities::EntityRenderer;
use crate::gles::screens::ScreenPainter;
use crate::gles::sky::{SkyRenderer, sky_colors};
use crate::gles::terrain::TerrainPipeline;
use crate::gles::textures::GpuTerrainTextures;
use crate::gles::ui::Ui2dRenderer;
use crate::hud::{DebugOverlayInfo, HudAssets, draw_hud, draw_loading_screen};
use crate::input::{InputFocus, InputHost};
use crate::menu::{MenuCommand, MenuState, PauseView};
use crate::options::Options;
use crate::screens::{self, Devices, ScreenLoader, Screens};
use crate::sdl::Window;
use crate::session::core_process::{CoreConnection, OwnedCore};
use crate::session::items::PlayerItems;
use crate::session::lighting::world_lightmap;
use crate::session::local_server::OwnedLocalServer;
use crate::session::tick_input::TickInput;
use crate::session::world_state::{ActiveWorld, BootstrapParams};
use crate::session::{apply_look_delta, camera_view_proj};
use crate::skin;
use crate::world_renderer::WorldRenderer;
use crate::worlds::{WorldEntry, device_profile_file, open_world, save_world};
use anyhow::{Result, bail, ensure};
use assets::{RuntimeAssets, RuntimeAtmosphereAssets};
use client_session::{NetworkConfig, NetworkControlEvent, PreparedSession};
use glam::Vec3;
use protocol::{ClientRandomId, LoginSettings, PlayerInputMode};
use simulation_clock::identity::SessionGeneration;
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
    core: CoreConnection,
    mut config: LiveSessionConfig,
) -> Result<()> {
    let atmosphere = load_atmosphere(config.assets_dir.as_deref());
    let mut sky_renderer = SkyRenderer::new(gl, atmosphere.as_ref()).map_err(anyhow::Error::msg)?;
    let mut entity_renderer = EntityRenderer::new(gl).map_err(anyhow::Error::msg)?;
    let mut ui_renderer = Ui2dRenderer::new(gl).map_err(anyhow::Error::msg)?;
    let mut screen_painter = ScreenPainter::new(gl).map_err(anyhow::Error::msg)?;
    let mut hud_assets = HudAssets::load(gl, &ui_renderer, config.assets_dir.as_deref());
    let mut audio = SoundMixer::load(config.assets_dir.as_deref());
    let player_skin = skin::load(config.assets_dir.as_deref());
    let mut screens = load_screens(
        config.assets_dir.as_deref(),
        &hud_assets,
        player_skin.rgba8.as_slice().into(),
    );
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
        player_skin,
        login_settings: LoginSettings {
            // Unix local-server sockets have no host:port; use ":0" (matching vanilla LAN logins)
            // so gophertunnel's ClientData validation passes with zero DNS or loopback lookup.
            server_address: if config.server_address.starts_with("unix:") {
                String::from(":0")
            } else {
                config.server_address.clone()
            },
            memory_tier: protocol::login_memory_tier(crate::gles::total_memory_bytes()),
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
    let mut input = InputHost::default();
    let mut presses = TickInput::default();
    let mut menu = MenuState::default();
    let mut options = Options::load();
    let mut events = Vec::new();
    let mut wants_mouse = !config.smoke;
    let mut mouse_captured = false;
    let started = Instant::now();
    let mut last_frame = started;
    let mut show_debug = false;
    let mut was_underwater = false;
    let mut smoothed_fps = 50.0f32;
    let fog_end = f32::from(config.render_distance).max(3.0) * 16.0;

    let result = (|| -> Result<()> {
        loop {
            let now = Instant::now();
            let dt = now
                .duration_since(last_frame)
                .as_secs_f32()
                .clamp(0.001, 0.1);
            last_frame = now;
            smoothed_fps = smoothed_fps * 0.9 + (1.0 / dt) * 0.1;

            let was_open = menu.is_open();
            let focus = input_focus(&menu, world.as_ref());
            if mouse_captured != (wants_mouse && focus == InputFocus::Game) {
                mouse_captured = !mouse_captured;
                window.set_relative_mouse(mouse_captured);
                if let InputFocus::Screen { .. } = focus {
                    input.mouse_pos = window.center_mouse();
                }
            }
            window.poll_events(&mut events);
            input.ingest_live(&events, mouse_captured, focus);
            if input.toggle_debug_requested {
                show_debug = !show_debug;
            }
            let mut toggle_inventory = false;
            if input.toggle_pause_requested && !config.smoke {
                menu.toggle_pause();
                audio.play(SoundEffect::UiClick, 0.8);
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

            let view = PauseView {
                local_world,
                creative: world
                    .as_ref()
                    .is_some_and(|active| active.items.is_creative()),
                always_day: config
                    .local
                    .as_ref()
                    .is_some_and(|local| local.saved.always_day),
                brightness: options.brightness,
            };
            let pointer = input.mouse_pointer_visible.then_some(input.mouse_pos);
            if let Some(cmd) = menu.update(&input.menu_events, pointer, window.size, view) {
                audio.play(SoundEffect::UiClick, 0.85);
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
                    MenuCommand::SetTime(name) => {
                        if let (Some(active), Some(local)) = (&mut world, &mut config.local) {
                            // Setting the time also stops it.
                            active.send_chat(&format!("/time set {name}"), &network);
                            active.send_chat("/time cycle", &network);
                            local.update(|saved| saved.always_day = false);
                        }
                    }
                    MenuCommand::SetBrightness(brightness) => {
                        options.brightness = brightness;
                        if let Some(active) = &mut world {
                            active.lightmap_dirty = true;
                        }
                    }
                    MenuCommand::Quit => {
                        set_paused(config.local.as_mut(), world.as_mut(), false);
                        break;
                    }
                }
            }

            if was_open && !menu.is_open() {
                options.store();
            }

            let (actions, look_delta) = input.sample(dt);
            if input.quit_requested {
                ensure!(!config.smoke, "live smoke interrupted");
                break;
            }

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
                                initial_time: environment.initial_time,
                                render_distance: config.render_distance,
                            },
                            Arc::clone(&runtime_assets),
                            config.assets_dir.as_deref(),
                            &network,
                        )?;
                        if let Some(language) = &language {
                            active.items.ui.set_lang_catalog(Arc::clone(language));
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
                    InputFocus::Screen { .. } if let Some(screens) = screens.wait() => {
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
                for (name, volume, _) in client_ui::sound_requests::take_sounds() {
                    audio.play_named(&name, volume);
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
                    active.apply_control(control, &network, renderer, gl);
                }
                for ui_event in active.stream.take_committed_ui() {
                    active.items.commit_ui_event(ui_event, now);
                }
                if active.items.ui.inventory_open() && screens.wait().is_none() {
                    let file = assets::carriers::UI.output;
                    let reason = format!("THIS SCREEN NEEDS assets/{file}");
                    active.items.refuse_screen(reason, now);
                }
                for audio_ev in active.stream.take_committed_audio() {
                    audio.play_server_event(&audio_ev.event);
                }
                let _ = active.stream.take_committed_particles();
                let _ = active.stream.take_committed_camera();
                let _ = active.stream.take_actor_status_notices();
                let _ = active.stream.take_actor_clip_effects();
                let _ = active.stream.take_equipment_notices();
                let _ = active.stream.take_local_server_swings();
                let _ = active.stream.take_disabled_mods();
                while active.stream.pop_primitive_shapes().is_some() {}

                active.flush_sub_chunk_requests(&network)?;
                active.upload_pending_meshes(gl, renderer, textures)?;

                let occupied = menu.is_open() || active.items.ui.inventory_open();
                if occupied {
                    presses = TickInput::default();
                } else {
                    presses.add(&actions, input.drop_item_requested);
                }
                for _ in 0..active.clock.take_due(Instant::now()) {
                    let (actions, drop_item) = presses.take(&actions);
                    let cues = active.step_tick(&actions, drop_item, occupied, &network)?;
                    for cue in cues {
                        let vol = match cue {
                            SoundEffect::Step => 0.35,
                            SoundEffect::Swing => 0.30,
                            _ => 0.75,
                        };
                        audio.play(cue, vol);
                    }
                }
                network.flush_frame();

                if active.lightmap_dirty {
                    let light = world_lightmap(active.world_time_ticks, options.brightness);
                    textures.update_lightmap(gl, light);
                    active.lightmap_dirty = false;
                }

                let render_now = Instant::now();
                partial_tick = active.clock.partial(render_now);
                camera_pos = active.interpolated_eye(render_now);
                rotation = active.rotation;
                time_ticks = active.world_time_ticks;
                underwater = active.is_underwater(camera_pos);
                if underwater && !was_underwater {
                    audio.play(SoundEffect::Splash, 0.7);
                }
                was_underwater = underwater;

                let input_mode = match actions.input_mode {
                    semantic_input::InputMode::GamePad => PlayerInputMode::GamePad,
                    semantic_input::InputMode::Touch => PlayerInputMode::Touch,
                    semantic_input::InputMode::KeyboardMouse => PlayerInputMode::Mouse,
                };
                active.interactions.refresh_highlight(
                    active.stream.authority(),
                    &active.physics_tables,
                    &active.items,
                    &active.physics,
                    rotation,
                    input_mode,
                );
            }

            // 3. Render current frame: Sky -> Terrain -> Entities/Outline -> Hand -> HUD/Menu.
            let [w, h] = window.size;
            let aspect = w as f32 / h.max(1) as f32;
            let elapsed = started.elapsed().as_secs_f32();
            let (_, horizon) = sky_colors(time_ticks, underwater);
            let active_fog = if underwater {
                [4.0, 22.0]
            } else {
                [fog_end * 0.62, fog_end]
            };
            let vp = camera_view_proj(
                rotation[0],
                rotation[1],
                70_f32.to_radians(),
                aspect,
                fog_end + 48.0,
            );
            pipeline.clear_frame(gl, window.size, horizon);

            let mut draws = 0usize;
            if let Some(active) = &mut world {
                sky_renderer.draw(gl, vp, camera_pos, time_ticks, underwater, elapsed);
                draws = renderer.draw(gl, pipeline, textures, camera_pos, vp, active_fog, horizon);
                let selected_block = active.interactions.highlighted_block().map(|(p, _)| p);
                let mining_crack = active.interactions.mining_crack(&active.stream);
                entity_renderer.draw_world_entities(
                    gl,
                    vp,
                    camera_pos,
                    active.stream.authority(),
                    selected_block,
                    mining_crack,
                    partial_tick,
                    elapsed,
                );
                let held = active.items.held_view();
                entity_renderer.draw_first_person_hand(
                    gl,
                    aspect,
                    &runtime_assets,
                    active.stream.authority().network_id_mode(),
                    textures,
                    held.as_ref().map(|h| h.identifier.as_str()),
                    held.as_ref().map_or(0, |h| h.block_runtime_id),
                    active.interactions.swing_progress(),
                    active.walk_bob,
                );

                ui_renderer.begin(gl, window.size);
                if draws == 0 && renderer.resident_sub_chunks() == 0 {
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
                } else if active.items.ui.inventory_open()
                    && !menu.is_open()
                    && let Some(screens) = screens.wait()
                {
                    let size = window.size;
                    match draw_screen(gl, screens, &mut screen_painter, active, size, now) {
                        Ok(()) => {
                            let ui = &active.items.ui;
                            ui_renderer.cursor(gl, screens.pointer(ui, size, input.mouse_pos));
                        }
                        Err(error) => {
                            eprintln!("a screen closes because it cannot be drawn: {error:#}");
                            let reason = String::from("THIS SCREEN CANNOT BE SHOWN");
                            active.items.refuse_screen(reason, now);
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
                        target_block: selected_block,
                    });
                    draw_hud(
                        gl,
                        &mut ui_renderer,
                        &hud_assets,
                        &active.items,
                        window.size,
                        menu.is_open(),
                        underwater,
                        dbg.as_ref(),
                    );
                    menu.draw(gl, &mut ui_renderer, window.size, view);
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

            audio.pump(window);

            if config.smoke && draws > 0 {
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
                    "live smoke: spans={draws} hotbar_items={hotbar_items} creative_catalog={creative_items} center={pixel:?}"
                );
                break;
            }
            window.swap();
        }
        Ok(())
    })();

    network.shutdown();
    options.store();
    if let Some(local) = config.local.take() {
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
        // Stopping the server writes the world.
        drop(local);
    }
    hud_assets.destroy(gl);
    screen_painter.destroy(gl);
    ui_renderer.destroy(gl);
    entity_renderer.destroy(gl);
    sky_renderer.destroy(gl);
    result
}

/// Starts to load the inventory screens, which a bundle without their files plays without.
fn load_screens(assets_dir: Option<&Path>, hud: &HudAssets, skin: Arc<[u8]>) -> ScreenLoader {
    let pictures = hud.pictures.clone().zip(hud.icons.clone());
    match assets_dir.zip(pictures) {
        Some((dir, (hud, icons))) => ScreenLoader::start(dir.to_owned(), hud, icons, skin),
        None => ScreenLoader::default(),
    }
}

/// Lays out and draws the open screen. With none open it prepares the inventory.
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
    let frame = screens.frame(player, ui, Some(inventory), now_millis, size)?;
    let seconds = now_millis as f32 / 1_000.0;
    painter
        .draw(gl, &frame, screens.glint(), seconds)
        .map_err(anyhow::Error::msg)
}

/// What the devices drive this frame.
fn input_focus(menu: &MenuState, world: Option<&ActiveWorld>) -> InputFocus {
    let screen = world.map(|active| &active.items.ui);
    match screen.filter(|ui| ui.inventory_open()) {
        _ if menu.is_open() => InputFocus::Menu,
        Some(ui) => InputFocus::Screen {
            typing: ui.screen_state().text_focused(),
        },
        None => InputFocus::Game,
    }
}

fn load_atmosphere(assets_dir: Option<&Path>) -> Option<RuntimeAtmosphereAssets> {
    let dir = assets_dir?;
    let path = dir.join(assets::carriers::ATMOSPHERE.output);
    let bytes = std::fs::read(path).ok()?;
    RuntimeAtmosphereAssets::decode(&bytes).ok()
}
