//! Crosshair aiming, block breaking, melee attacks and swing animation at vanilla 20 Hz timing.

use super::items::PlayerItems;
use super::{interact_blocks, interact_items};
use actor_animation::LocalSwingProgress;
use anyhow::Result;
use assets::compiled::block_destroy::{BlockDestroyFacts, builtin_destroy_facts};
use assets::item_use::ItemConsumption;
use chunk_pipeline::WorldStream;
use client_session::NetworkHandle;
use client_world::WorldAuthority;
use gameplay::{
    block_use::BlockUseRuntime,
    interaction_authority::{FrozenBlockObservation, block_pick_in_range, pick_context},
    item_use::ItemUseRuntime,
    melee::{
        AttackEffects, AttackFrame, Crosshair, HeldBreakFrame, MeleeRuntime, PressContext,
        SwingTracker, TargetRange, admit_attack_frame, attack_event, classify_block_hit,
        pick_actor, press_admission, swing_duration, trim_actor_pick,
    },
    mining::{
        FrozenMiningFrame, FrozenMiningRay, FrozenMiningSelection, creative_reach,
        hand_interaction_selection, survival_reach,
    },
    movement::{
        LocalMovementEffectTimeline, LocalPhysicsController, MovementTicker,
        PhysicsCollisionRegistries,
    },
    survival_mining::{
        BlockBreakCue, BlockBreakingAuthority, DestroyTarget, SurvivalMiningRuntime, mining_active,
        target::{DestroyCatalog, DestroyContext, DestroyObservation, DiggerQuery},
    },
};
use pack_runtime::{
    CustomMiningFilters, DiggerFilters, DiggerMatch, custom_mining_seconds, digger_match,
};
use protocol::PlayerInputMode;
use semantic_input::{Action, ActionSnapshot};
use sim::{Aabb, BlockHit, PaletteWorld, Vec3};
use std::time::Duration;

/// What the player did that sounds at once, before the server knows of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InteractionCue {
    /// Broke the block with this number.
    Break { position: [i32; 3], block: u32 },
    /// Struck someone, which sounds like this event of a player.
    Strike(&'static str),
    /// Took a bite or a gulp.
    Consume(ItemConsumption),
}

/// One tick's view ray and ticked feet position used for reach trimming.
#[derive(Clone, Copy, Debug)]
pub struct Aim {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub position: [f32; 3],
    pub input_mode: PlayerInputMode,
}

/// The block in the crosshair.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub block: [i32; 3],
    /// The frame to draw around it. Some blocks have none.
    pub outline: Option<Aabb>,
}

/// Nearest target in reach along an `Aim` ray.
pub enum AimTarget {
    Miss,
    Actor(gameplay::melee::ActorHit),
    Block(Box<BlockHit>),
}

/// Pack-aware block destroy timing resolver.
#[derive(Default)]
pub struct PackDestroy {
    mining: CustomMiningFilters,
    digger: DiggerFilters,
}

impl PackDestroy {
    pub fn new(
        blocks: &protocol::CustomBlocks,
        items: Option<&protocol::ItemRegistryEvent>,
    ) -> Self {
        Self {
            mining: CustomMiningFilters::new(blocks),
            digger: DiggerFilters::new(items.into_iter().flat_map(|items| items.entries.iter())),
        }
    }

    pub fn replace_items(&mut self, items: &protocol::ItemRegistryEvent) {
        self.digger = self.digger.replaced(items.entries.iter());
    }
}

struct DestroyCatalogView<'a> {
    packs: &'a PackDestroy,
    collisions: &'a PhysicsCollisionRegistries,
    mode: assets::NetworkIdMode,
}

impl DestroyCatalog for DestroyCatalogView<'_> {
    fn native(&self, runtime_id: u32) -> BlockDestroyFacts {
        self.collisions
            .block_identifier(self.mode, runtime_id)
            .map_or(BlockDestroyFacts::Unresolved, builtin_destroy_facts)
    }

    fn custom_seconds(
        &self,
        mining: &protocol::CustomBlockMining,
        item: Option<&str>,
        metadata: u32,
        has_tag: &dyn Fn(&str) -> bool,
    ) -> f32 {
        custom_mining_seconds(mining, &self.packs.mining, item, metadata, has_tag)
    }

    fn digger_speed(&self, query: DiggerQuery<'_>) -> Option<i32> {
        let matched = digger_match(
            query.digger,
            &self.packs.digger,
            query.block?,
            query.states,
            query.has_tag,
        );
        match matched {
            DiggerMatch::Speed(speed) => Some(speed),
            DiggerMatch::None | DiggerMatch::Unresolved => None,
        }
    }
}

