//! Retained held-stack identity and its lowering and raising transition.
use super::*;
use render_api::CombatVisuals;

// Vanilla held-item tick: ±0.4 clamp and cached
// stack replacement at height <= 0.1.
const ARM_HEIGHT_STEP: f32 = 0.4;
const ARM_SWAP_HEIGHT: f32 = 0.1;

/// One worn armor stack as the armor queries read it.
#[derive(Clone, Debug)]
pub struct WornArmor {
    pub item: Arc<str>,
    pub fact: assets::facts::ItemFact,
    pub dye_rgb: Option<u32>,
}

/// Items in the slots only their owner's client knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlotItems {
    /// Helmet, chestplate, leggings, boots, body.
    pub armor: [Option<Arc<str>>; 5],
    pub hotbar: [Option<Arc<str>>; 9],
    pub inventory: [Option<Arc<str>>; 27],
}

impl ActorTickContext {
    /// Local inventory slots take precedence over replicated equipment, including empty slots.
    pub(crate) fn worn_item(&self, slot: usize) -> Option<&str> {
        match &self.slot_items {
            Some(items) => items.armor[slot].as_deref(),
            None => self.armor[slot].as_ref().map(|armor| armor.item.as_ref()),
        }
        .filter(|item| !item.is_empty() && *item != assets::facts::block::AIR_IDENTIFIER)
    }
}

/// Items whose tag changes still dip in latest Bedrock. Maps and firework stars there compare only
/// their map id and colours, a narrower check than the whole tag digest used here.
const TAG_COMPARED_ITEMS: [&str; 3] = [
    assets::gui_item::SHIELD_IDENTIFIER,
    assets::facts::FILLED_MAP_IDENTIFIER,
    assets::facts::FIREWORK_STAR_IDENTIFIER,
];

/// A held stack's data value, block and tags. Its count and network instance never re-equip it.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct StackVariant {
    pub metadata: u32,
    pub block_runtime_id: i32,
    pub nbt_digest: [u8; 32],
}

impl From<&assets::ItemStackIdentity> for StackVariant {
    fn from(identity: &assets::ItemStackIdentity) -> Self {
        Self {
            metadata: identity.metadata,
            block_runtime_id: identity.block_runtime_id,
            nbt_digest: identity.nbt_digest,
        }
    }
}

/// The identifier, stack facts and hotbar slot a hand has finished equipping.
pub(crate) type EquippedStack = (Option<Arc<str>>, StackVariant, u8);

/// Moves the arm one tick toward `requested`, swapping `equipped` at the bottom of a dip, or at
/// once when [`dips`] says the change needs none.
pub(super) fn advance_height(
    equipped: &mut EquippedStack,
    requested: (&Option<Arc<str>>, StackVariant, u8),
    previous_height: f32,
    visuals: CombatVisuals,
) -> f32 {
    let dipping = dips(equipped, requested, visuals);
    let target = if dipping { 0.0 } else { 1.0 };
    let height =
        previous_height + (target - previous_height).clamp(-ARM_HEIGHT_STEP, ARM_HEIGHT_STEP);
    let (identifier, variant, slot) = requested;
    if !dipping {
        (equipped.1, equipped.2) = (variant, slot);
    } else if height <= ARM_SWAP_HEIGHT {
        *equipped = (identifier.clone(), variant, slot);
    }
    height
}

/// Whether the change lowers the arm. Bedrock 1.12 dips on any data, block or tag change, so
/// durability loss dips; latest Bedrock dips on a new item, data value or hotbar slot instead.
fn dips(
    (equipped, variant, slot): &EquippedStack,
    (requested, next, next_slot): (&Option<Arc<str>>, StackVariant, u8),
    visuals: CombatVisuals,
) -> bool {
    if equipped != requested {
        return true;
    }
    let Some(identifier) = requested.as_deref() else {
        return false;
    };
    match visuals {
        CombatVisuals::Legacy112 => *variant != next,
        CombatVisuals::Modern => {
            *slot != next_slot
                || variant.metadata != next.metadata
                || (TAG_COMPARED_ITEMS.contains(&identifier)
                    && variant.nbt_digest != next.nbt_digest)
        }
    }
}

/// The equip transition of a single hand, for a client that draws it without an actor store.
#[derive(Clone, Debug)]
pub struct EquipAnimation {
    shown: EquippedStack,
    /// Arm heights before and after the last tick.
    heights: [f32; 2],
}

impl Default for EquipAnimation {
    fn default() -> Self {
        Self {
            shown: EquippedStack::default(),
            heights: [1.0; 2],
        }
    }
}

impl EquipAnimation {
    /// Moves one tick toward the stack in hotbar `slot`, whose `identifier` is `None` when empty.
    pub fn tick(
        &mut self,
        identifier: Option<&Arc<str>>,
        variant: StackVariant,
        slot: u8,
        visuals: CombatVisuals,
    ) {
        let [_, previous] = self.heights;
        let requested = (&identifier.cloned(), variant, slot);
        let height = advance_height(&mut self.shown, requested, previous, visuals);
        self.heights = [previous, height];
    }

    /// The arm's height `partial_tick` of the way through the last tick: 1 at rest, 0 when lowered.
    #[must_use]
    pub fn height(&self, partial_tick: f32) -> f32 {
        let [previous, height] = self.heights;
        previous + (height - previous) * partial_tick
    }

    /// The stack in the hand, which a new one replaces only once the arm has lowered.
    #[must_use]
    pub fn shown(&self) -> Option<(&Arc<str>, StackVariant)> {
        Some((self.shown.0.as_ref()?, self.shown.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VISUALS: [CombatVisuals; 2] = [CombatVisuals::Legacy112, CombatVisuals::Modern];

    fn potion(metadata: u32) -> StackVariant {
        StackVariant {
            metadata,
            ..Default::default()
        }
    }

    /// The data value and arm height after each of `ticks` ticks toward `variant`.
    fn run(
        hand: &mut EquipAnimation,
        variant: StackVariant,
        visuals: CombatVisuals,
        ticks: usize,
    ) -> Vec<(u32, f32)> {
        let identifier = Arc::from("minecraft:potion");
        (0..ticks)
            .map(|_| {
                hand.tick(Some(&identifier), variant, 0, visuals);
                let shown = hand.shown().map_or(u32::MAX, |(_, shown)| shown.metadata);
                (shown, (hand.height(1.0) * 10.0).round() / 10.0)
            })
            .collect()
    }

    #[test]
    fn a_different_potion_shows_only_after_the_arm_has_lowered() {
        for visuals in VISUALS {
            let mut hand = EquipAnimation::default();
            run(&mut hand, potion(5), visuals, 8);
            assert_eq!(
                run(&mut hand, potion(7), visuals, 6),
                [(5, 0.6), (5, 0.2), (7, 0.0), (7, 0.4), (7, 0.8), (7, 1.0)]
            );
            assert!((hand.height(0.5) - 0.9).abs() < 1e-6, "between two ticks");
        }
    }

    /// Current Bedrock keeps a worn tool up; 1.12 dips with each lost point.
    #[test]
    fn a_changed_tag_dips_only_with_legacy_visuals() {
        let worn = StackVariant {
            nbt_digest: [1; 32],
            ..potion(0)
        };
        let heights = VISUALS.map(|visuals| {
            let mut hand = EquipAnimation::default();
            run(&mut hand, potion(0), visuals, 8);
            run(&mut hand, worn, visuals, 1)[0].1
        });
        assert_eq!(heights, [0.6, 1.0]);
    }
}
