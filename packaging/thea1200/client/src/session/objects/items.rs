//! How items look in the hand and on the ground.

use crate::hud::item_accent_color;
use crate::model::Model;
use assets::facts::{DroppedItemPresentation, VanillaItem, dropped_item_presentation};
use assets::gui_item::full_cube_model_quads;
use assets::item::grip::builtin_item_grip;
use assets::{
    BlockVisualId, ItemVisualAlias, ItemVisualDefinition, ItemVisualKey, ItemVisualRoute,
    NetworkIdMode, RuntimeAssets, RuntimeEntityAssets, RuntimeIconCatalog, VisualKind,
};
use chunk_pipeline::WorldStream;
use client_world::{CanonicalItemStack, ItemVisuals};
use inventory::held_animation_frame;
use render_model::block_entity::PreparedHeldBlockModels;
use render_model::dropped_item::{DroppedItemModel, DroppedItemShape, template_model};
use render_model::equipment::FirstPersonShape;
use render_model::equipment::blocks::{dropped_model, face_rects, prepare_held_block};
use render_model::{
    DroppedItemSprite, StaticItemPlacement, held_sprite_vertices, textured_cube_vertices,
};
use std::sync::Arc;

const BOW: &str = VanillaItem::Bow.identifier();
const CROSSBOW: &str = VanillaItem::Crossbow.identifier();

/// What decides how a stack looks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemLook {
    pub identifier: Arc<str>,
    pub metadata: u32,
    /// The server's number of the block that the item places, or 0.
    pub block_runtime_id: i32,
}

impl ItemLook {
    /// The item `identifier` in its plain form.
    pub fn named(identifier: &str, metadata: u32) -> Self {
        Self {
            identifier: identifier.into(),
            metadata,
            block_runtime_id: 0,
        }
    }

    /// The same bow or crossbow `frame` steps into being drawn.
    pub fn drawn(self, frame: u32) -> Self {
        let Some(picture) = frame.checked_sub(1) else {
            return self;
        };
        match self.identifier.as_ref() {
            BOW => Self::named("minecraft:bow_pulling", picture),
            CROSSBOW => Self::named("minecraft:crossbow_pulling", picture),
            _ => self,
        }
    }
}

impl From<&CanonicalItemStack> for ItemLook {
    /// How `item` looks when nobody uses it. A loaded crossbow shows that.
    fn from(item: &CanonicalItemStack) -> Self {
        let frame = held_animation_frame(
            item.use_animation,
            None,
            0,
            Some(item.charged_projectile_role),
            false,
        );
        Self {
            identifier: item.identifier.clone().unwrap_or_default(),
            metadata: item.identity.metadata,
            block_runtime_id: item.identity.block_runtime_id,
        }
        .drawn(frame)
    }
}

/// The blocks of a world and the pictures of its items.
#[derive(Clone, Copy)]
pub struct Supplies<'a> {
    pub stream: &'a WorldStream,
    pub assets: &'a RuntimeAssets,
    pub icons: Option<&'a RuntimeIconCatalog>,
}

impl Supplies<'_> {
    /// This program's number for the block that the server calls `block_runtime_id`.
    pub fn block(&self, block_runtime_id: i32) -> Option<u32> {
        let id = u32::from_ne_bytes(block_runtime_id.to_ne_bytes());
        let id = self.stream.resolve_block_network_id(id);
        match self.stream.network_id_mode() {
            NetworkIdMode::Sequential => Some(id),
            NetworkIdMode::Hashed => self.assets.sequential_id_for_hash(id),
        }
    }
}

/// An item in the hand.
#[derive(Clone)]
pub struct HeldItem {
    pub model: Arc<Model>,
    pub shape: FirstPersonShape,
}

/// An item on the ground.
#[derive(Clone)]
pub struct LyingItem {
    pub model: Arc<Model>,
    pub shape: DroppedItemShape,
}

/// What a block shows on itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum OnBlock {
    /// A block that grows in a pot.
    Plant(u32),
    /// Blocks that lie in frames look `solid`. Everything else is flat.
    Item { look: ItemLook, solid: bool },
}

impl From<&StaticItemPlacement> for OnBlock {
    fn from(item: &StaticItemPlacement) -> Self {
        item.potted_block.map_or_else(
            || Self::Item {
                look: ItemLook {
                    identifier: Arc::clone(&item.identifier),
                    metadata: item.metadata,
                    block_runtime_id: 0,
                },
                solid: item.allow_block_models,
            },
            Self::Plant,
        )
    }
}

