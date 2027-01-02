//! The artwork that loads while the world starts.

use crate::loader::Loader;
use crate::memory;
use crate::screens::Screens;
use crate::session::block_entities::BlockEntities;
use crate::session::objects::ObjectArtwork;
use crate::session::particles::Particles;
use anyhow::{Context as _, Result};
use assets::{
    RuntimeEntityAssets, RuntimeEquipmentCatalog, RuntimeHudCatalog, RuntimeIconCatalog, carriers,
};
use std::path::Path;
use std::sync::Arc;

/// What loads, each part once it is ready.
#[derive(Default)]
pub struct Artwork {
    pub block_entities: Loader<BlockEntities>,
    pub objects: Loader<ObjectArtwork>,
    pub particles: Loader<Particles>,
    pub screens: Loader<Screens>,
}

/// Starts to read the models of chests, beds and signs, then those of items and thrown things, then
/// the particles and at last the inventory screens. A bundle without their files plays without
/// them. `skin` is the player's, and `armor` has the pictures of what the player wears over it.
pub fn load(
    assets_dir: Option<&Path>,
    pictures: Option<(Arc<RuntimeHudCatalog>, Arc<RuntimeIconCatalog>)>,
    skin: Arc<[u8]>,
    armor: Option<Arc<RuntimeEquipmentCatalog>>,
) -> Artwork {
    let Some(dir) = assets_dir.map(Path::to_owned) else {
        return Artwork::default();
    };
    let (to_block_entities, block_entities) = Loader::pair();
    let (to_objects, objects) = Loader::pair();
    let (to_particles, particles) = Loader::pair();
    let (to_screens, screens) = Loader::pair();
    // One after the other, because reading all at once would need more memory.
    std::thread::spawn(move || {
        let shapes = entity_shapes(&dir)
            .inspect_err(|error| eprintln!("beds, arrows and some heads have no shape: {error:#}"))
            .ok();
        let mut special = None;
        match BlockEntities::load(&dir, shapes.as_ref()) {
            Ok(loaded) => {
                special = loaded.item_models();
                drop(to_block_entities.send(Box::new(loaded)));
            }
            Err(error) => eprintln!("chests, beds and signs stay invisible: {error:#}"),
        }
        if let Some(shapes) = shapes {
            let loaded = ObjectArtwork::load(&dir, &shapes, special);
            drop(to_objects.send(Box::new(loaded)));
        }
        let Some((hud, icons)) = pictures else {
            return;
        };
        match Particles::load(&dir, Arc::clone(&icons)) {
            Ok(loaded) => drop(to_particles.send(Box::new(loaded))),
            Err(error) => eprintln!("nothing flies off blocks or out of fire: {error:#}"),
        }
        match Screens::load(&dir, hud, icons, skin, armor) {
            Ok(loaded) => drop(to_screens.send(Box::new(loaded))),
            Err(error) => eprintln!("no inventory screens: {error:#}"),
        }
        memory::release_unused();
    });
    Artwork {
        block_entities,
        objects,
        particles,
        screens,
    }
}

/// The shapes of everything that moves, which take a lot of memory.
pub fn entity_shapes(assets_dir: &Path) -> Result<RuntimeEntityAssets> {
    let path = assets_dir.join(carriers::ENTITY.output);
    let bytes = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    Ok(RuntimeEntityAssets::decode(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::tests::{hud, icons, local_assets};
    use test_time::eventually;

    #[test]
    fn artwork_loads_beside_the_session_or_not_at_all() {
        let Some(dir) = local_assets() else { return };
        let skin = crate::skin::load(Some(&dir)).shown.rgba8;
        let start = |files: &Path| {
            let pictures = (hud(&dir), icons(&dir));
            load(Some(files), Some(pictures), skin.as_slice().into(), None)
        };
        let mut artwork = start(&dir);
        eventually("the artwork to load", || {
            artwork.block_entities.loaded().is_some()
                && artwork.objects.loaded().is_some()
                && artwork.particles.loaded().is_some()
                && artwork.screens.loaded().is_some()
        });
        let mut artwork = start(&dir.join("missing"));
        assert!(artwork.block_entities.wait().is_none());
        assert!(artwork.objects.wait().is_none());
        assert!(artwork.particles.wait().is_none());
        assert!(artwork.screens.wait().is_none());
    }
}
