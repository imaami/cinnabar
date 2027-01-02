//! The shape one block item is carried in: how the inventory presents it, and the model or plain
//! cube its hand draws.

use super::*;

/// An explicit carried presentation retained by the icon catalog.
#[derive(Clone, Copy)]
pub(super) enum HeldDisplay {
    Block(u32),
    GlassPlate(u32),
    Trapdoor(u32),
    Button(u32),
    PressurePlate(u32),
    CenteredBlock(u32),
    Fence(u32, bool),
    Wall(u32),
    Gate(u32, bool),
    Sprite,
}

impl HeldDisplay {
    /// How the inventory of `icons` presents `key`, whose model `find` looks up by sprite.
    pub(super) fn in_inventory<'a>(
        icons: &assets::RuntimeIconCatalog,
        key: &assets::ItemVisualKey,
        find: impl FnOnce(u32) -> Option<&'a assets::IconBlockModel>,
    ) -> Option<Self> {
        let sprite = icons.lookup_index(&key.identifier, key.metadata)?;
        let model = find(u32::try_from(sprite).ok()?)?;
        Some(Self::new(
            &key.identifier,
            model.visual.0,
            model.held_sprite.is_some(),
        ))
    }

    /// Chooses how `identifier` is carried when the inventory draws it as `visual`. A `flat` item
    /// keeps its sprite in hand. Only a block of the same name is carried as its family is.
    fn new(identifier: &str, visual: u32, flat: bool) -> Self {
        use assets::ModelFamily as Family;
        use assets::facts::{BlockRenderKind, block_render_fact};
        let family = assets::registry::pinned_block_identity(visual)
            .filter(|(name, _)| *name == identifier)
            .and_then(|_| assets::registry::pinned_block_model_family(visual));
        let bamboo = |kind| block_render_fact(identifier).kind == kind;
        match family {
            _ if assets::gui_item::has_carried_glass_plate(identifier) => Self::GlassPlate(visual),
            Some(Family::Trapdoor) => Self::Trapdoor(visual),
            Some(Family::Button) => Self::Button(visual),
            Some(Family::PressurePlate) => Self::PressurePlate(visual),
            Some(Family::Slab | Family::Carpet) if !flat => Self::CenteredBlock(visual),
            Some(Family::Fence) => Self::Fence(visual, bamboo(BlockRenderKind::BambooFence)),
            Some(Family::Wall) => Self::Wall(visual),
            Some(Family::Gate) => Self::Gate(visual, bamboo(BlockRenderKind::BambooGate)),
            _ if flat => Self::Sprite,
            _ => Self::Block(visual),
        }
    }
}

/// Resolves an item's carried presentation while borrowing its startup catalog.
pub(super) type DisplayState<'a> = dyn Fn(&assets::ItemVisualKey) -> Option<HeldDisplay> + 'a;

/// The sheet materials of a held shape, with its geometry unless it is a plain cube.
pub(super) type HeldShape = ([u32; 6], Option<Vec<crate::ActorRigVertex>>);

/// The shape the item `key` is held as when its route draws `visual`, with template models when
/// `display` is given. `None` keeps its sprite.
pub(super) fn held_shape(
    world: &RuntimeAssets,
    key: &assets::ItemVisualKey,
    visual: u32,
    display: Option<&DisplayState<'_>>,
) -> Option<HeldShape> {
    let display_state = display.and_then(|display| display(key));
    if matches!(display_state, Some(HeldDisplay::Sprite)) {
        return None;
    }
    let model = match display_state {
        Some(HeldDisplay::GlassPlate(shown)) => panes::model(world, shown),
        Some(HeldDisplay::Trapdoor(shown)) => trapdoors::model(world, shown),
        Some(HeldDisplay::Button(shown)) => buttons::model(world, shown),
        Some(HeldDisplay::PressurePlate(shown)) => pressure_plates::model(world, shown),
        Some(HeldDisplay::CenteredBlock(shown)) => centered_carried_model(world, shown),
        Some(HeldDisplay::Fence(shown, bamboo)) => fences::model(world, shown, bamboo),
        Some(HeldDisplay::Wall(shown)) => walls::model(world, shown),
        Some(HeldDisplay::Gate(shown, false)) => gates::model(world, shown),
        Some(HeldDisplay::Gate(shown, true)) => bamboo_gates::model(world, shown),
        _ => None,
    }
    .or_else(|| {
        (key.identifier.as_ref() == assets::END_PORTAL_FRAME_IDENTIFIER)
            .then(|| frame_model(world, visual))
            .flatten()
    })
    .or_else(|| cube_model(world, visual));
    let cube = model
        .is_none()
        .then(|| cube_materials(world, visual))
        .flatten();
    let model = model.or_else(|| {
        // Flat carried artwork, such as torches and plants, keeps its sprite in hand.
        if cube.is_some() {
            return None;
        }
        let shown = match display_state {
            Some(HeldDisplay::Block(shown)) => shown,
            Some(
                HeldDisplay::GlassPlate(_)
                | HeldDisplay::Trapdoor(_)
                | HeldDisplay::Button(_)
                | HeldDisplay::PressurePlate(_)
                | HeldDisplay::CenteredBlock(_)
                | HeldDisplay::Fence(..)
                | HeldDisplay::Wall(_)
                | HeldDisplay::Gate(..),
            ) => return None,
            None if display.is_some()
                && assets::gui_item::has_carried_bitmap_shape(&key.identifier) =>
            {
                visual
            }
            _ => return None,
        };
        if shown as usize >= world.visual_count() {
            return None;
        }
        template_model(
            world,
            shown,
            assets::gui_item::has_carried_bitmap_shape(&key.identifier),
        )
    });
    let (materials, vertices) = model.map_or((cube, None), |(materials, vertices)| {
        (Some(materials), Some(vertices))
    });
    Some((materials?, vertices))
}

/// One block item's carried artwork.
#[derive(Debug, PartialEq)]
pub struct HeldBlock {
    pub sheet: IconSprite,
    /// The exact carried model, or `None` for a plain cube with one sheet tile on each face.
    pub model: Option<Vec<crate::ActorRigVertex>>,
}

/// Prepares the single item `key`, whose route draws `visual`, as [`prepare_held`] prepares all
/// of them. `None` keeps the item's sprite in hand.
pub fn prepare_held_block(
    world: &RuntimeAssets,
    icons: &assets::RuntimeIconCatalog,
    key: &assets::ItemVisualKey,
    visual: u32,
) -> Option<HeldBlock> {
    if !world.provenance().is_complete() || visual as usize >= world.visual_count() {
        return None;
    }
    let display = |key: &assets::ItemVisualKey| {
        HeldDisplay::in_inventory(icons, key, |sprite| {
            icons
                .block_models()
                .iter()
                .rfind(|model| model.sprite == sprite)
        })
    };
    let held = held_shape(world, key, visual, Some(&display)).and_then(|(materials, model)| {
        let sheet = compose_sheet(world, &materials)?.sprite;
        Some(HeldBlock { sheet, model })
    });
    let same_source = icons.source_manifest_sha256() == world.provenance().source_manifest_sha256;
    let authored = icons
        .block_sheets()
        .iter()
        .find(|sheet| same_source && sheet.visual.0 == visual);
    let Some(authored) = authored else {
        return held;
    };
    match held {
        Some(held)
            if held.model.is_some()
                && assets::gui_item::full_cube_model_quads(world, authored.visual).is_none() =>
        {
            Some(held)
        }
        _ => Some(HeldBlock {
            sheet: icons.sprites()[authored.sprite as usize].clone(),
            model: None,
        }),
    }
}
