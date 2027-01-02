//! Block placement, interactive block toggling and actor right-click use.

use super::interact::{AimTarget, InteractionCue, InteractionState, TickScene};
use anyhow::{Result, bail};
use gameplay::{
    block_use::{
        LocalUse, MainMiss, PlacementTarget, RepeatClock, UseFacts, UsePlan, UsePose, UseScene,
        held_placement_block, item_seed, use_packets,
    },
    interaction_authority::FrozenBlockObservation,
    melee::ActorHit,
    mining::{FrozenMiningSelection, hand_interaction_selection, verified_selection},
    movement::UnsentSampleView,
};
use protocol::{BatchSendError, ItemUseTrigger};
use semantic_input::Action;
use sim::PaletteWorld;

const PRESS: ItemUseTrigger = ItemUseTrigger::PlayerInput;

struct Press {
    state: UnsentSampleView,
    clock: RepeatClock,
}

impl Press {
    fn tick(&self) -> u64 {
        self.state.tick.saturating_add(1)
    }
}

fn use_selection(scene: &TickScene<'_>) -> Option<FrozenMiningSelection> {
    let player = &scene.items.player;
    hand_interaction_selection(player).and(verified_selection(player))
}

pub(super) fn use_block(state: &mut InteractionState, scene: &mut TickScene<'_>) -> Result<()> {
    let phase = scene.actions.phases[Action::Use as usize];
    let attack = scene.actions.phases[Action::Attack as usize];
    state
        .blocks
        .synchronize(scene.ticker.interaction_authority_identity());
    if phase.pressed {
        state.blocks.forget_press_resolution();
    }
    let facts = &scene.items.player.facts;
    let mode = facts.player_game_mode();
    let usable = !scene.menu_open
        && facts
            .game_mode_capabilities()
            .is_some_and(|caps| caps.can_use_blocks());
    if !usable {
        state.blocks.clear_press();
        stop_use(state, scene, false)?;
        return Ok(());
    }
    let vetoed = state.vetoed(scene);
    let pressed = phase.pressed && !vetoed;
    if attack.held {
        state.blocks.clear_press();
    }
    let ends_use = state.blocks.last_success_destination().is_some()
        && (attack.held || pressed || !phase.held);
    if (state.blocks.stopping() || ends_use) && !stop_use(state, scene, pressed && !attack.held)? {
        return Ok(());
    }
    let ready = scene.ticker.accepts_block_interactions();
    if !state
        .blocks
        .observe_use(phase.held, pressed, attack.held, ready)
    {
        return Ok(());
    }
    if vetoed || attack.pressed || state.melee.press_pending() {
        if vetoed {
            state.blocks.clear_press();
        }
        return Ok(());
    }
    let (Some(selection), Some(sample), Some(aim)) = (
        use_selection(scene),
        scene.ticker.build_action_state(),
        state.aim,
    ) else {
        return Ok(());
    };
    state.blocks.selection_changed(&selection);
    if holds_off(state, scene, true) {
        return Ok(());
    }
    let press = Press {
        state: sample,
        clock: RepeatClock::for_state(scene.now, &sample, mode),
    };
    let held_repeat = !pressed && phase.held;
    if state
        .blocks
        .due(held_repeat, press.tick(), press.clock)
        .is_none()
    {
        return Ok(());
    }
    let hit = match aim.resolve(scene.world(), scene.collisions, scene.items) {
        AimTarget::Actor(_) if holds_off(state, scene, false) => return Ok(()),
        AimTarget::Actor(hit) => return use_actor(state, scene, &press, selection, hit),
        AimTarget::Block(hit) => Some(*hit),
        AimTarget::Miss => aim.ledge(scene.world(), scene.collisions, scene.items, false),
    };
    let freeze = |hit| aim.freeze(scene, selection.clone(), hit);
    let targets = state.blocks.inventory.use_targets(
        &scene.items.player,
        (scene.world(), scene.collisions),
        &selection,
        hit.map(freeze),
        || {
            aim.liquid(scene.world(), scene.collisions, scene.items)
                .map(freeze)
        },
        |clicked| takes_use(scene, &press, &selection, clicked),
    );
    match targets {
        Some(targets) => click_block(state, scene, &press, targets),
        None => {
            if !holds_off(state, scene, false) {
                record(state, &press, LocalUse::Nothing, false);
            }
            Ok(())
        }
    }
}

/// Drops a press made too soon after an attack. Hitting an actor holds off every use but the
/// placing of a block.
fn holds_off(state: &mut InteractionState, scene: &TickScene<'_>, places_block: bool) -> bool {
    let now = scene.now_millis();
    let held_off = if places_block {
        state.melee.blocks_placement_at(now)
    } else {
        state.melee.blocks_use_at(now)
    };
    if held_off {
        state.blocks.clear_press();
    }
    held_off
}

