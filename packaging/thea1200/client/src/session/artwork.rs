//! The artwork that loads while the world starts.

use crate::loader::Loader;
use crate::screens::Screens;
use crate::session::block_entities::BlockEntities;
use assets::{RuntimeEquipmentCatalog, RuntimeHudCatalog, RuntimeIconCatalog};
use std::path::Path;
use std::sync::Arc;

/// Starts to read the models of chests, beds and signs, and then the inventory screens. A bundle
/// without their files plays without them. `skin` is the player's, and `armor` has the pictures of
/// what the player wears over it.
pub fn load(
    assets_dir: Option<&Path>,
    pictures: Option<(Arc<RuntimeHudCatalog>, Arc<RuntimeIconCatalog>)>,
    skin: Arc<[u8]>,
    armor: Option<Arc<RuntimeEquipmentCatalog>>,
) -> (Loader<BlockEntities>, Loader<Screens>) {
    let (to_world, block_entities) = Loader::pair();
    let (to_ui, screens) = Loader::pair();
    if let Some(dir) = assets_dir.map(Path::to_owned) {
        // One after the other, because reading both at once would need more memory.
        std::thread::spawn(move || {
            match BlockEntities::load(&dir) {
                Ok(loaded) => drop(to_world.send(Box::new(loaded))),
                Err(error) => eprintln!("chests, beds and signs stay invisible: {error:#}"),
            }
            let Some((hud, icons)) = pictures else {
                return;
            };
            match Screens::load(&dir, hud, icons, skin, armor) {
                Ok(loaded) => drop(to_ui.send(Box::new(loaded))),
                Err(error) => eprintln!("no inventory screens: {error:#}"),
            }
        });
    }
    (block_entities, screens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::tests::{hud, icons, local_assets};
    use test_time::eventually;

    #[test]
    fn artwork_loads_beside_the_session_or_not_at_all() {
        let Some(dir) = local_assets() else { return };
        let skin = crate::skin::load(Some(&dir)).rgba8;
        let start = |files: &Path| {
            let pictures = (hud(&dir), icons(&dir));
            load(Some(files), Some(pictures), skin.as_slice().into(), None)
        };
        let (mut block_entities, mut screens) = start(&dir);
        eventually("the artwork to load", || {
            block_entities.loaded().is_some() && screens.loaded().is_some()
        });
        let (mut block_entities, mut screens) = start(&dir.join("missing"));
        assert!(block_entities.wait().is_none());
        assert!(screens.wait().is_none());
    }
}
