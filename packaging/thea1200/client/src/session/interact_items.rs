//! Using the held item in the air: eating, drinking, throwing, shooting and putting on armor.

use super::interact::{Aim, AimTarget, InteractionCue, InteractionState, TickScene};
use assets::item_use::ItemConsumption;
use gameplay::{
    block_use::block_takes_use_press,
    item_use::{
        AirUse, ArmorEquip, RiptideFacing, UseFrame, admit_on_tick,
        selection::{
            hand_needs_met, hand_projectile, riptide_use, selected_air_use_with_projectile,
        },
    },
    melee::swing_duration,
    mining::{hand_interaction_selection, verified_selection},
    movement::InteractionSample,
};
use protocol::PlayerGameMode;
use semantic_input::Action;

/// Whether the held item may be used at all, and whether its button is down.
fn use_button(scene: &TickScene<'_>) -> (bool, bool) {
    let facts = &scene.items.player.facts;
    let admitted = !scene.menu_open
        && facts
            .game_mode_capabilities()
            .is_none_or(|caps| caps.can_use_items);
    let held = scene.actions.phases[Action::Use as usize].held;
    (admitted, admitted && held)
}

/// Resolves a press, hold or release of the use button from the pose of the last finished tick.
pub(super) fn use_item(state: &mut InteractionState, scene: &mut TickScene<'_>) {
    take_server_use(state, scene);
    let net = scene.net;
    scene
        .ticker
        .send_held_release(|packets| net.send_inventory_packets(packets));
    state.synchronize_swings(scene);
    let (admitted, held) = use_button(scene);
    state.item_use.observe_gameplay_focus(!scene.menu_open);
    if admitted {
        state.item_use.observe_unordered_use_input(
            scene.actions.authority_generation,
            scene.actions.frame_sequence,
            scene.actions.phases[Action::Use as usize],
        );
    } else {
        state.item_use.observe_use_button(false);
        state.item_use.cancel_pending_input();
    }
    // A press that still has to reach the block in view waits with it, and then uses the item.
    let waits = state.blocks.press_pending() && !state.item_use.is_using();
    if state.item_use.has_work(held) && !waits {
        admit_use(state, scene, held);
    }
    publish_using(state, scene);
}

/// Follows a use that the server started or stopped, before the tick moves the player.
pub(super) fn adopt_server_use(state: &mut InteractionState, scene: &mut TickScene<'_>) {
    take_server_use(state, scene);
    if !state.item_use.has_server_using_item() || state.item_use.pending_edge() {
        return;
    }
    let Some(position) = scene.physics.network_position() else {
        return;
    };
    let sample = InteractionSample {
        tick: scene.ticker.next_tick(),
        position,
    };
    let frame = use_frame(state, scene, sample, use_button(scene).1);
    if state.item_use.resolve_server_using_item(&frame) {
        scene.ticker.mark_started_using_item(frame.tick);
    }
    publish_using(state, scene);
}

fn take_server_use(state: &mut InteractionState, scene: &mut TickScene<'_>) {
    if scene.physics.take_server_item_use_stop() {
        state.item_use.stop_for_server_control();
    }
    publish_using(state, scene);
    if let Some(using) = scene.physics.take_server_using_item() {
        state.item_use.adopt_server_using_item(Some(using));
    }
}

/// Tells movement, which slows down, about a use that started or ended here.
fn publish_using(state: &mut InteractionState, scene: &mut TickScene<'_>) {
    if let Some(using) = state.item_use.take_local_using_item() {
        scene.physics.write_local_using_item(using);
    }
}

/// Adds the sound of a bite or gulp that was due in this tick.
pub(super) fn hear_meal(state: &mut InteractionState, scene: &TickScene<'_>) {
    let Some(step) = state.item_use.take_consume_step() else {
        return;
    };
    let cues = match scene.world().item_use_profile(step.network_id).consumption {
        ItemConsumption::Eat if step.finishes => &[InteractionCue::Bite, InteractionCue::Burp][..],
        ItemConsumption::Eat => &[InteractionCue::Bite],
        ItemConsumption::Drink | ItemConsumption::Honey => &[InteractionCue::Gulp],
        ItemConsumption::Unresolved | ItemConsumption::None => &[],
    };
    state.cues.extend(cues);
}