fn record(state: &mut InteractionState, press: &Press, outcome: LocalUse, takes_press: bool) {
    state.blocks.record(
        PRESS,
        press.clock.now,
        press.tick(),
        outcome,
        takes_press,
        press.clock,
    );
}

fn stop_use(state: &mut InteractionState, scene: &TickScene<'_>, repress: bool) -> Result<bool> {
    let packets = state
        .blocks
        .stop_packets(scene.world().local_player_runtime_id(), repress);
    let admitted = match scene.net.send_inventory_packets(packets) {
        Ok(()) => true,
        Err(BatchSendError::Full) => false,
        Err(error) => bail!("{error:?}"),
    };
    Ok(state.blocks.admit_stop(admitted))
}

fn use_actor(
    state: &mut InteractionState,
    scene: &mut TickScene<'_>,
    press: &Press,
    selection: FrozenMiningSelection,
    hit: ActorHit,
) -> Result<()> {
    let Some(actor) = scene.world().actor(hit.runtime_id) else {
        return Ok(());
    };
    let (hand, selected_item, decision) = gameplay::item_use::selection::actor_selection(
        &scene.items.player,
        scene.world(),
        actor,
        &selection,
    );
    let packet = protocol::use_actor_packet_in_hand(
        protocol::ActorUseRequest {
            actor_runtime_id: hit.runtime_id,
            action: protocol::ActorUseAction::Interact,
            selected_slot: selection.slot,
            selected_item,
            player_position: press.state.position,
            hit_position: hit.point,
        },
        hand,
    )
    .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    match scene.net.send_inventory_packets(vec![packet]) {
        Ok(()) => {
            scene.stream.commit_actor_use(decision);
            let outcome = decision.outcome;
            record(
                state,
                press,
                LocalUse::for_actor(outcome),
                outcome.takes_press(),
            );
        }
        Err(BatchSendError::Full) => {}
        Err(error) => bail!("{error:?}"),
    }
    Ok(())
}

