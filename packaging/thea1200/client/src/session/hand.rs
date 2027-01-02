//! What the player's hand does.

use super::items::PlayerItems;
use super::objects::{HAND_VISUALS, HandView, ItemLook};
use super::world_state::ActiveWorld;
use actor_animation::{EquipAnimation, StackVariant};
use assets::item_use::ItemUseAnimation;
use gameplay::item_use::selection::consume_ticks;
use glam::Vec2;
use inventory::held_animation_frame;
use render_model::equipment::FirstPersonHand;
use std::sync::Arc;

/// Moves the arm one tick toward the selected stack.
pub fn tick(arm: &mut EquipAnimation, items: &PlayerItems) {
    let ledger = items.player.inventory.ledger();
    let stack = items.player.selected_stack();
    let item = stack.and_then(|stack| ledger.negotiated_item_entry(stack.network_id));
    let variant = stack.map(|stack| StackVariant {
        metadata: stack.metadata,
        block_runtime_id: stack.block_runtime_id,
        nbt_digest: stack.nbt_digest,
    });
    arm.tick(
        item.map(|item| &item.identifier),
        variant.unwrap_or_default(),
        items.selected_slot(),
        HAND_VISUALS,
    );
}

/// The hand `partial_tick` of the way to the next tick, in a window `aspect` times as wide as it
/// is high.
pub fn view(world: &ActiveWorld, partial_tick: f32, aspect: f32) -> HandView {
    let (player, authority) = (&world.items.player, world.stream.authority());
    let interactions = &world.interactions;
    let elapsed = interactions
        .item_use
        .active_timing()
        .map(|(start, _)| world.ticker.completed_tick().saturating_sub(start) as u32);
    let consume = elapsed.zip(consume_ticks(player, authority));
    HandView {
        item: world.arm.shown().map(|(identifier, variant)| {
            ItemLook {
                identifier: Arc::clone(identifier),
                metadata: variant.metadata,
                block_runtime_id: variant.block_runtime_id,
            }
            .drawn(drawn_frame(world, elapsed))
        }),
        pose: FirstPersonHand {
            swing: interactions.swing_progress(partial_tick),
            equip: world.arm.height(partial_tick),
            consume: consume.map(|(elapsed, ticks)| {
                let ticks = ticks as f32;
                ((elapsed as f32 + partial_tick).min(ticks), ticks)
            }),
            aspect,
        },
        sway: Vec2::new(
            world.walk_bob.sin() * 0.025,
            -(world.walk_bob * 2.0).sin().abs() * 0.022,
        ),
    }
}

/// How far the selected bow or crossbow is drawn, `elapsed` ticks into its use.
fn drawn_frame(world: &ActiveWorld, elapsed: Option<u32>) -> u32 {
    let (player, authority) = (&world.items.player, world.stream.authority());
    let Some(stack) = player.selected_stack() else {
        return 0;
    };
    let facts = authority.item_use_profile(stack.network_id);
    let loaded = match facts.animation {
        ItemUseAnimation::Crossbow => world
            .interactions
            .item_use
            .selected_projectile(player)
            .unwrap_or_else(|| {
                Some(
                    authority
                        .canonical_item_stack(stack)?
                        .charged_projectile_role,
                )
            }),
        _ => None,
    };
    let ticks = facts.ticks.unwrap_or_default();
    held_animation_frame(facts.animation, elapsed, ticks, loaded, false)
}