/// Borrowed world and player state passed into each 20 Hz interaction tick.
pub struct TickScene<'a> {
    pub stream: &'a mut WorldStream,
    pub collisions: &'a PhysicsCollisionRegistries,
    pub items: &'a mut PlayerItems,
    pub ticker: &'a mut MovementTicker,
    pub physics: &'a mut LocalPhysicsController,
    pub effects: &'a LocalMovementEffectTimeline,
    pub rotation: [f32; 2],
    pub sequence: u64,
    pub net: &'a NetworkHandle<usize>,
    pub actions: &'a ActionSnapshot,
    pub input_mode: PlayerInputMode,
    pub menu_open: bool,
    pub now: Duration,
}

impl TickScene<'_> {
    pub fn world(&self) -> &WorldAuthority {
        self.stream.authority()
    }

    pub fn now_millis(&self) -> u64 {
        u64::try_from(self.now.as_millis()).unwrap_or(u64::MAX)
    }

    pub fn predict_block(&mut self, position: [i32; 3], layer: u32, runtime_id: u32) -> Result<()> {
        let _ = self.stream.predict_block(position, layer, runtime_id);
        Ok(())
    }
}

/// Owns all gameplay interaction state (breaking, placing, melee, swinging) for one session.
pub struct InteractionState {
    pub melee: MeleeRuntime,
    pub mining: SurvivalMiningRuntime,
    pub swings: SwingTracker,
    pub blocks: BlockUseRuntime,
    pub item_use: ItemUseRuntime,
    pub destroy: PackDestroy,
    pub aim: Option<Aim>,
    target: Option<Target>,
    pub cues: Vec<InteractionCue>,
    /// The arm's swing at the last two ticks.
    swing: LocalSwingProgress,
    local_crack: Option<([i32; 3], f32)>,
}

impl InteractionState {
    pub fn new(destroy: PackDestroy) -> Self {
        Self {
            melee: Default::default(),
            mining: Default::default(),
            swings: Default::default(),
            blocks: Default::default(),
            item_use: Default::default(),
            destroy,
            aim: None,
            target: None,
            cues: Vec::new(),
            swing: Default::default(),
            local_crack: None,
        }
    }

    pub fn take_cues(&mut self) -> Vec<InteractionCue> {
        std::mem::take(&mut self.cues)
    }

    pub fn advance_visuals(&mut self, dt_seconds: f32) {
        if let Some((pos, _)) = self.mining.destroying_target() {
            let next = match self.local_crack {
                Some((prev, progress)) if prev == pos => (progress + dt_seconds * 0.7).min(0.95),
                _ => 0.08,
            };
            self.local_crack = Some((pos, next));
        } else {
            self.local_crack = None;
        }
    }

    /// How far the arm has swung, from 0 to 1, when `partial_tick` of the next tick has passed.
    pub fn swing_progress(&self, partial_tick: f32) -> f32 {
        self.swing.bedrock_progress(partial_tick)
    }

    /// The block in the crosshair, if one is within reach.
    pub fn target(&self) -> Option<Target> {
        self.target
    }

    /// Active block-breaking target and normalized progress (`0.0..=1.0`) if mining in survival.
    pub fn mining_crack(&self, stream: &WorldStream) -> Option<([i32; 3], f32)> {
        let snapshot = stream.block_crack_snapshot();
        if let Some((target, _)) = self.mining.destroying_target() {
            if let Some(entry) = snapshot.entries.iter().find(|e| e.position == target) {
                return Some((entry.position, entry.progress.clamp(0.0, 1.0)));
            }
            return self.local_crack;
        }
        snapshot
            .entries
            .first()
            .map(|entry| (entry.position, entry.progress.clamp(0.0, 1.0)))
    }

    pub fn suspend(&mut self) {
        self.melee.cancel();
        self.blocks.clear_press();
        self.item_use.cancel_pending_input();
        self.aim = None;
        self.target = None;
        self.local_crack = None;
    }

