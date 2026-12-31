//! Live Bedrock session: `client-session`, `chunk-pipeline::WorldStream`, 20 Hz `gameplay`
//! simulation and GLES 3.0 terrain streaming on THEA1200.

use crate::gles::terrain::TerrainPipeline;
use crate::gles::textures::GpuTerrainTextures;
use crate::input::InputHost;
use crate::mesh_expand::expand_chunk_mesh;
use crate::sdl::Window;
use crate::session::{apply_look_delta, camera_view_proj, core_process::CoreConnection};
use crate::world_renderer::WorldRenderer;
use anyhow::{Context, Result, bail, ensure};
use assets::{NetworkIdMode, RuntimeAssets};
use chunk_pipeline::{WorldMeshChange, WorldStream};
use client_session::{
    NetworkConfig, NetworkControlEvent, NetworkHandle, PacketSendError, PreparedSession,
    WorldIngress,
};
use client_world::{CommittedControlEvent, DimensionTransfer};
use gameplay::{
    movement::{
        LocalMovementEffectTimeline, LocalMovementSpeedAuthority, LocalPhysicsController,
        LocomotionState, MovementSendError, MovementTicker, PhysicsAuthorityGate, PhysicsFrameHold,
        PhysicsFrameInput, PhysicsTickEvidenceContext, bootstrap::StartGamePhysics,
        flush_player_auth_inputs_guarded, local_facts, send_movement_prediction_sync_for_actor,
    },
    respawn::RespawnLifecycle,
};
use glam::Vec3;
use player_state::PlayerState;
use protocol::{ClientRandomId, ClientSkin, LoginSettings};
use render_model::{LightmapInputs, celestial};
use semantic_input::{Action, ActionSnapshot};
use simulation_clock::{TICK_DURATION, identity::SessionGeneration};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_MESH_UPLOADS_PER_FRAME: usize = 8;
const MAX_MESH_JOBS_PER_POLL: usize = 4;
const SUB_CHUNK_REQUEST_BUDGET: usize = 8;
const SUB_CHUNK_PACKETS_PER_FRAME: usize = 4;
const DEFAULT_SKY: [f32; 3] = [0.46, 0.70, 0.92];
const MAX_FRAME_TICKS: usize = 4;

/// Configuration required to connect to a live Bedrock server through `bedrock-core`.
pub struct LiveSessionConfig {
    pub display_name: String,
    pub server_address: String,
    pub render_distance: u8,
    pub assets_dir: Option<PathBuf>,
    pub smoke: bool,
}

struct ActiveWorld {
    stream: WorldStream,
    player: PlayerState,
    physics_tables: gameplay::movement::PhysicsCollisionRegistries,
    ticker: MovementTicker,
    physics: LocalPhysicsController,
    locomotion: LocomotionState,
    effects: LocalMovementEffectTimeline,
    speed: LocalMovementSpeedAuthority,
    transfer: DimensionTransfer,
    respawn: RespawnLifecycle,
    respawn_request_due: bool,
    rotation: [f32; 2],
    prev_eye: Vec3,
    curr_eye: Vec3,
    sim_time: Duration,
    next_tick: Instant,
    world_time_ticks: i64,
    lightmap_dirty: bool,
}

impl ActiveWorld {
    fn current_eye(&self) -> Vec3 {
        self.physics
            .render_eye_position()
            .map(Vec3::from_array)
            .unwrap_or(self.curr_eye)
    }

    fn interpolated_eye(&self, now: Instant) -> Vec3 {
        let remaining = self.next_tick.saturating_duration_since(now);
        let alpha = 1.0 - (remaining.as_secs_f32() / TICK_DURATION.as_secs_f32()).clamp(0.0, 1.0);
        self.prev_eye.lerp(self.curr_eye, alpha)
    }