fn admit_use(state: &mut InteractionState, scene: &mut TickScene<'_>, held: bool) {
    if scene.ticker.has_held_release() {
        return;
    }
    let Some(sample) = state.item_use.frame_sample(scene.ticker, held, true) else {
        return;
    };
    observe_armor(state, scene);
    let frame = use_frame(state, scene, sample, held);
    let completed = scene.ticker.completed_tick();
    let duration = swing_duration(scene.effects.mining_tick(sample.tick, completed).0);
    let player_id = scene.world().local_player_runtime_id();
    admit_on_tick(
        &mut state.item_use,
        &mut state.swings,
        scene.ticker,
        &frame,
        player_id,
        duration,
        |packets| scene.net.send_inventory_packets(packets),
    );
    if state.item_use.take_rocket_boost() {
        scene.physics.predict_rocket_boost(frame.tick);
    }
    if let Some(launch) = state.item_use.take_riptide_launch() {
        scene
            .ticker
            .request_riptide(scene.physics, launch.level, launch.rotation);
    }
    let player = &mut scene.items.player;
    if let Some((slot, revision, change)) = state.item_use.take_inventory_change() {
        let ledger = player.inventory.ledger_mut();
        ledger.settle_hand_change(frame.hand, slot, revision, &change);
    }
    if let Some(source) = state.item_use.take_ammunition() {
        player.inventory.ledger_mut().settle_ammunition(source);
    }
    if let Some((revision, change)) = state.item_use.take_armor_change() {
        player
            .inventory_commands()
            .settle_armor_equip(revision, &change);
    }
}

/// Offers the swap that a press on held armor makes, once the inventory can show it.
fn observe_armor(state: &mut InteractionState, scene: &mut TickScene<'_>) {
    let player = &mut scene.items.player;
    // Refreshes the permissions that the preview reads.
    player.inventory_commands();
    let ledger = player.inventory.ledger();
    let armor = verified_selection(player)
        .filter(|selection| ledger.armor_equip_slot(&selection.item).is_some());
    let equip = armor.as_ref().and_then(|selection| {
        let preview = ledger.armor_equip_preview(selection.slot, &selection.item)?;
        Some(ArmorEquip {
            slot: selection.slot,
            revision: ledger.authoritative_slot_revision(selection.slot)?,
            from: selection.item.clone(),
            armor_slot: preview.armor_slot,
            worn: preview.worn,
        })
    });
    state.item_use.observe_armor_equip(equip, armor.is_some());
}

/// The held item and the pose that one use resolves against.
fn use_frame(
    state: &InteractionState,
    scene: &TickScene<'_>,
    sample: InteractionSample,
    held: bool,
) -> UseFrame {
    let (player, world, physics) = (&scene.items.player, scene.world(), &*scene.physics);
    let (item_use, blocks) = (&state.item_use, &state.blocks);
    let creative = player.facts.player_game_mode() == Some(PlayerGameMode::Creative);
    let loaded = item_use.selected_projectile(player);
    let air_use = selected_air_use_with_projectile(player, world, loaded);
    let revision = player
        .selected_hotbar_slot()
        .and_then(|slot| player.inventory.ledger().authoritative_slot_revision(slot));
    let selection = hand_interaction_selection(player)
        .and(verified_selection(player))
        .map(|server| {
            blocks
                .inventory
                .predicted_selection(&server, revision.unwrap_or(0))
                .unwrap_or(server)
        });
    let (hand, selection, inventory_revision, air_use, main_miss) = item_use.air_selection(
        player,
        world,
        selection,
        revision,
        air_use,
        blocks.holds_off_offhand(),
    );
    let selection = blocks
        .inventory
        .air_use_selection(hand, selection, inventory_revision);
    let has = |needs| creative || hand_needs_met(player, world, needs, hand);
    let now_millis = scene.now_millis();
    UseFrame {
        main_miss,
        hand,
        // The client doesn't know where it rains, so only water counts as wet.
        riptide: riptide_use(player, world, physics.in_water(), hand),
        riptide_facing: RiptideFacing {
            rotation: scene.rotation,
            assisted: false,
        },
        tick: sample.tick,
        now_millis,
        position: sample.position,
        held,
        selection,
        air_use,
        ready: match air_use {
            Some(AirUse::Hold { needs, .. }) => has(needs),
            Some(AirUse::ServerRepeat {
                shooter: Some(_), ..
            }) => has(assets::item_use::ItemUseRequirement::Arrow),
            Some(AirUse::GlideRocket) => physics.mode() == sim::MovementMode::Gliding,
            _ => false,
        },
        creative,
        inventory_revision,
        charge_projectile: hand_projectile(player, world, creative, hand),
        press_consumed: blocks.press_pending()
            || blocks.press_consumed()
            || state.melee.press_pending()
            || state.melee.blocks_use_at(now_millis),
        target_takes_use: target_takes_use(state.aim, scene),
    }
}

/// Whether the block in view has a use of its own that a held button goes to.
fn target_takes_use(aim: Option<Aim>, scene: &TickScene<'_>) -> bool {
    let (world, collisions) = (scene.world(), scene.collisions);
    let Some(AimTarget::Block(hit)) = aim.map(|aim| aim.resolve(world, collisions, scene.items))
    else {
        return false;
    };
    let clicked = collisions.block_facts(world.network_id_mode(), hit.runtime_id);
    let pose = scene.ticker.build_action_state();
    block_takes_use_press(clicked, pose.is_some_and(|pose| pose.sneaking))
}