    pub fn start_cooldown(
        &mut self,
        world: &WorldAuthority,
        event: protocol::ItemCooldownEvent,
        tick: u64,
    ) {
        let protocol::ItemCooldownEvent { category, ticks } = event;
        if let Some(category) = world.use_cooldown_category(&category) {
            self.item_use
                .start_cooldown(client_world::ResolvedUseCooldown { category, ticks }, tick);
        }
        self.melee
            .start_cooldown(&protocol::ItemAttackCooldown { category, ticks }, tick);
    }

    /// Finds the block in the crosshair. Every frame does, so that its outline follows the camera.
    pub fn refresh_target(
        &mut self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
        physics: &LocalPhysicsController,
        rotation: [f32; 2],
        input_mode: PlayerInputMode,
    ) {
        self.target = Aim::from_physics(physics, rotation, input_mode).and_then(|aim| {
            let AimTarget::Block(hit) = aim.resolve(world, collisions, items) else {
                return None;
            };
            Some(Target {
                block: hit.block_pos,
                outline: aim.outline(world, collisions, items, &hit),
            })
        });
    }

    /// Runs what precedes the tick's movement: a drop, the use of a block or item, and the break
    /// that it finishes. Returns whether the use of an item still waits for the tick's attack.
    pub fn before_movement(
        &mut self,
        scene: &mut TickScene<'_>,
        drop: Option<bool>,
    ) -> Result<bool> {
        self.item_use.synchronize(scene.ticker.session_generation());
        self.synchronize_swings(scene);
        if let Some(whole_stack) = drop
            && !scene.menu_open
        {
            self.drop_item(scene, whole_stack)?;
        }
        interact_blocks::use_block(self, scene)?;
        // One press uses the block in view or else the held item. An attack made with it
        // resolves first and may hold it off.
        let waits =
            scene.actions.phases[Action::Attack as usize].pressed || self.melee.press_pending();
        if !waits {
            interact_items::use_item(self, scene);
        }
        interact_items::adopt_server_use(self, scene);
        self.finish_held_break(scene)?;
        Ok(waits)
    }

    fn drop_item(&mut self, scene: &mut TickScene<'_>, whole_stack: bool) -> Result<()> {
        if !scene.items.throw_selected(whole_stack) {
            return Ok(());
        }
        scene.items.flush(scene.net, scene.now_millis())?;
        let Some(pose) = scene.ticker.build_action_state() else {
            return Ok(());
        };
        let tick = pose.tick.saturating_add(1);
        let completed = scene.ticker.completed_tick();
        let effects = scene.effects.mining_tick(tick, completed).0;
        if self.swings.try_swing_before_tick(tick, effects) {
            // A lost swing is only animation, so a full queue does not retry it.
            let _ = scene.net.send_inventory_packet(protocol::swing_arm_packet(
                scene.world().local_player_runtime_id(),
                protocol::SwingSource::DropItem,
            ));
        }
        Ok(())
    }

    /// Runs attack and mining actions tied to the current physics tick.
    pub fn attack(&mut self, scene: &mut TickScene<'_>) -> Result<()> {
        self.synchronize_swings(scene);
        self.melee
            .synchronize(scene.ticker.interaction_authority_identity());
        self.melee
            .observe_item_use_delay(self.item_use.rearm_millis());

        let mut attack = self.press(scene);
        let held = self.mines(scene);
        let can_mine = mining_active(
            scene.items.player.facts.game_mode_capabilities(),
            !scene.menu_open,
            true,
        );
        let wants_target =
            can_mine && !self.melee.actor_in_front() && (held || self.melee.press_pending());
        let block_press = matches!(attack, Some((Crosshair::Block, _)));
        let aim = if attack.is_some() {
            self.aim
        } else {
            Aim::from_physics(scene.physics, scene.rotation, scene.input_mode)
        };
        let observed = aim
            .filter(|_| wants_target || block_press)
            .and_then(|aim| self.observe_destroy(scene, &aim));
        let mut target: Option<DestroyTarget> = None;
        match observed {
            Some(DestroyObservation::Refused(refused)) => {
                if let Some((_, press)) = &mut attack {
                    press.refused_destroy = Some(refused);
                }
            }
            Some(DestroyObservation::Target(found)) if wants_target => target = Some(found),
            _ => {}
        }

        let authority = Self::breaking_authority(scene);
        let now_millis = scene.now_millis();
        let local_runtime_id = scene.world().local_player_runtime_id();
        let mut broken = Vec::new();
        let completed = scene.ticker.completed_tick();
        let effects = scene.effects;
        let inventory = &mut scene.items.player.inventory;
        let admitted = admit_attack_frame(
            &mut self.melee,
            &mut self.mining,
            &mut self.swings,
            scene.ticker,
            AttackFrame {
                attack,
                mining_target: target.as_ref(),
                attack_held: held,
                allow_mining_start: true,
                authority,
                now_millis,
                local_runtime_id,
            },
            AttackEffects {
                send: |packets| scene.net.send_inventory_packets(packets),
                swing_duration: |tick| swing_duration(effects.mining_tick(tick, completed).0),
                request_id: |slot, damage| {
                    inventory.ledger_mut().begin_mining_request(slot, damage)
                },
                predict_break: |position| broken.push(position),
            },
        );
        if !admitted.mining.is_empty() {
            admitted.mining.settle_inventory(inventory.ledger_mut());
        }
        if let Some(hit) = admitted.actor_attack {
            let target = scene.world().actor(hit.runtime_id);
            let event = attack_event(Some(scene.physics), effects.melee_effects(), target);
            self.cues.push(InteractionCue::Strike(event));
        }
        let air = scene.stream.air_block_id();
        for position in broken {
            scene.predict_block(position, 0, air)?;
        }
        Ok(())
    }

