//! The items that stand for things in flight.

use super::{ARROW_IDENTIFIER, ENDER_EYE_IDENTIFIER, FIREWORK_ROCKET_IDENTIFIER};

/// Canonical End crystal item, which places an actor of another name.
pub const END_CRYSTAL_IDENTIFIER: &str = "minecraft:end_crystal";
/// Canonical wind charge item, which players and breezes throw as different actors.
pub const WIND_CHARGE_IDENTIFIER: &str = "minecraft:wind_charge";

/// Actors that someone throws, shoots or places, each with the item that it comes from.
const THROWN_ITEMS: [(&str, &str); 13] = [
    ("minecraft:arrow", ARROW_IDENTIFIER),
    (
        "minecraft:breeze_wind_charge_projectile",
        WIND_CHARGE_IDENTIFIER,
    ),
    ("minecraft:egg", "minecraft:egg"),
    ("minecraft:ender_crystal", END_CRYSTAL_IDENTIFIER),
    ("minecraft:ender_pearl", "minecraft:ender_pearl"),
    ("minecraft:eye_of_ender_signal", ENDER_EYE_IDENTIFIER),
    ("minecraft:fireworks_rocket", FIREWORK_ROCKET_IDENTIFIER),
    ("minecraft:ice_ball", "minecraft:ice_ball"),
    ("minecraft:lingering_potion", "minecraft:lingering_potion"),
    ("minecraft:snowball", "minecraft:snowball"),
    ("minecraft:splash_potion", "minecraft:splash_potion"),
    ("minecraft:wind_charge_projectile", WIND_CHARGE_IDENTIFIER),
    ("minecraft:xp_bottle", "minecraft:experience_bottle"),
];

/// The item that the thrown, shot or placed actor `identifier` comes from.
pub fn thrown_item(identifier: &str) -> Option<&'static str> {
    THROWN_ITEMS
        .iter()
        .find(|(actor, _)| *actor == identifier)
        .map(|(_, item)| *item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{ItemFacts, entity::EntityFacts};

    #[test]
    fn thrown_items_name_pinned_actors_and_items() {
        let actors = &EntityFacts::pinned().records;
        let items = ItemFacts::builtin().unwrap();
        for (actor, item) in THROWN_ITEMS {
            let known = actors
                .iter()
                .any(|known| known.identifier.as_ref() == actor);
            assert!(known, "unknown actor {actor}");
            assert!(items.by_identifier(item).is_some(), "unknown item {item}");
            assert_eq!(thrown_item(actor), Some(item));
        }
        for alive in ["minecraft:cow", "minecraft:player"] {
            assert_eq!(thrown_item(alive), None);
        }
    }
}