    fn apply_control(
        &mut self,
        control: CommittedControlEvent,
        net: &NetworkHandle<usize>,
        renderer: &mut WorldRenderer,
        gl: &glow::Context,
    ) {
        let session = self.ticker.session_generation();
        let actor = self.stream.authority().local_player_runtime_id();
        if let CommittedControlEvent::DimensionChangeAck {
            dimension_epoch, ..
        } = control
        {
            self.transfer.acknowledge(dimension_epoch);
            return;
        }
        let nonspatial = self.respawn.consume_nonspatial_phase(
            session,
            &control,
            actor,
            &mut self.ticker,
            &mut self.physics,
            None,
        );
        match &control {
            CommittedControlEvent::LocalDeath { .. } => self.respawn_request_due = true,
            CommittedControlEvent::Respawn { .. } if !nonspatial => {
                self.respawn_request_due = false;
            }
            CommittedControlEvent::ChangeDimension {
                sequence,
                change,
                resolved,
            } => {
                renderer.clear(gl);
                self.transfer.begin(
                    session,
                    *sequence,
                    protocol::ChangeDimensionEvent {
                        position: resolved.position,
                        ..*change
                    },
                    actor,
                    !self.respawn.awaiting_respawn(),
                    self.sim_time,
                );
            }
            CommittedControlEvent::NetworkStackLatency { creation_time, .. } => {
                let _ = net.send_latency_reply(*creation_time);
            }
            CommittedControlEvent::MovePlayer { movement, .. } => {
                self.rotation = [movement.pitch, movement.yaw];
            }
            CommittedControlEvent::LocalMovementFlags {
                flags, replacement, ..
            } => {
                if *replacement {
                    self.player.facts.clear_actor_movement_flags(session);
                }
                self.player
                    .facts
                    .apply_local_movement_flags(session, *flags);
            }
            CommittedControlEvent::LocalMovementSpeed {
                modifiers,
                replacement,
                ..
            } => {
                if *replacement {
                    self.player.facts.clear_movement_modifiers(session);
                }
                self.player
                    .facts
                    .apply_movement_modifiers(session, *modifiers);
            }
            CommittedControlEvent::ClientInputLocks { locks, .. } => {
                self.player.facts.apply_input_locks(session, *locks);
                self.physics.revoke_input_requests(*locks);
                self.locomotion.revoke_input_requests(*locks);
            }
            CommittedControlEvent::SetTime { update, .. } => {
                self.world_time_ticks = i64::from(update.time);
                self.lightmap_dirty = true;
            }
            CommittedControlEvent::WorldClocks { update, .. } => {
                let time = match update {
                    protocol::WorldClockUpdateEvent::Initialize(def) => def.time,
                    protocol::WorldClockUpdateEvent::Sync(state) => state.time,
                };
                self.world_time_ticks = i64::from(time);
                self.lightmap_dirty = true;
            }
            CommittedControlEvent::TransactionRequest { .. }
            | CommittedControlEvent::LocalMovementEffect { .. }
            | CommittedControlEvent::LocalGameMode { .. }
            | CommittedControlEvent::PlayerMovementCorrection { .. }
            | CommittedControlEvent::VehicleMovementCorrection { .. }
            | CommittedControlEvent::LocalActorMotion { .. }
            | CommittedControlEvent::LocalActorMove { .. }
            | CommittedControlEvent::LocalMovementBoost { .. }
            | CommittedControlEvent::LocalHurt { .. }
            | CommittedControlEvent::PlayerListChanged { .. }
            | CommittedControlEvent::DimensionChangeAck { .. }
            | CommittedControlEvent::Respawn { .. }
            | CommittedControlEvent::DaylightCycle { .. }
            | CommittedControlEvent::WeatherCycle { .. }
            | CommittedControlEvent::Weather { .. } => {}
        }
        if nonspatial {
            return;
        }
        let dimension = self.stream.authority().current_dimension();
        let transferring = self.transfer.active();
        let palette_world = collision_world(self.stream.authority(), &self.physics_tables);
        gameplay::committed_control::CommittedGameplayState {
            session_generation: session,
            movement: &mut self.ticker,
            physics: &mut self.physics,
            effects: &mut self.effects,
            speed: &mut self.speed,
            dimension,
            dimension_transfer_active: transferring,
        }
        .apply(control, &palette_world, |_| {});
        let eye = self.current_eye();
        self.prev_eye = eye;
        self.curr_eye = eye;
    }