/// An item that lies on a block.
pub struct PlacedItem {
    pub model: Arc<Model>,
    /// Frames turn and size cubes unlike pictures.
    pub is_cube: bool,
}

/// Which items look like blocks, and the models of those that are more than a block.
#[derive(Default)]
pub struct ItemArtwork {
    definitions: Box<[ItemVisualDefinition]>,
    aliases: Box<[ItemVisualAlias]>,
    special: Option<PreparedHeldBlockModels>,
}

impl ItemArtwork {
    /// `special` has the models of chests, heads and their like.
    pub fn new(entities: &RuntimeEntityAssets, special: Option<PreparedHeldBlockModels>) -> Self {
        Self {
            definitions: entities.item_visuals().into(),
            aliases: entities.item_visual_aliases().into(),
            special,
        }
    }

    fn route(&self, look: &ItemLook) -> ItemVisualRoute {
        ItemVisuals {
            definitions: &self.definitions,
            aliases: &self.aliases,
        }
        .of_stack(&look.identifier, look.metadata, look.block_runtime_id)
    }

    /// The blocks that can stand for the item, the best first.
    fn blocks(&self, look: &ItemLook, supplies: &Supplies<'_>) -> [Option<u32>; 2] {
        match self.route(look) {
            ItemVisualRoute::BlockItem(block) => [Some(block.0), None],
            ItemVisualRoute::RetainedBlock { block_runtime_id } => {
                let state = supplies.block(block_runtime_id);
                match self.route(&ItemLook::named(&look.identifier, 0)) {
                    ItemVisualRoute::Compiled(_) => [None; 2],
                    ItemVisualRoute::BlockItem(block) => [state, Some(block.0)],
                    _ => [state, None],
                }
            }
            _ => [None; 2],
        }
    }

    /// The block that the plain item `identifier` places.
    pub fn block_of(&self, identifier: &str, supplies: &Supplies<'_>) -> Option<u32> {
        let blocks = self.blocks(&ItemLook::named(identifier, 0), supplies);
        blocks.into_iter().flatten().next()
    }

    fn special(&self, look: &ItemLook) -> Option<(DroppedItemShape, DroppedItemModel)> {
        let (_, shape, model) = self.special.as_ref()?.dropped_model(&look.identifier)?;
        Some((shape, DroppedItemModel::Block(model.clone())))
    }

    /// How the player holds `look`. An item without any picture is a cube in a color of its own.
    pub fn held(&self, look: &ItemLook, supplies: &Supplies<'_>) -> HeldItem {
        let blocks = self.blocks(look, supplies);
        let block_shape =
            |visual| FirstPersonShape::of_block(Some(supplies.assets), &look.identifier, visual);
        let special = self.special(look).and_then(|(_, model)| {
            let visual = blocks.into_iter().flatten().next();
            Some((Model::of_item(&model)?, block_shape(visual)))
        });
        let (model, shape) = special
            .or_else(|| {
                blocks.into_iter().flatten().find_map(|visual| {
                    let model = Model::of_item(&carried_block(look, visual, supplies)?)?;
                    Some((model, block_shape(Some(visual))))
                })
            })
            .or_else(|| {
                let icons = supplies.icons?;
                let index = icons.lookup_held_index(&look.identifier, look.metadata)?;
                let picture = &icons.sprites()[index];
                let [width, height] = [picture.width, picture.height].map(usize::from);
                let whole = [0.0, 0.0, 1.0, 1.0];
                let mesh = held_sprite_vertices(width, height, &picture.rgba8, whole)?;
                let mirrored_art = builtin_item_grip(&look.identifier).mirrored_art();
                Some((
                    Model::of_shape(&mesh, picture.into())?,
                    FirstPersonShape::Sprite { mirrored_art },
                ))
            })
            .unwrap_or_else(|| (stand_in(look), block_shape(None)));
        HeldItem {
            model: Arc::new(model),
            shape,
        }
    }