    /// Uses the item whose press `before_movement` left waiting for the attack.
    pub fn use_waiting_item(&mut self, scene: &mut TickScene<'_>) {
        interact_items::use_item(self, scene);
    }

    /// Keeps the tick's swing for drawing and its view for the presses of the next tick.
    pub fn finish(&mut self, scene: &TickScene<'_>) {
        let breaks = self.mining.take_break_cues();
        self.cues.extend(breaks.into_iter().map(
            |BlockBreakCue::Break {
                 position,
                 block_runtime_id,
             }| InteractionCue::Break {
                position,
                block: block_runtime_id as u32,
            },
        ));
        if let Some(step) = self.item_use.take_consume_step() {
            let item = scene.world().item_use_profile(step.network_id);
            self.cues.push(InteractionCue::Consume(item.consumption));
        }
        self.swing = self
            .swings
            .published_progress(scene.ticker.completed_tick());
        self.aim = Aim::from_physics(scene.physics, scene.rotation, scene.input_mode);
    }

    pub(super) fn vetoed(&self, scene: &TickScene<'_>) -> bool {
        self.item_use
            .vetoes_build_action(&scene.items.player, Some(scene.world()))
    }

    pub(super) fn synchronize_swings(&mut self, scene: &TickScene<'_>) {
        self.swings.sync_ticks(
            scene.ticker.interaction_authority_identity(),
            scene.ticker.completed_tick(),
            scene.effects,
        );
    }

    fn breaking_authority(scene: &TickScene<'_>) -> BlockBreakingAuthority {
        scene
            .items
            .player
            .facts
            .server_authoritative_block_breaking()
            .map_or(
                BlockBreakingAuthority::Server,
                BlockBreakingAuthority::from_negotiation,
            )
    }

    fn observe_destroy(&self, scene: &TickScene<'_>, aim: &Aim) -> Option<DestroyObservation> {
        let selection = hand_interaction_selection(&scene.items.player)?;
        let observed = aim.observe_block(scene, selection)?;
        DestroyContext {
            world: scene.world(),
            collisions: scene.collisions,
            player: &scene.items.player,
            catalog: &DestroyCatalogView {
                packs: &self.destroy,
                collisions: scene.collisions,
                mode: scene.world().network_id_mode(),
            },
            effects: scene.effects.mining_effects(),
            mode: Some(scene.physics.mode()),
        }
        .observe(observed)
    }

    fn mines(&self, scene: &TickScene<'_>) -> bool {
        mining_active(
            scene.items.player.facts.game_mode_capabilities(),
            !scene.menu_open,
            true,
        ) && scene.actions.phases[Action::Attack as usize].held
            && !self.vetoed(scene)
    }

    fn finish_held_break(&mut self, scene: &mut TickScene<'_>) -> Result<()> {
        if !self.mines(scene)
            || self.melee.actor_in_front()
            || scene.actions.phases[Action::Attack as usize].pressed
        {
            return Ok(());
        }
        let Some(aim) = Aim::from_physics(scene.physics, scene.rotation, scene.input_mode) else {
            return Ok(());
        };
        let Some(DestroyObservation::Target(target)) = self.observe_destroy(scene, &aim) else {
            return Ok(());
        };
        let broken = gameplay::melee::predict_held_break(
            &mut self.melee,
            &mut self.mining,
            scene.ticker,
            HeldBreakFrame {
                mining_target: &target,
                allow_mining_start: true,
                authority: Self::breaking_authority(scene),
                now_millis: scene.now_millis(),
                on_ground: scene.physics.state().is_some_and(|state| state.on_ground),
            },
        );
        if let Some(position) = broken {
            let air = scene.stream.air_block_id();
            scene.predict_block(position, 0, air)?;
        }
        Ok(())
    }