    fn step_tick(&mut self, actions: &ActionSnapshot, net: &NetworkHandle<usize>) -> Result<()> {
        let actor = self.stream.authority().local_player_runtime_id();
        self.sim_time += TICK_DURATION;
        if self.respawn_request_due {
            let packet = protocol::respawn_request_packet(actor);
            if net.send_dimension_packet(packet).is_ok() {
                self.respawn_request_due = false;
            }
        }
        let _ = self
            .respawn
            .queue_completion(|packet| net.send_dimension_packet(packet));
        let dest_ready = self.stream.dimension_loading_columns_ready();
        if dest_ready {
            let _ = self
                .transfer
                .finish_presentation(|packet| net.send_dimension_packet(packet));
        }
        let _ = self
            .transfer
            .queue_switch(self.sim_time, dest_ready, |packet| {
                net.send_dimension_packet(packet)
            });

        let withhold_input = self.respawn.input_held();
        let hold = (withhold_input || self.transfer.active()).then(|| PhysicsFrameHold {
            registry: self
                .physics_tables
                .registry(self.stream.authority().network_id_mode())
                .identity(),
            withhold_input,
        });
        let [pitch, yaw] = self.rotation;
        let dir = sim::view_direction(pitch, yaw);
        self.prev_eye = self.curr_eye;
        self.locomotion.decide_frame_ticks(&self.ticker);
        let input_mode = match actions.input_mode {
            semantic_input::InputMode::GamePad => protocol::PlayerInputMode::GamePad,
            semantic_input::InputMode::Touch => protocol::PlayerInputMode::Touch,
            semantic_input::InputMode::KeyboardMouse => protocol::PlayerInputMode::Mouse,
        };
        let input = PhysicsFrameInput {
            now: self.sim_time,
            delta: TICK_DURATION,
            active: true,
            input_authority_released: actions.authority_released,
            resolved_movement: false,
            movement_override: false,
            movement: actions.movement,
            raw_movement: actions.raw_movement,
            analogue_movement: actions.analogue_movement,
            movement_buttons: actions.movement_buttons,
            touch_steering: actions.touch_steering,
            yaw,
            pitch,
            camera_orientation: [dir.x as f32, dir.y as f32, dir.z as f32],
            interaction_aim: None,
            assisted_aim: None,
            input_mode,
            jump: actions.phases[Action::Jump as usize],
            sprint: actions.phases[Action::Sprint as usize],
            sneak: actions.phases[Action::Sneak as usize],
            fly_up_slow: actions.phases[Action::FlyUpSlow as usize],
            keyboard_look: actions.keyboard_look(semantic_input::DEFAULT_KEYBOARD_SENSITIVITY),
            fly_down_slow: actions.phases[Action::FlyDownSlow as usize],
            toggle_sprint: false,
            always_sprint: false,
            toggle_sneak: false,
            touch_auto_jump: false,
            facts: local_facts::read(Some(&self.player), self.stream.authority(), false),
            item_use_modifier: None,
            hold,
        };
        let palette_world = collision_world(self.stream.authority(), &self.physics_tables);
        ensure!(
            self.locomotion.advance(
                input,
                &mut self.physics,
                &mut self.ticker,
                &mut self.effects,
                &mut self.speed,
                &palette_world,
            ),
            "lost local physics authority"
        );
        self.curr_eye = self.current_eye();
        let using_item = self.physics.live_using_item();
        send_movement_prediction_sync_for_actor(
            &mut self.physics,
            || {
                Some((
                    self.stream.authority().local_actor()?,
                    self.stream.authority().local_player_unique_id(),
                ))
            },
            self.player.facts.movement_modifiers().air_drag,
            self.speed.reported_current(),
            Some(using_item),
            |packet| net.send_movement_packet(packet).is_ok(),
        );
        let context = PhysicsTickEvidenceContext {
            fifo_sequence: self.stream.committed_sequence(),
            pose_generation: self.ticker.session_generation(),
            dimension: self.stream.authority().current_dimension(),
            perspective: Default::default(),
            camera_blocked: false,
            camera_fallback: false,
            local_avatar_visible: false,
            look_delta: [0.0; 2],
            outbound_authorized: true,
            outbox_depth: self.ticker.pending_count(),
            outbox_drops: self.ticker.dropped_tick_count(),
            free_camera_packet_count: self.ticker.sent_free_camera_packet_count(),
        };
        match flush_player_auth_inputs_guarded(
            &mut self.ticker,
            1,
            Some(context),
            |identity, packet, guard, _| net.send_physics_packet(identity, packet, guard),
        ) {
            Ok(_) | Err(MovementSendError::Transport(PacketSendError::Full(_))) => {}
            Err(error) => bail!("failed to send PlayerAuthInput: {error:?}"),
        }
        let _ = self.ticker.take_tick_evidence();
        Ok(())
    }