    /// How `look` lies on the ground.
    pub fn lying(&self, look: &ItemLook, supplies: &Supplies<'_>) -> LyingItem {
        let assets = supplies.assets;
        let solid = |block: &u32| {
            assets.resolve(NetworkIdMode::Sequential, *block).kind() != VisualKind::Cross
        };
        let flat =
            dropped_item_presentation(&look.identifier) == DroppedItemPresentation::CarriedSprite;
        let block = match self.route(look) {
            _ if flat => None,
            ItemVisualRoute::BlockItem(block) => Some(block.0),
            ItemVisualRoute::RetainedBlock { block_runtime_id } => supplies.block(block_runtime_id),
            _ => None,
        }
        .filter(solid);
        let model = |model: DroppedItemModel| Model::of_item(&model);
        let (model, shape) = self
            .special(look)
            .and_then(|(shape, special)| Some((model(special)?, shape)))
            .or_else(|| {
                let carried = carried_block(look, block?, supplies).and_then(model);
                let placed = || {
                    DroppedItemModel::of_block(assets, NetworkIdMode::Sequential, block?)
                        .and_then(model)
                };
                Some((carried.or_else(placed)?, DroppedItemShape::Cube))
            })
            .or_else(|| {
                let sprite = item_sprite(look, supplies.icons?)?;
                Some((
                    model(DroppedItemModel::NativeSprite(sprite))?,
                    DroppedItemShape::Sprite,
                ))
            })
            .unwrap_or_else(|| (stand_in(look), DroppedItemShape::Cube));
        LyingItem {
            model: Arc::new(model),
            shape,
        }
    }

    /// How `shown` looks on a block. What has neither a picture nor grows in pots does not show.
    pub fn placed(&self, shown: &OnBlock, supplies: &Supplies<'_>) -> Option<PlacedItem> {
        let assets = supplies.assets;
        let (model, is_cube) = match shown {
            OnBlock::Plant(block) => {
                let template = assets.potted_model_template(NetworkIdMode::Sequential, *block)?;
                let plant = template_model(assets, template, 0)?;
                (DroppedItemModel::Block(plant), false)
            }
            OnBlock::Item { look, solid } => {
                let cube = match self.route(look) {
                    ItemVisualRoute::BlockItem(block) if *solid && is_cube(assets, block.0) => {
                        carried_block(look, block.0, supplies)
                    }
                    _ => None,
                };
                let is_cube = cube.is_some();
                let picture = || item_sprite(look, supplies.icons?).map(DroppedItemModel::Sprite);
                (cube.or_else(picture)?, is_cube)
            }
        };
        Some(PlacedItem {
            model: Arc::new(Model::of_item(&model)?),
            is_cube,
        })
    }
}

/// Whether the block `visual` fills its whole cell.
fn is_cube(assets: &RuntimeAssets, visual: u32) -> bool {
    assets.resolve(NetworkIdMode::Sequential, visual).kind() == VisualKind::Cube
        || full_cube_model_quads(assets, BlockVisualId(visual)).is_some()
}

/// The picture of `look` in the inventory.
pub fn item_sprite(look: &ItemLook, icons: &RuntimeIconCatalog) -> Option<DroppedItemSprite> {
    let index = icons.lookup_index(&look.identifier, look.metadata)?;
    let sprite = &icons.sprites()[index];
    Some(DroppedItemSprite {
        width: sprite.width.into(),
        height: sprite.height.into(),
        rgba8: sprite.rgba8.loaded(),
    })
}

/// The block `visual` as an item that someone carries.
fn carried_block(
    look: &ItemLook,
    visual: u32,
    supplies: &Supplies<'_>,
) -> Option<DroppedItemModel> {
    let key = ItemVisualKey {
        identifier: look.identifier.as_ref().into(),
        metadata: look.metadata,
    };
    let held = prepare_held_block(supplies.assets, supplies.icons?, &key, visual)?;
    let cube = || textured_cube_vertices(face_rects([0.0, 0.0, 1.0, 1.0]));
    let vertices = held.model.unwrap_or_else(cube);
    let sheet = DroppedItemSprite {
        width: held.sheet.width.into(),
        height: held.sheet.height.into(),
        rgba8: held.sheet.rgba8.loaded(),
    };
    dropped_model(sheet, &vertices).map(DroppedItemModel::Block)
}

/// A cube in the color that the item has where it has no picture.
pub fn stand_in(look: &ItemLook) -> Model {
    let color = item_accent_color(&look.identifier);
    Model::plain(color.map(|channel| (channel * 255.0) as u8))
}