    fn press(&mut self, scene: &TickScene<'_>) -> Option<(Crosshair, PressContext)> {
        let phase = scene.actions.phases[Action::Attack as usize];
        let facts = &scene.items.player.facts;
        let now_millis = scene.now_millis();
        if press_admission(
            !scene.menu_open,
            facts.player_game_mode(),
            self.vetoed(scene),
        )
        .is_err()
        {
            self.melee.cancel();
            return None;
        }
        let pending = self.melee.observe_input(phase.pressed, phase.held);
        if !scene.ticker.accepts_block_interactions() {
            self.melee.defer(now_millis);
            return None;
        }
        if !pending {
            self.melee.cancel();
            return None;
        }
        let Some(aim) = &self.aim else {
            self.melee.defer(now_millis);
            return None;
        };
        let crosshair = match aim.resolve(scene.world(), scene.collisions, scene.items) {
            AimTarget::Miss => Crosshair::Miss,
            AimTarget::Actor(hit) => Crosshair::Actor(hit),
            AimTarget::Block(_) => Crosshair::Block,
        };
        let crosshair = self.melee.observe_attack_target(crosshair, false);
        if scene.ticker.has_held_release() {
            return None;
        }
        let selection = hand_interaction_selection(&scene.items.player)?;
        let sample = self.melee.between_ticks_press(scene.ticker).or_else(|| {
            self.melee.press_sample(
                crosshair,
                scene.ticker,
                scene.effects.recent_tick_count(),
                now_millis,
            )
        })?;
        let press = PressContext {
            refused_destroy: None,
            actor_life: match crosshair {
                Crosshair::Actor(hit) => scene
                    .world()
                    .actor(hit.runtime_id)
                    .map(|actor| actor.life().life),
                _ => None,
            },
            tick: sample.tick,
            player_position: sample.position,
            input_mode: scene.input_mode,
            local_runtime_id: scene.world().local_player_runtime_id(),
            selection: Some(selection),
            swing_duration: swing_duration(
                scene
                    .effects
                    .mining_tick(sample.tick, scene.ticker.completed_tick())
                    .0,
            ),
            now_millis,
            creative: facts.player_game_mode() == Some(protocol::PlayerGameMode::Creative),
            item_attack: None,
            attack_cooldown: None,
        };
        Some((crosshair, press))
    }
}

impl Aim {
    pub fn from_physics(
        physics: &LocalPhysicsController,
        rotation: [f32; 2],
        input_mode: PlayerInputMode,
    ) -> Option<Self> {
        let direction = sim::view_direction(rotation[0], rotation[1]);
        Some(Self {
            origin: physics.render_eye_position()?,
            direction: [direction.x as f32, direction.y as f32, direction.z as f32],
            position: physics.network_position()?,
            input_mode,
        })
    }

    pub fn reach(&self, items: &PlayerItems) -> f64 {
        let caps = items.player.facts.game_mode_capabilities();
        if caps.is_some_and(|caps| caps.creative_reach) {
            creative_reach(self.input_mode)
        } else {
            survival_reach(self.input_mode)
        }
    }