fn click_block(
    state: &mut InteractionState,
    scene: &mut TickScene<'_>,
    press: &Press,
    targets: gameplay::block_use::UseTargets,
) -> Result<()> {
    let Some(offhand_hit) = targets.for_offhand().cloned() else {
        return Ok(());
    };
    let server = offhand_hit.selection.clone();
    let revision = scene
        .items
        .player
        .inventory
        .ledger()
        .authoritative_slot_revision(server.slot)
        .unwrap_or(0);
    let main = state.blocks.inventory.selection(&server, revision);
    let planned = match targets.primary {
        Some(mut observed) => {
            observed.selection = main.clone();
            let Some(plan) = plan_use(state, scene, press, &observed) else {
                return Ok(());
            };
            Some((observed, plan))
        }
        None => None,
    };
    let secondary = match &planned {
        Some((_, plan)) => plan.fallback_hand(&scene.items.player, scene.world(), &main),
        None => gameplay::item_use::selection::fallback_selection(
            &scene.items.player,
            scene.world(),
            &main,
        ),
    };
    let fallback = secondary.and_then(|(secondary, epoch)| {
        let mut observed = offhand_hit;
        observed.selection = state.blocks.inventory.offhand_selection(&secondary, epoch);
        let plan = plan_use(state, scene, press, &observed)?;
        plan.handles_press()
            .then_some((observed, plan, secondary, epoch))
    });
    let (observed, plan, server, revision, hand, main_miss) = match (fallback, planned) {
        (Some((observed, plan, server, revision)), planned) => {
            let miss = match planned {
                Some((hit, _)) => {
                    let Some(id) = scene.world().block_network_id(hit.target.runtime_id) else {
                        return Ok(());
                    };
                    MainMiss::Block(Box::new(hit), id)
                }
                None => MainMiss::Air(main),
            };
            (
                observed,
                plan,
                server,
                revision,
                protocol::ItemUseHand::Offhand,
                Some(miss),
            )
        }
        (None, Some((observed, plan))) => (
            observed,
            plan,
            server,
            revision,
            protocol::ItemUseHand::Mainhand,
            None,
        ),
        (None, None) => {
            if !holds_off(state, scene, false) {
                record(state, press, LocalUse::Nothing, false);
            }
            return Ok(());
        }
    };
    if holds_off(state, scene, plan.places_block()) {
        return Ok(());
    }
    let change = if plan.outcome == LocalUse::Place && press.clock.survival {
        let Some(request) = protocol::next_legacy_request_id() else {
            return Ok(());
        };
        plan.slot_change(
            &state.blocks.inventory,
            scene.world(),
            &observed.selection,
            request,
        )
    } else {
        None
    };
    let Some(wire_block) = scene.world().block_network_id(observed.target.runtime_id) else {
        return Ok(());
    };
    let tick = press.tick();
    let target = PlacementTarget {
        position: observed.target.position,
        face: observed.target.face,
    };
    if !state
        .blocks
        .may_attempt(tick, plan.outcome, target, &state.swings)
    {
        return Ok(());
    }
    let before = state.swings.clone();
    let effects = scene
        .effects
        .mining_tick(tick, scene.ticker.completed_tick())
        .0;
    let start = state
        .blocks
        .last_success_destination()
        .is_none()
        .then_some(plan.destination);
    let packets = use_packets(
        (&observed, wire_block),
        main_miss.as_ref(),
        press.state.position,
        PRESS,
        plan.outcome,
        start,
        change.clone(),
        scene.world().local_player_runtime_id(),
        |tick| state.swings.try_swing_before_tick(tick, effects),
        tick,
    );
    if packets.is_empty() {
        return Ok(());
    }
    let result = scene.net.send_inventory_packets(packets);
    if result == Err(BatchSendError::Closed) {
        bail!("network worker stopped");
    }
    if !state.blocks.admit(
        PRESS,
        press.clock.now,
        tick,
        plan.outcome,
        plan.takes_press,
        press.clock,
        result.is_ok(),
    ) {
        state.blocks.refuse_transport(tick, plan.outcome, true);
        let attempted = std::mem::replace(&mut state.swings, before);
        state.swings.defer_unadmitted_attempt(&attempted);
        return Ok(());
    }
    if plan.outcome == LocalUse::Place {
        state.cues.push(InteractionCue::BlockPlace);
    }
    if plan.server_decides {
        state.blocks.leave_press_to_server();
    }
    state.blocks.intention.record(
        false,
        plan.destination,
        plan.outcome,
        plan.has_build_intention(scene.collisions, scene.world().network_id_mode()),
        press.state.sneaking,
        observed.target.hit_world,
    );
    let profile = scene
        .world()
        .item_use_profile(observed.selection.item.network_id());
    if plan.outcome == LocalUse::UseItem
        && state.item_use.start_use_on(
            hand,
            observed.selection.clone(),
            profile.ticks.unwrap_or_default(),
            profile.movement,
            tick,
        )
    {
        scene.ticker.mark_started_using_item(tick);
    }
    if plan.starts_cooldown(change.as_ref())
        && let Some(cooldown) = profile.cooldown
    {
        state.item_use.start_cooldown(cooldown, tick);
    }
    if let Some(change) = change {
        scene
            .items
            .player
            .inventory
            .ledger_mut()
            .settle_hand_change(hand, server.slot, revision, &change);
        state
            .blocks
            .inventory
            .commit_hand(hand, server, revision, change);
    }
    for (position, layer, block) in plan.cells.into_iter().flatten() {
        scene.predict_block(position, layer, block)?;
    }
    Ok(())
}

fn plan_use(
    state: &InteractionState,
    scene: &TickScene<'_>,
    press: &Press,
    observed: &FrozenBlockObservation,
) -> Option<UsePlan> {
    let world = scene.world();
    let player = &scene.items.player;
    let item = &observed.selection.item;
    let ready = world
        .item_use_profile(item.network_id())
        .cooldown
        .is_none_or(|cooldown| state.item_use.cooldown_ready(cooldown, press.tick()));
    let seed = item_seed(player, item);
    let facts = UseFacts::for_press(
        player,
        item,
        UsePose {
            position: press.state.position,
            sneaking: press.state.sneaking,
            sneak_profile: scene.physics.sneak_profile(),
        },
        scene.rotation,
        ready,
        seed,
    )?;
    let palette = PaletteWorld::new(
        world.terrain(),
        scene.collisions.registry(world.network_id_mode()),
        world.current_dimension(),
        Default::default(),
    );
    UseScene {
        world,
        collisions: scene.collisions,
        palette: &palette,
    }
    .plan(observed, &facts)
}

fn takes_use(
    scene: &TickScene<'_>,
    press: &Press,
    selection: &FrozenMiningSelection,
    clicked: u32,
) -> bool {
    let (world, collisions) = (scene.world(), scene.collisions);
    let mode = world.network_id_mode();
    let held = held_placement_block(world, collisions, &selection.item)
        .map(|block| collisions.block_facts(mode, block));
    let facts = &scene.items.player.facts;
    facts.game_mode_capabilities().is_some_and(|caps| {
        LocalUse::block_takes_use(
            &selection.item,
            collisions.block_facts(mode, clicked),
            collisions.block_canonical_state(mode, clicked),
            held.unwrap_or_default(),
            press.state.sneaking,
            &caps,
        )
    })
}