    fn flush_sub_chunk_requests(&mut self, net: &NetworkHandle<usize>) -> Result<()> {
        let eye = self.curr_eye;
        let center = [
            (eye.x.floor() as i32).div_euclid(16),
            0,
            (eye.z.floor() as i32).div_euclid(16),
        ];
        self.stream.prioritize_sub_chunk_requests(center);
        let mut budget = SUB_CHUNK_REQUEST_BUDGET;
        for _ in 0..SUB_CHUNK_PACKETS_PER_FRAME {
            if budget == 0 {
                break;
            }
            let Some(batch) = self.stream.prepare_sub_chunk_request(center, budget) else {
                break;
            };
            let packet = protocol::request_sub_chunks(
                batch.receipt.dimension,
                batch.center,
                batch.receipt.members.iter().map(|m| m.position),
            )
            .expect("bounded sub-chunk request members");
            match net.send_sub_chunk_request(batch.receipt.clone(), packet) {
                Ok(seq) => {
                    budget = budget.saturating_sub(batch.intent_count());
                    self.stream
                        .record_sub_chunk_request_transport_pending(&batch, seq);
                }
                Err(error) => {
                    let closed = error.is_closed();
                    let _ = self.stream.retry_sub_chunk_request_front(batch);
                    if closed {
                        bail!("network closed while sending SubChunkRequest");
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    fn upload_pending_meshes(
        &mut self,
        gl: &glow::Context,
        renderer: &mut WorldRenderer,
        textures: &GpuTerrainTextures,
    ) -> Result<()> {
        if self.stream.pending_mesh_change_count() == 0 {
            return Ok(());
        }
        let tints = self.stream.resolved_biome_tints_snapshot();
        let assets = Arc::clone(self.stream.runtime_assets());
        let camera = self.curr_eye;
        for _ in 0..MAX_MESH_UPLOADS_PER_FRAME {
            let Some(change) = self.stream.pop_mesh_change() else {
                break;
            };
            match change {
                WorldMeshChange::Upsert {
                    key,
                    mesh,
                    biome,
                    generation,
                    dirty_since,
                    ..
                } => {
                    let expanded =
                        expand_chunk_mesh(key, &mesh, &assets, &textures.plan, &biome, &tints);
                    renderer
                        .upsert(gl, key, expanded, camera)
                        .map_err(anyhow::Error::msg)?;
                    self.stream.acknowledge_mesh_upload(
                        key,
                        generation,
                        dirty_since,
                        web_time::Instant::now(),
                    );
                }
                WorldMeshChange::Remove {
                    key,
                    generation,
                    dirty_since,
                    ..
                } => {
                    renderer.remove(gl, key);
                    self.stream.acknowledge_mesh_upload(
                        key,
                        generation,
                        dirty_since,
                        web_time::Instant::now(),
                    );
                }
            }
        }
        Ok(())
    }
}

/// Leave excess work in the bounded transport FIFO. Dropping even one sequence
/// after a failed admission would block later commits indefinitely.
fn drain_ingress(stream: &mut WorldStream, network: &mut NetworkHandle<usize>) -> Result<()> {
    stream.begin_frame_work();
    stream.begin_ingress();
    let available = network.world_events_mut().len();
    for _ in 0..available {
        if stream.remaining_admission_capacity() == 0 {
            break;
        }
        let Ok(item) = network.world_events_mut().try_recv() else {
            break;
        };
        let sequence = item.identity().1;
        match item {
            WorldIngress::LevelChunk { event, payload, .. } => {
                stream.submit_level_chunk_bytes(sequence, event, payload)?;
                network.record_level_chunk_consumed();
            }
            WorldIngress::FastTransferBarrier { .. } => stream.commit_barrier(sequence)?,
            WorldIngress::Event(item) => {
                network.record_readiness_event_consumed(&item.event);
                stream.submit(sequence, item.event)?;
            }
        }
        stream.dispatch_ingress_decode();
    }
    stream.finish_ingress();
    Ok(())
}

/// Runs a live Bedrock session until exit, disconnect or `--smoke` first rendered terrain frame.
#[allow(clippy::too_many_arguments)]
pub fn run_live(
    window: &mut Window,
    gl: &glow::Context,
    pipeline: &TerrainPipeline,
    textures: &GpuTerrainTextures,
    renderer: &mut WorldRenderer,
    runtime_assets: Arc<RuntimeAssets>,
    core: CoreConnection,
    config: LiveSessionConfig,
) -> Result<()> {
    let network_config = NetworkConfig {
        socket_dir: core.socket_dir().to_path_buf(),
        session_generation: SessionGeneration::new(1),
        display_name: config.display_name,
        client_random_id: ClientRandomId::new(i64::from(std::process::id())).unwrap(),
        client_blob_cache: None,
        packet_capture: None,
        player_skin: ClientSkin {
            id: "THEA1200".to_owned(),
            rgba8: vec![255; 64 * 64 * 4],
            width: 64,
            height: 64,
            arm_size: "wide".to_owned(),
            cape: None,
            geometry: None,
        },
        login_settings: LoginSettings {
            server_address: config.server_address,
            resource_pack_cache_dir: core.pack_cache().map(Path::to_path_buf),
            device_view_distance_chunks: config.render_distance,
            ..Default::default()
        },
    };
    let mut network = client_session::spawn_network(
        network_config,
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
            .map(|res| res.map_err(|e| format!("{e:?}")))
        },
        Default::default(),
        None,
    )
    .context("connect to bedrock-core bridge")?;

    let mut world: Option<ActiveWorld> = None;
    let mut input = InputHost::default();
    let mut events = Vec::new();
    let mut mouse_captured = !config.smoke;
    if mouse_captured {
        window.set_relative_mouse(true);
    }
    let mut last_frame = Instant::now();
    let fog_end = f32::from(config.render_distance).max(3.0) * 16.0;
    let fog_range = [fog_end * 0.65, fog_end];

    let result = (|| -> Result<()> {
        loop {
            let now = Instant::now();
            let dt = now
                .duration_since(last_frame)
                .as_secs_f32()
                .clamp(0.001, 0.1);
            last_frame = now;

            window.poll_events(&mut events);
            input.ingest(&events, mouse_captured);
            if input.toggle_capture_requested {
                mouse_captured = !mouse_captured;
                window.set_relative_mouse(mouse_captured);
            }
            let (actions, look_delta) = input.sample(dt);
            if input.quit_requested || InputHost::controller_quit_pressed(&actions) {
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
                        let mode = if bootstrap.block_network_ids_are_hashes {
                            NetworkIdMode::Hashed
                        } else {
                            NetworkIdMode::Sequential
                        };
                        let mut physics_tables =
                            load_physics_registries(config.assets_dir.as_deref(), mode)?;
                        let reg = physics_tables.begin_session_blocks(
                            &custom_blocks,
                            bootstrap.block_network_ids_are_hashes,
                        );
                        ensure!(reg.supported, "unsupported server block collision palette");

                        let mut player = PlayerState::new(session_generation.get());
                        player
                            .inventory
                            .ledger_mut()
                            .set_offhand_parity(offhand_parity);
                        player
                            .inventory
                            .publish_local_runtime_id(
                                session_generation.get(),
                                bootstrap.local_player_runtime_id,
                            )
                            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                        ensure!(
                            player
                                .inventory
                                .publish_bootstrap_inventory(item_registry.clone(), inventory),
                            "invalid bootstrap inventory"
                        );
                        player.facts.publish_bootstrap_game_modes(
                            player_game_mode,
                            world_default_game_mode
                                .hud_mode()
                                .unwrap_or(protocol::PlayerGameMode::Unknown),
                            player_game_mode_uses_world_default,
                        );
                        player.facts.install_block_breaking_mode(
                            session_generation.get(),
                            server_authoritative_block_breaking,
                            true,
                        );

                        let spawn_pos = bootstrap.player_position;
                        let dimension = bootstrap.dimension;
                        let mut stream = WorldStream::new_with_assets(
                            bootstrap,
                            Arc::clone(&runtime_assets),
                            spawn_pos,
                            None,
                        );
                        stream.set_requested_radius(i32::from(config.render_distance));
                        stream.set_start_game_overworld_range(overworld_range);
                        stream.set_base_game_version(base_game_version.version());
                        stream.set_custom_block_ids(reg.custom_ids.unwrap_or_default());
                        stream.set_sequential_id_remap(reg.remap);
                        stream.set_custom_block_identities(&custom_blocks);
                        stream.set_world_default_game_mode(world_default_game_mode);
                        stream.set_local_game_mode_follows_default(
                            player_game_mode_uses_world_default,
                        );
                        if let Some(item_reg) = item_registry {
                            stream.seed_item_registry(item_reg);
                        }
                        player.facts.bind_local_abilities(
                            session_generation.get(),
                            stream.authority().biome_tint_stream_id(),
                            stream.authority().local_player_unique_id(),
                            true,
                        );

                        let mut ticker =
                            MovementTicker::with_epoch_publisher(network.physics_epoch_publisher());
                        let mut physics = LocalPhysicsController::default();
                        let mut effects = LocalMovementEffectTimeline::default();
                        effects.begin_session(session_generation.get());
                        let mut speed = LocalMovementSpeedAuthority::default();
                        speed.begin_session(session_generation.get(), dimension);
                        StartGamePhysics {
                            session_generation: session_generation.get(),
                            position: spawn_pos,
                            rewind_history_size,
                            base_game_version,
                            auto_fly: false,
                            collision_registry_complete: physics_tables.is_complete(),
                        }
                        .apply(
                            PhysicsAuthorityGate::ProductionEnabled,
                            &mut ticker,
                            &mut physics,
                        )
                        .map_err(|e| anyhow::anyhow!("bootstrap physics: {e:?}"))?;

                        let initial_eye = physics
                            .render_eye_position()
                            .map(Vec3::from_array)
                            .unwrap_or_else(|| Vec3::from_array(spawn_pos));
                        world = Some(ActiveWorld {
                            stream,
                            player,
                            physics_tables,
                            ticker,
                            physics,
                            locomotion: LocomotionState::default(),
                            effects,
                            speed,
                            transfer: DimensionTransfer::default(),
                            respawn: RespawnLifecycle::default(),
                            respawn_request_due: false,
                            rotation: player_rotation,
                            prev_eye: initial_eye,
                            curr_eye: initial_eye,
                            sim_time: Duration::ZERO,
                            next_tick: Instant::now(),
                            world_time_ticks: environment.initial_time,
                            lightmap_dirty: true,
                        });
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

            // 2. Drain world ingress, poll chunk workers, upload meshes, advance 20 Hz ticks.
            let mut sky = DEFAULT_SKY;
            let mut camera_pos = Vec3::ZERO;
            let mut rotation = [0.0_f32; 2];

            if let Some(active) = &mut world {
                apply_look_delta(&mut active.rotation, look_delta);
                drain_ingress(&mut active.stream, &mut network)?;

                let _ = active
                    .stream
                    .poll(active.curr_eye.to_array(), MAX_MESH_JOBS_PER_POLL);
                if let Some(fatal) = active.stream.take_fatal_error() {
                    bail!("world stream fatal error: {fatal}");
                }
                for control in active.stream.take_committed_controls() {
                    active.apply_control(control, &network, renderer, gl);
                }
                // Discard unused UI/audio/particle/camera FIFOs so they cannot backpressure.
                let _ = active.stream.take_committed_ui();
                let _ = active.stream.take_committed_audio();
                let _ = active.stream.take_committed_particles();
                let _ = active.stream.take_committed_camera();

                active.flush_sub_chunk_requests(&network)?;
                active.upload_pending_meshes(gl, renderer, textures)?;

                let mut ran = 0;
                while Instant::now() >= active.next_tick && ran < MAX_FRAME_TICKS {
                    active.step_tick(&actions, &network)?;
                    active.next_tick += TICK_DURATION;
                    ran += 1;
                }
                if ran == MAX_FRAME_TICKS && Instant::now() > active.next_tick + TICK_DURATION {
                    active.next_tick = Instant::now();
                }
                network.flush_frame();

                if active.lightmap_dirty {
                    let angle = celestial::celestial_angle(active.world_time_ticks as f64);
                    let day = celestial::daylight(angle, 0.0, 0.0);
                    let inputs = LightmapInputs {
                        sky_darken: celestial::lightmap_sky_darken(day, 0.0, 0.0),
                        ..LightmapInputs::default()
                    };
                    textures.update_lightmap(gl, inputs);
                    active.lightmap_dirty = false;
                }
                let angle = celestial::celestial_angle(active.world_time_ticks as f64);
                let day = celestial::daylight(angle, 0.0, 0.0).clamp(0.08, 1.0);
                sky = DEFAULT_SKY.map(|c| c * day);
                camera_pos = active.interpolated_eye(Instant::now());
                rotation = active.rotation;
            }

            // 3. Render current frame.
            let [w, h] = window.size;
            let aspect = w as f32 / h.max(1) as f32;
            let vp = camera_view_proj(
                rotation[0],
                rotation[1],
                70_f32.to_radians(),
                aspect,
                fog_end + 32.0,
            );
            pipeline.clear_frame(gl, window.size, sky);
            let draws = if world.is_some() {
                renderer.draw(gl, pipeline, textures, camera_pos, vp, fog_range, sky)
            } else {
                0
            };
            if config.smoke && draws > 0 {
                // A live camera can face empty sky. Require visible terrain draws
                // and successful readback, not a particular center pixel color.
                let pixel = pipeline
                    .verify_center_pixel(gl, window.size)
                    .map_err(anyhow::Error::msg)?;
                window.swap();
                println!("live smoke: spans={draws} center={pixel:?}");
                break;
            }
            window.swap();
        }
        Ok(())
    })();

    network.shutdown();
    result
}

/// Borrows terrain and actor colliders for deterministic vanilla movement simulation.
fn collision_world<'a>(
    authority: &'a client_world::WorldAuthority,
    physics: &'a gameplay::movement::PhysicsCollisionRegistries,
) -> sim::PaletteWorld<'a> {
    let dimension = authority.current_dimension();
    let point = |v: [f32; 3]| sim::Vec3::new(v[0].into(), v[1].into(), v[2].into());
    let colliders = authority
        .movement_actor_colliders()
        .iter()
        .map(|collider| sim::ActorCollider {
            bounds: sim::Aabb::new(point(collider.bounds.0), point(collider.bounds.1)),
            collidable: collider.collidable,
            stackable: collider.stackable,
            falling_block: collider.falling_block,
            ejection_limit: collider.ejection_limit,
        })
        .collect::<Vec<_>>();
    let world = sim::PaletteWorld::for_movement(
        authority.terrain(),
        physics.registry(authority.network_id_mode()),
        dimension,
    )
    .with_actor_colliders(colliders);
    match authority.dimension_range(dimension) {
        Some(range) => world.with_dimension_rows(range.block_rows()),
        None => world,
    }
}

/// Loads `block-physics-v2259.bin` from disk (freeing raw bytes after parse) to keep ARM RAM low.
fn load_physics_registries(
    assets_dir: Option<&Path>,
    mode: NetworkIdMode,
) -> Result<gameplay::movement::PhysicsCollisionRegistries> {
    let filename = assets::carriers::physics_registry_basename();
    let mut candidates = Vec::new();
    if let Some(dir) = assets_dir {
        candidates.push(dir.join(filename));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        candidates.push(parent.join("assets").join(filename));
        candidates.push(parent.join(filename));
    }
    candidates.push(PathBuf::from(assets::carriers::COMPILED_DIR).join(filename));
    candidates.push(PathBuf::from("crates/assets/data").join(filename));

    let path = candidates
        .iter()
        .find(|path| path.is_file())
        .with_context(|| {
            format!(
                "missing physics carrier `{filename}`; run `make assets` or place `{filename}` beside `--assets`"
            )
        })?;
    let physics_bytes =
        std::fs::read(path).with_context(|| format!("read physics carrier {}", path.display()))?;
    let registry_bytes = assets::pinned_block_registry_bytes();
    let version = assets::active_content_registry_protocol();
    let records = assets::read_registry_for_protocol(registry_bytes, version)?;
    let tables = gameplay::movement::PhysicsCollisionRegistries::from_assets_for_mode(
        registry_bytes,
        &records,
        &physics_bytes,
        version,
        mode,
    )?;
    Ok(tables)
}