    fn cast<T>(
        &self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
        liquids: bool,
        query: impl FnOnce(&PaletteWorld<'_>, [Vec3; 2]) -> Result<Option<T>, sim::WorldQueryError>,
    ) -> Option<T> {
        let dimension = world.current_dimension();
        let mut context = pick_context(
            world,
            collisions,
            items.player.facts.player_game_mode(),
            items
                .player
                .selected_stack()
                .map(|stack| stack.block_runtime_id),
        );
        context.liquids = liquids;
        let overlays = world.decode_ids(dimension);
        let palette = PaletteWorld::new(
            world.terrain(),
            collisions.registry(world.network_id_mode()),
            dimension,
            context,
        )
        .with_cell_overlays(&overlays);
        let wide = |v: [f32; 3]| Vec3::new(v[0].into(), v[1].into(), v[2].into());
        query(&palette, [wide(self.origin), wide(self.direction)])
            .ok()
            .flatten()
    }

    pub fn block(
        &self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
        reach: f64,
        liquids: bool,
    ) -> Option<BlockHit> {
        self.cast(
            world,
            collisions,
            items,
            liquids,
            |palette, [origin, direction]| {
                palette.block_interaction_ray_current(origin, direction, reach)
            },
        )
    }

    pub fn resolve(
        &self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
    ) -> AimTarget {
        let reach = self.reach(items);
        let range =
            TargetRange::for_player(items.player.facts.game_mode_capabilities(), self.input_mode);
        let actor = pick_actor(
            world.pick_candidates().filter(|actor| !actor.life().dead),
            self.origin,
            self.direction,
            reach,
        );
        let block = self.block(world, collisions, items, reach, false);
        let crosshair = classify_block_hit(actor, self.origin, block.as_ref(), range);
        match trim_actor_pick(crosshair, self.position, reach) {
            Crosshair::Actor(hit) => AimTarget::Actor(hit),
            Crosshair::Block => block
                .filter(|hit| block_pick_in_range(hit.block_pos, self.position, reach))
                .map_or(AimTarget::Miss, |hit| AimTarget::Block(Box::new(hit))),
            Crosshair::Miss => AimTarget::Miss,
        }
    }

    /// The box that frames the block of `hit`. Some blocks have none.
    fn outline(
        &self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
        hit: &BlockHit,
    ) -> Option<Aabb> {
        let game_mode = items.player.facts.player_game_mode();
        if !collisions.selection_overlay_visible(world.network_id_mode(), hit.runtime_id, game_mode)
        {
            return None;
        }
        match hit.overlay {
            Some(overlay) => Some(overlay.outline),
            None => self.cast(world, collisions, items, false, |palette, _| {
                palette.block_outline(hit.block_pos, hit.runtime_id)
            }),
        }
    }

    pub fn ledge(
        &self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
        liquids: bool,
    ) -> Option<BlockHit> {
        let reach = self.reach(items);
        self.cast(
            world,
            collisions,
            items,
            liquids,
            |palette, [origin, direction]| {
                palette.block_use_miss_support_current(origin, direction)
            },
        )
        .filter(|hit| block_pick_in_range(hit.block_pos, self.position, reach))
    }

    pub fn liquid(
        &self,
        world: &WorldAuthority,
        collisions: &PhysicsCollisionRegistries,
        items: &PlayerItems,
    ) -> Option<BlockHit> {
        let reach = self.reach(items);
        match self.block(world, collisions, items, reach, true) {
            Some(hit) => block_pick_in_range(hit.block_pos, self.position, reach).then_some(hit),
            None => self.ledge(world, collisions, items, true),
        }
    }

    pub fn observe_block(
        &self,
        scene: &TickScene<'_>,
        selection: FrozenMiningSelection,
    ) -> Option<FrozenBlockObservation> {
        let reach = self.reach(scene.items);
        let hit = self.block(scene.world(), scene.collisions, scene.items, reach, false)?;
        let observed = self.freeze(scene, selection, hit);
        observed
            .in_pick_range(self.position, reach)
            .then_some(observed)
    }

    pub fn freeze(
        &self,
        scene: &TickScene<'_>,
        selection: FrozenMiningSelection,
        hit: BlockHit,
    ) -> FrozenBlockObservation {
        let (session_generation, position_authority_generation) =
            scene.ticker.interaction_authority_identity();
        FrozenBlockObservation {
            frame: FrozenMiningFrame {
                session_generation,
                position_authority_generation,
                input_authority_generation: scene.actions.authority_generation,
                input_frame_sequence: scene.actions.frame_sequence,
                fifo_sequence: protocol::identity::FifoSequence::new(scene.sequence),
                physics_tick: simulation_clock::PhysicsTick::new(scene.ticker.completed_tick()),
                pose_generation: Default::default(),
            },
            ray: FrozenMiningRay {
                origin: self.origin,
                direction: self.direction,
                freeform: false,
                movement_world_identity: hit.identity.clone(),
                world_identity: hit.identity.clone(),
            },
            reach: self.reach(scene.items),
            input_mode: self.input_mode,
            selection,
            target: hit.into(),
        }
    }
}

#[cfg(test)]
#[path = "interact_tests.rs"]
mod tests;
