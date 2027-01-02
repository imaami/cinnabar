//! What the game files say about using items, such as how long a meal takes.

use super::world_state::ActiveWorld;
use assets::{RuntimeEquipmentCatalog, carriers};
use std::path::Path;
use std::sync::Arc;

/// The facts about items, and the pictures of worn armor beside them, if the bundle has them.
pub fn load(assets_dir: &Path) -> Option<Arc<RuntimeEquipmentCatalog>> {
    let read = || -> anyhow::Result<_> {
        let bytes = std::fs::read(assets_dir.join(carriers::EQUIPMENT.output))?;
        Ok(RuntimeEquipmentCatalog::decode(&bytes)?)
    };
    read()
        .inspect_err(|error| {
            let file = carriers::EQUIPMENT.output;
            eprintln!("no eating, and no armor on the player's figure, without {file}: {error:#}");
        })
        .ok()
        .map(Arc::new)
}

/// Lets the player of `world` eat and drink as `facts` say.
pub fn install(world: &mut ActiveWorld, facts: &RuntimeEquipmentCatalog) {
    let durations = facts.item_use().iter();
    let durations = durations.map(|item| (item.identifier.clone(), item.ticks));
    let uses = facts.item_use_overlays().iter();
    let uses = uses.map(|item| (item.identifier.clone(), item.clone()));
    let stream = &mut world.stream;
    stream.set_item_use_durations(Arc::new(durations.collect()));
    stream.set_item_use_overlays(Arc::new(uses.collect()));
}
