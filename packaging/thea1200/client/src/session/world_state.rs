//! Active Bedrock world state: ingress routing, 20 Hz vanilla simulation and interaction ticks.

use crate::gles::sky::Storm;
use crate::gles::textures::GpuTerrainTextures;
use crate::mesh_expand::expand_chunk_mesh;
use crate::session::backdrop::Place;
use crate::session::death::Death;
use crate::session::hand;
use crate::session::hearing::Hearing;
use crate::session::interact::{InteractionState, PackDestroy, TickScene};
use crate::session::items::PlayerItems;
use crate::session::tick_clock::TickClock;
use crate::session::weather::Weather;
use crate::world_renderer::WorldRenderer;
use actor_animation::EquipAnimation;
use anyhow::{Context, Result, bail, ensure};
use assets::{NetworkIdMode, RuntimeAssets};
use chunk_pipeline::{WorldMeshChange, WorldStream};
use client_session::{NetworkHandle, PacketSendError, WorldIngress};
use client_world::{CommittedControlEvent, DimensionTransfer};
use gameplay::{
    item_use::selection::progress_animation,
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
use protocol::{PlayerInputMode, WorldEnvironmentBootstrap, WorldEvent};
use protocol_ids::Effect;
use semantic_input::{Action, ActionSnapshot, HOTBAR_DIGIT_ACTIONS};
use simulation_clock::TICK_DURATION;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use world::BlockEntityKey;

const MAX_MESH_UPLOADS_PER_FRAME: usize = 16;
const SUB_CHUNK_REQUEST_BUDGET: usize = 32;
const SUB_CHUNK_PACKETS_PER_FRAME: usize = 8;

/// Bootstrap inputs forwarded from `NetworkControlEvent::Bootstrap`.
pub struct BootstrapParams {
    pub session_generation: simulation_clock::identity::SessionGeneration,
    pub identity: protocol::session_wire::SessionIdentity,
    pub world: protocol::WorldBootstrap,
    pub player_rotation: [f32; 2],
    pub custom_blocks: protocol::CustomBlocks,
    pub inventory: protocol::InventoryEvent,
    pub item_registry: Option<protocol::ItemRegistryEvent>,
    pub player_game_mode: protocol::PlayerGameMode,
    pub world_default_game_mode: protocol::GameModeUpdate,
    pub player_game_mode_uses_world_default: bool,
    pub server_authoritative_block_breaking: bool,
    pub rewind_history_size: i32,
    pub base_game_version: protocol::BaseGameVersion,
    pub overworld_range: protocol::DimensionRange,
    pub offhand_parity: bool,
    pub environment: WorldEnvironmentBootstrap,
    pub render_distance: u8,
}

/// Live in-world session state driving chunks, physics, inventory, interactions, and sky clock.
pub struct ActiveWorld {
    pub stream: WorldStream,
    pub items: PlayerItems,
    pub interactions: InteractionState,
    pub physics_tables: gameplay::movement::PhysicsCollisionRegistries,
    pub ticker: MovementTicker,
    pub physics: LocalPhysicsController,
    pub locomotion: LocomotionState,
    pub effects: LocalMovementEffectTimeline,
    pub speed: LocalMovementSpeedAuthority,
    pub transfer: DimensionTransfer,
    pub respawn: RespawnLifecycle,
    /// The death the player has not come back from.
    pub death: Option<Death>,
    pub identity: protocol::session_wire::SessionIdentity,
    pub rotation: [f32; 2],
    pub prev_eye: Vec3,
    pub curr_eye: Vec3,
    pub sim_time: Duration,
    pub clock: TickClock,
    pub world_time_ticks: i64,
    pub daylight_cycle: bool,
    pub weather: Weather,
    pub walk_bob: f32,
    /// The player's arm as it takes up another item.
    pub arm: EquipAnimation,
    pub hearing: Hearing,
    last_sequence: u64,
    chat_sequence: u64,
}

impl ActiveWorld {
    /// Initializes an active world session from a `StartGame` bootstrap.
    pub fn from_bootstrap(
        params: BootstrapParams,
        runtime_assets: Arc<RuntimeAssets>,
        assets_dir: Option<&Path>,
        network: &NetworkHandle<usize>,
    ) -> Result<Self> {
        let mode = if params.world.block_network_ids_are_hashes {
            NetworkIdMode::Hashed
        } else {
            NetworkIdMode::Sequential
        };
        let mut physics_tables = load_physics_registries(assets_dir, mode)?;
        let reg = physics_tables.begin_session_blocks(
            &params.custom_blocks,
            params.world.block_network_ids_are_hashes,
        );
        ensure!(reg.supported, "unsupported server block collision palette");

        let mut player = PlayerState::new(params.session_generation.get());
        player
            .inventory
            .ledger_mut()
            .set_offhand_parity(params.offhand_parity);
        player
            .inventory
            .publish_local_runtime_id(
                params.session_generation.get(),
                params.world.local_player_runtime_id,
            )
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        ensure!(
            player
                .inventory
                .publish_bootstrap_inventory(params.item_registry.clone(), params.inventory),
            "invalid bootstrap inventory"
        );
        player.facts.publish_bootstrap_game_modes(
            params.player_game_mode,
            params
                .world_default_game_mode
                .hud_mode()
                .unwrap_or(protocol::PlayerGameMode::Unknown),
            params.player_game_mode_uses_world_default,
        );
        player.facts.install_block_breaking_mode(
            params.session_generation.get(),
            params.server_authoritative_block_breaking,
            true,
        );

        let destroy = PackDestroy::new(&params.custom_blocks, params.item_registry.as_ref());
        let spawn_pos = params.world.player_position;
        let dimension = params.world.dimension;
        let mut stream =
            WorldStream::new_with_assets(params.world, runtime_assets, spawn_pos, None);
        stream.set_requested_radius(i32::from(params.render_distance));
        stream.set_start_game_overworld_range(params.overworld_range);
        stream.set_base_game_version(params.base_game_version.version());
        stream.set_custom_block_ids(reg.custom_ids.unwrap_or_default());
        stream.set_sequential_id_remap(reg.remap);
        stream.set_custom_block_identities(&params.custom_blocks);
        stream.set_world_default_game_mode(params.world_default_game_mode);
        stream.set_local_game_mode_follows_default(params.player_game_mode_uses_world_default);
        if let Some(item_reg) = params.item_registry {
            stream.seed_item_registry(item_reg);
        }
        player.facts.bind_local_abilities(
            params.session_generation.get(),
            stream.authority().biome_tint_stream_id(),
            stream.authority().local_player_unique_id(),
            true,
        );

        let mut ticker = MovementTicker::with_epoch_publisher(network.physics_epoch_publisher());
        let mut physics = LocalPhysicsController::default();
        let mut effects = LocalMovementEffectTimeline::default();
        effects.begin_session(params.session_generation.get());
        let mut speed = LocalMovementSpeedAuthority::default();
        speed.begin_session(params.session_generation.get(), dimension);
        StartGamePhysics {
            session_generation: params.session_generation.get(),
            position: spawn_pos,
            rewind_history_size: params.rewind_history_size,
            base_game_version: params.base_game_version,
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
        Ok(Self {
            stream,
            items: PlayerItems::new(player, Instant::now()),
            interactions: InteractionState::new(destroy),
            physics_tables,
            ticker,
            physics,
            locomotion: LocomotionState::default(),
            effects,
            speed,
            transfer: DimensionTransfer::default(),
            respawn: RespawnLifecycle::default(),
            death: None,
            identity: params.identity,
            rotation: params.player_rotation,
            prev_eye: initial_eye,
            curr_eye: initial_eye,
            sim_time: Duration::ZERO,
            clock: TickClock::new(Instant::now()),
            world_time_ticks: params.environment.initial_time,
            daylight_cycle: true,
            weather: Weather::new(&params.environment),
            walk_bob: 0.0,
            arm: EquipAnimation::default(),
            hearing: Hearing::default(),
            last_sequence: 0,
            chat_sequence: 0,
        })
    }

    pub fn current_eye(&self) -> Vec3 {
        self.physics
            .render_eye_position()
            .map(Vec3::from_array)
            .unwrap_or(self.curr_eye)
    }

    pub fn interpolated_eye(&self, now: Instant) -> Vec3 {
        self.prev_eye.lerp(self.curr_eye, self.clock.partial(now))
    }

    pub fn now_millis(&self) -> u64 {
        u64::try_from(self.sim_time.as_millis()).unwrap_or(u64::MAX)
    }

    /// The server's number for the block at `position`.
    pub fn block_at(&self, [x, y, z]: [i32; 3]) -> Option<u32> {
        let key = BlockEntityKey::new(self.stream.current_dimension(), x, y, z);
        let blocks = self.stream.collision_store().sub_chunk(key.sub_chunk())?;
        let [x, y, z] = [x, y, z].map(|axis| (axis & 15) as u8);
        blocks.runtime_id(0, x, y, z)
    }

    /// Where `eye` is, whose surroundings look as bright as `brightness` and as they do in `storm`.
    pub fn place(&self, eye: Vec3, brightness: f32, storm: Storm) -> Place {
        Place {
            dimension: self.stream.current_dimension(),
            medium: self.stream.camera_medium(eye.to_array()),
            brightness,
            fire_resistant: self.items.has_effect(Effect::FireResistance),
            time_ticks: self.world_time_ticks,
            storm,
        }
    }

    /// Sends a chat line or slash command (e.g. `/gamemode`, `/time`) to the server.
    pub fn send_chat(&mut self, text: &str, net: &NetworkHandle<usize>) {
        if let Ok(packet) =
            protocol::chat_input_packet(&self.identity.display_name, &self.identity.xuid, text)
        {
            self.chat_sequence = self.chat_sequence.saturating_add(1);
            let _ = net.send_chat_packet(
                self.items.player.inventory.session_id(),
                self.chat_sequence,
                None,
                packet,
            );
        }
    }

    /// Opens the inventory, or closes the open screen.
    pub fn toggle_inventory(&mut self) {
        if self.death.is_some() {
            return;
        }
        let PlayerItems { player, ui, .. } = &mut self.items;
        if ui.local_sleeping() {
            ui.request_wake();
        } else if ui.sign_editor().is_open() {
            ui.sign_editor_mut().request_finish();
        } else if !ui.inventory_open() || ui.commit_book(false) {
            ui.toggle_inventory(player, Some(self.stream.authority().inventory_ui()));
        }
    }

    /// Applies hotbar selection keys (`1..9`), wheel ticks, and gamepad shoulder buttons.
    pub fn handle_hotbar_input(
        &mut self,
        actions: &ActionSnapshot,
        scroll_steps: i32,
        net: &NetworkHandle<usize>,
    ) {
        for (idx, &action) in HOTBAR_DIGIT_ACTIONS.iter().enumerate() {
            if actions.phases[action as usize].pressed {
                self.items.select_slot(idx as u8, net);
                return;
            }
        }
        let mut delta = 0i32;
        if actions.phases[Action::HotbarNext as usize].pressed {
            delta += 1;
        }
        if actions.phases[Action::HotbarPrevious as usize].pressed {
            delta -= 1;
        }
        if scroll_steps != 0 {
            delta -= scroll_steps.signum();
        }
        if delta != 0 {
            self.items.cycle_slot(delta, net);
        }
    }

    /// Drains world ingress packets in FIFO order, routing inventory & item events to `PlayerItems`.
    pub fn drain_ingress(&mut self, network: &mut NetworkHandle<usize>) -> Result<()> {
        self.stream.begin_frame_work();
        self.stream.begin_ingress();
        let available = network.world_events_mut().len();
        for _ in 0..available {
            if self.stream.remaining_admission_capacity() == 0 {
                break;
            }
            let Ok(ingress) = network.world_events_mut().try_recv() else {
                break;
            };
            let sequence = ingress.identity().1;
            self.last_sequence = sequence;
            match ingress {
                WorldIngress::LevelChunk { event, payload, .. } => {
                    self.stream
                        .submit_level_chunk_bytes(sequence, event, payload)?;
                    network.record_level_chunk_consumed();
                }
                WorldIngress::FastTransferBarrier { .. } => {
                    self.stream.commit_barrier(sequence)?;
                }
                WorldIngress::Event(item) => {
                    network.record_readiness_event_consumed(&item.event);
                    match item.event {
                        WorldEvent::Inventory(inv) => {
                            self.items.ingest_inventory_event(
                                sequence,
                                self.stream.authority(),
                                inv,
                            );
                            self.stream.commit(sequence)?;
                        }
                        WorldEvent::GameRules(rules) => {
                            if !rules.crafting.is_empty() {
                                self.items.ingest_inventory_event(
                                    sequence,
                                    self.stream.authority(),
                                    protocol::InventoryEvent::CraftingRules(rules.crafting),
                                );
                            }
                            self.stream.submit(sequence, WorldEvent::GameRules(rules))?;
                        }
                        WorldEvent::ItemActor(protocol::ItemActorEvent::Registry(registry)) => {
                            self.items.ingest_item_registry(sequence, registry.clone());
                            self.interactions.destroy.replace_items(&registry);
                            self.stream.submit(
                                sequence,
                                WorldEvent::ItemActor(protocol::ItemActorEvent::Registry(registry)),
                            )?;
                        }
                        WorldEvent::Equipment(eq) => {
                            self.items.ingest_local_equipment(sequence, eq.clone());
                            self.stream.submit(sequence, WorldEvent::Equipment(eq))?;
                        }
                        other => self.stream.submit(sequence, other)?,
                    }
                }
            }
            self.stream.dispatch_ingress_decode();
        }
        self.stream.finish_ingress();
        self.items.follow_stream(&self.stream);
        Ok(())
    }

    /// Applies what the server ordered. Returns whether the player left for another dimension, so
    /// that nothing drawn of the old one remains.
    pub fn apply_control(
        &mut self,
        control: CommittedControlEvent,
        net: &NetworkHandle<usize>,
    ) -> bool {
        let session = self.ticker.session_generation();
        let actor = self.stream.authority().local_player_runtime_id();
        if let CommittedControlEvent::DimensionChangeAck {
            dimension_epoch, ..
        } = control
        {
            self.transfer.acknowledge(dimension_epoch);
            return false;
        }
        let leaves = matches!(control, CommittedControlEvent::ChangeDimension { .. });
        let nonspatial = self.respawn.consume_nonspatial_phase(
            session,
            &control,
            actor,
            &mut self.ticker,
            &mut self.physics,
            Some(&mut self.interactions.item_use),
        );
        match &control {
            CommittedControlEvent::LocalDeath { .. } => {
                self.items.ui.close_inventory(&mut self.items.player);
                let immediate = self.items.ui.immediate_respawn();
                self.death.get_or_insert_with(|| Death::new(immediate));
                self.interactions.suspend();
                self.hearing.woes.push("death");
            }
            CommittedControlEvent::LocalHurt { .. } => self.hearing.woes.push("hurt"),
            CommittedControlEvent::Respawn { .. } if !nonspatial => {
                self.death = None;
            }
            CommittedControlEvent::ChangeDimension {
                sequence,
                change,
                resolved,
            } => {
                self.interactions.suspend();
                self.interactions.item_use.cancel_for_respawn();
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
                    self.items.player.facts.clear_actor_movement_flags(session);
                }
                self.items
                    .player
                    .facts
                    .apply_local_movement_flags(session, *flags);
            }
            CommittedControlEvent::LocalMovementSpeed {
                modifiers,
                replacement,
                ..
            } => {
                if *replacement {
                    self.items.player.facts.clear_movement_modifiers(session);
                }
                self.items
                    .player
                    .facts
                    .apply_movement_modifiers(session, *modifiers);
            }
            CommittedControlEvent::ClientInputLocks { locks, .. } => {
                self.items.player.facts.apply_input_locks(session, *locks);
                self.physics.revoke_input_requests(*locks);
                self.locomotion.revoke_input_requests(*locks);
            }
            CommittedControlEvent::SetTime { update, .. } => {
                self.world_time_ticks = i64::from(update.time);
            }
            CommittedControlEvent::WorldClocks { update, .. } => {
                let time = match update {
                    protocol::WorldClockUpdateEvent::Initialize(def) => def.time,
                    protocol::WorldClockUpdateEvent::Sync(state) => state.time,
                };
                self.world_time_ticks = i64::from(time);
            }
            CommittedControlEvent::DaylightCycle { update, .. } => {
                self.daylight_cycle = update.enabled;
            }
            CommittedControlEvent::Weather { update, .. } => self.weather.change(update),
            CommittedControlEvent::TransactionRequest { .. }
            | CommittedControlEvent::LocalMovementEffect { .. }
            | CommittedControlEvent::LocalGameMode { .. }
            | CommittedControlEvent::PlayerMovementCorrection { .. }
            | CommittedControlEvent::VehicleMovementCorrection { .. }
            | CommittedControlEvent::LocalActorMotion { .. }
            | CommittedControlEvent::LocalActorMove { .. }
            | CommittedControlEvent::LocalMovementBoost { .. }
            | CommittedControlEvent::PlayerListChanged { .. }
            | CommittedControlEvent::DimensionChangeAck { .. }
            | CommittedControlEvent::Respawn { .. }
            | CommittedControlEvent::WeatherCycle { .. } => {}
        }
        if nonspatial {
            return leaves;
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
        if eye.distance_squared(self.curr_eye) > 1.0 {
            self.prev_eye = eye;
            self.curr_eye = eye;
        }
        leaves
    }

    /// Runs one vanilla 20 Hz simulation + interaction tick.
    pub fn step_tick(
        &mut self,
        actions: &ActionSnapshot,
        drop_item: Option<bool>,
        menu_open: bool,
        net: &NetworkHandle<usize>,
    ) -> Result<()> {
        self.sim_time += TICK_DURATION;
        if self.daylight_cycle {
            self.world_time_ticks = self.world_time_ticks.wrapping_add(1);
        }
        self.items.flush(net, self.now_millis())?;

        let actor = self.stream.authority().local_player_runtime_id();
        if let Some(death) = &mut self.death {
            death.advance(TICK_DURATION.as_secs_f64());
            if death.request_due() {
                let packet = protocol::respawn_request_packet(actor);
                if net.send_dimension_packet(packet).is_ok() {
                    death.request_sent();
                }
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

        let input_mode = match actions.input_mode {
            semantic_input::InputMode::GamePad => PlayerInputMode::GamePad,
            semantic_input::InputMode::Touch => PlayerInputMode::Touch,
            semantic_input::InputMode::KeyboardMouse => PlayerInputMode::Mouse,
        };
        let withhold_input = self.respawn.input_held();
        let hold = (withhold_input || self.transfer.active()).then(|| PhysicsFrameHold {
            registry: self
                .physics_tables
                .registry(self.stream.authority().network_id_mode())
                .identity(),
            withhold_input,
        });

        // 1. What precedes movement: drops, the use of blocks and items, and a finished break.
        let frozen = hold.is_some();
        let mut item_waits = false;
        if frozen {
            self.interactions.suspend();
        } else {
            let (interactions, mut scene) = self.scene(net, actions, input_mode, menu_open);
            item_waits = interactions.before_movement(&mut scene, drop_item)?;
        }

        // 2. Vanilla movement & collision step.
        let [pitch, yaw] = self.rotation;
        let dir = sim::view_direction(pitch, yaw);
        self.prev_eye = self.curr_eye;
        self.locomotion.decide_frame_ticks(&self.ticker);
        let active_input = !menu_open;
        let input = PhysicsFrameInput {
            now: self.sim_time,
            delta: TICK_DURATION,
            active: active_input,
            input_authority_released: actions.authority_released,
            resolved_movement: false,
            movement_override: false,
            movement: if active_input {
                actions.movement
            } else {
                [0.0; 2]
            },
            raw_movement: if active_input {
                actions.raw_movement
            } else {
                [0.0; 2]
            },
            analogue_movement: if active_input {
                actions.analogue_movement
            } else {
                [0.0; 2]
            },
            movement_buttons: if active_input {
                actions.movement_buttons
            } else {
                Default::default()
            },
            touch_steering: actions.touch_steering,
            yaw,
            pitch,
            camera_orientation: [dir.x as f32, dir.y as f32, dir.z as f32],
            interaction_aim: None,
            assisted_aim: None,
            input_mode,
            jump: if active_input {
                actions.phases[Action::Jump as usize]
            } else {
                Default::default()
            },
            sprint: if active_input {
                actions.phases[Action::Sprint as usize]
            } else {
                Default::default()
            },
            sneak: if active_input {
                actions.phases[Action::Sneak as usize]
            } else {
                Default::default()
            },
            fly_up_slow: if active_input {
                actions.phases[Action::FlyUpSlow as usize]
            } else {
                Default::default()
            },
            keyboard_look: actions.keyboard_look(semantic_input::DEFAULT_KEYBOARD_SENSITIVITY),
            fly_down_slow: if active_input {
                actions.phases[Action::FlyDownSlow as usize]
            } else {
                Default::default()
            },
            toggle_sprint: false,
            always_sprint: false,
            toggle_sneak: false,
            touch_auto_jump: false,
            facts: local_facts::read(
                Some(&self.items.player),
                self.stream.authority(),
                self.interactions.item_use.is_using(),
            ),
            item_use_modifier: self.interactions.item_use.movement_modifier(),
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
        if !frozen {
            self.forget_land_behind();
        }

        // The view bobs gently along with the player's steps.
        let horiz = Vec3::new(
            self.curr_eye.x - self.prev_eye.x,
            0.0,
            self.curr_eye.z - self.prev_eye.z,
        )
        .length();
        let on_ground = self.physics.state().is_some_and(|s| s.on_ground);
        if on_ground && horiz > 0.02 {
            self.walk_bob += horiz * 1.4;
        }

        // 3. Post-movement attack & mining attached to the exact stepped tick.
        if !frozen {
            let (interactions, mut scene) = self.scene(net, actions, input_mode, menu_open);
            interactions.attack(&mut scene)?;
        }

        // 4. Sync prediction & flush PlayerAuthInput.
        let using_item = self.physics.live_using_item();
        send_movement_prediction_sync_for_actor(
            &mut self.physics,
            || {
                Some((
                    self.stream.authority().local_actor()?,
                    self.stream.authority().local_player_unique_id(),
                ))
            },
            self.items.player.facts.movement_modifiers().air_drag,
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
        let (player, world) = (&self.items.player, self.stream.authority());
        let item_use = &mut self.interactions.item_use;
        let using = item_use.progress_selection(player);
        let animation = using
            .as_ref()
            .and_then(|using| progress_animation(player, world, using));
        let player_id = world.local_player_runtime_id();
        match flush_player_auth_inputs_guarded(
            &mut self.ticker,
            1,
            Some(context),
            |identity, packet, guard, _| {
                item_use.send_progress_tick(
                    identity.tick.get(),
                    player_id,
                    using.as_ref(),
                    animation,
                    |packet| net.send_inventory_packet(packet),
                )?;
                net.send_physics_packet(identity, packet, guard)
            },
        ) {
            Ok(_) | Err(MovementSendError::Transport(PacketSendError::Full(_))) => {}
            Err(error) => bail!("failed to send PlayerAuthInput: {error:?}"),
        }
        let _ = self.ticker.take_tick_evidence();

        // 5. An item that waited for the attack, and the view that the next presses aim along.
        if !frozen {
            let (interactions, mut scene) = self.scene(net, actions, input_mode, menu_open);
            if item_waits {
                interactions.use_waiting_item(&mut scene);
            }
            interactions.finish(&scene);
        }
        hand::tick(&mut self.arm, &self.items);
        self.weather.tick(&self.stream, self.curr_eye.to_array());
        self.stream.advance_actor_interpolation_ticks(1);
        Ok(())
    }

    /// Tells the stream where the player is now. It keeps the land around that place only, and
    /// would otherwise keep all the player has ever seen.
    fn forget_land_behind(&mut self) {
        let Some(position) = self.physics.network_position() else {
            return;
        };
        let world = self.stream.authority();
        let (session, dimension) = (world.actor_session_id(), world.current_dimension());
        let epoch = world.form_dimension_epoch();
        self.stream
            .retain_for_local_player(session, dimension, epoch, position);
    }

    /// What the interactions of one tick work with, beside themselves.
    fn scene<'a>(
        &'a mut self,
        net: &'a NetworkHandle<usize>,
        actions: &'a ActionSnapshot,
        input_mode: PlayerInputMode,
        menu_open: bool,
    ) -> (&'a mut InteractionState, TickScene<'a>) {
        let scene = TickScene {
            stream: &mut self.stream,
            collisions: &self.physics_tables,
            items: &mut self.items,
            ticker: &mut self.ticker,
            physics: &mut self.physics,
            effects: &self.effects,
            rain: self.weather.rain(),
            rotation: self.rotation,
            sequence: self.last_sequence,
            net,
            actions,
            input_mode,
            menu_open,
            now: self.sim_time,
        };
        (&mut self.interactions, scene)
    }

    pub fn flush_sub_chunk_requests(&mut self, net: &NetworkHandle<usize>) -> Result<()> {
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

    pub fn upload_pending_meshes(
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
