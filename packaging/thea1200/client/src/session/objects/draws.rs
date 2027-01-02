//! Gathers what a frame draws.

use super::cache::Cache;
use super::items::{
    HeldItem, ItemArtwork, ItemLook, LyingItem, OnBlock, PlacedItem, Supplies, item_sprite,
    stand_in,
};
use super::thrown::{self, Flight, Look};
use super::{Around, HAND_VISUALS, HandView, ObjectArtwork};
use crate::gles::objects::{Draw, Light};
use crate::loader::Loader;
use crate::model::Model;
use assets::facts::entity::NativeEntityClass;
use assets::{NetworkIdMode, RuntimeIconCatalog};
use client_world::{BlockEntityCandidate, BlockEntityKind, DroppedItemView};
use glam::{Mat4, Vec3};
use protocol::ITEM_ACTOR_NETWORK_OFFSET;
use protocol_ids::ActorDataKey;
use render_model::StaticItemPlacement;
use render_model::dropped_item::{
    DroppedItemModel, DroppedItemSpawnPose, dropped_item_transform, falling_light_position,
    native_dropped_item_transform,
};
use render_model::equipment::first_person_display;
use render_model::legacy_combat::legacy_first_person_arm;
use std::sync::Arc;

/// How far from the eye objects show.
const RADIUS_BLOCKS: f32 = 64.0;

/// The part of a block that the picture of a thrown item fills: left, bottom, right and top.
const CARD: [f32; 4] = [-0.25, -0.125, 0.25, 0.375];

/// How much white lies over TNT when it flashes, in 255ths.
pub(super) const FLASH: [u8; 4] = [255, 255, 255, 204];

/// Finds and keeps the models of a world's objects.
pub struct Objects {
    icons: Option<Arc<RuntimeIconCatalog>>,
    artwork: Loader<ObjectArtwork>,
    /// Whether the models below come from the loaded artwork.
    complete: bool,
    held: Cache<ItemLook, HeldItem>,
    lying: Cache<ItemLook, LyingItem>,
    placed: Cache<OnBlock, Option<PlacedItem>>,
    cards: Cache<ItemLook, Arc<Model>>,
    blocks: Cache<Option<u32>, Arc<Model>>,
    /// The player's own arm.
    pub(super) arm: Arc<Model>,
    /// An orb of experience whose picture is missing.
    plain_orb: Arc<Model>,
    spawns: Cache<(u64, u64), DroppedItemSpawnPose>,
    draws: Vec<Draw>,
    dropped: Vec<DroppedItemView>,
    falling: Vec<BlockEntityCandidate>,
}

impl Objects {
    /// `artwork` may still be loading. `arm` is the player's right arm.
    pub fn new(
        icons: Option<Arc<RuntimeIconCatalog>>,
        artwork: Loader<ObjectArtwork>,
        arm: Arc<Model>,
    ) -> Self {
        Self {
            icons,
            artwork,
            complete: false,
            held: Cache::default(),
            lying: Cache::default(),
            placed: Cache::default(),
            cards: Cache::default(),
            blocks: Cache::default(),
            arm,
            plain_orb: Arc::new(Model::plain([128, 255, 32, 255])),
            spawns: Cache::default(),
            draws: Vec::new(),
            dropped: Vec::new(),
            falling: Vec::new(),
        }
    }

    /// Everything around the eye except the hand, with the items that lie `on_blocks`. Copies of
    /// a model follow each other.
    pub fn frame(&mut self, around: &Around<'_>, on_blocks: &[StaticItemPlacement]) -> &[Draw] {
        self.next_frame();
        self.draws.clear();
        self.lay_items(around);
        self.place_items(around, on_blocks);
        self.drop_blocks(around);
        self.throw_things(around);
        self.draws
            .sort_unstable_by_key(|draw| Arc::as_ptr(&draw.model));
        &self.draws
    }

    fn next_frame(&mut self) {
        if !self.complete && self.artwork.loaded().is_some() {
            self.complete = true;
            self.held.clear();
            self.lying.clear();
            self.placed.clear();
            self.cards.clear();
            self.blocks.clear();
        }
        self.held.next_frame();
        self.lying.next_frame();
        self.placed.next_frame();
        self.cards.next_frame();
        self.blocks.next_frame();
        self.spawns.next_frame();
    }

    fn lay_items(&mut self, around: &Around<'_>) {
        let authority = around.stream.authority();
        authority.dropped_items_into(around.partial_tick, &mut self.dropped);
        let artwork = self.artwork.loaded().map(|artwork| &artwork.items);
        let supplies = supplies(around, self.icons.as_deref());
        for view in &self.dropped {
            let Some(at) = near(around, view.position) else {
                continue;
            };
            let item = self.lying.get((&view.item).into(), |look| {
                with_artwork(artwork, |artwork| artwork.lying(look, &supplies))
            });
            let lifetime = (view.runtime_id, view.spawn_revision);
            let spawn = self.spawns.get(lifetime, |_| {
                let mut from = authority
                    .actor(view.runtime_id)
                    .map_or(view.position, |actor| actor.position);
                from[1] += ITEM_ACTOR_NETWORK_OFFSET;
                DroppedItemSpawnPose::new(from, Some((around.eye.to_array(), around.yaw)))
            });
            let bob = spawn.bob(view.age_ticks, view.bob_phase, item.shape);
            let origin = at + Vec3::Y * (bob * view.bob_multiplier);
            let light = Light::Item(around.stream.light_level_at(view.position));
            for offset in &view.copy_offsets[..usize::from(view.copy_count)] {
                self.draws.push(Draw {
                    model: Arc::clone(&item.model),
                    pose: matrix(native_dropped_item_transform(
                        origin.to_array(),
                        spawn.yaw(view.yaw_radians),
                        *offset,
                        view.render_scale,
                        item.shape,
                    )),
                    light,
                    overlay: [0; 4],
                });
            }
        }
    }

    fn place_items(&mut self, around: &Around<'_>, on_blocks: &[StaticItemPlacement]) {
        let artwork = self.artwork.loaded().map(|artwork| &artwork.items);
        let supplies = supplies(around, self.icons.as_deref());
        for item in on_blocks {
            let shown = self.placed.get(item.into(), |shown| {
                with_artwork(artwork, |artwork| artwork.placed(shown, &supplies))
            });
            let Some(PlacedItem { model, is_cube }) = shown else {
                continue;
            };
            let cube = item.world_from_block.filter(|_| *is_cube);
            let rows = cube.unwrap_or(item.world_from_item);
            let position = rows.map(|row| row[3]);
            let Some(at) = near(around, position) else {
                continue;
            };
            let light = item.light;
            let light = light.unwrap_or_else(|| around.stream.light_level_at(position));
            let mut pose = matrix(rows);
            pose.w_axis = at.extend(1.0);
            self.draws.push(Draw {
                model: Arc::clone(model),
                pose,
                light: Light::Item(light),
                overlay: [0; 4],
            });
        }
    }

    fn drop_blocks(&mut self, around: &Around<'_>) {
        let stream = around.stream;
        stream
            .authority()
            .block_entity_candidates_into(around.partial_tick, &mut self.falling);
        let supplies = supplies(around, self.icons.as_deref());
        for candidate in self.falling.iter().filter(|candidate| candidate.visible) {
            let view = &candidate.view;
            let Some(at) = near(around, view.center) else {
                continue;
            };
            let (block, lit_at) = match view.kind {
                BlockEntityKind::Falling { block_runtime_id } => (
                    supplies.block(block_runtime_id),
                    falling_light(around, view.center, block_runtime_id),
                ),
                BlockEntityKind::PrimedTnt { .. } => {
                    let artwork = self.artwork.loaded().map(|artwork| &artwork.items);
                    let block = with_artwork(artwork, |artwork| {
                        artwork.block_of(NativeEntityClass::Tnt.identifier()?, &supplies)
                    });
                    (block, view.center)
                }
            };
            let model = self.blocks.get(block, |block| {
                let model = block.and_then(|block| {
                    let mode = NetworkIdMode::Sequential;
                    Model::of_item(&DroppedItemModel::of_block(around.assets, mode, block)?)
                });
                Arc::new(model.unwrap_or_else(|| Model::plain([160, 160, 160, 255])))
            });
            self.draws.push(Draw {
                model: Arc::clone(model),
                pose: matrix(dropped_item_transform(at.to_array(), 0.0, view.scale)),
                light: Light::Item(stream.light_level_at(lit_at)),
                overlay: if view.flash { FLASH } else { [0; 4] },
            });
        }
    }

    fn throw_things(&mut self, around: &Around<'_>) {
        let stream = around.stream;
        let artwork = self.artwork.loaded().map(|artwork| &artwork.thrown);
        for (actor, life) in stream.authority().actor_lives() {
            let Some(look) = thrown::look(actor).filter(|_| !life.dead) else {
                continue;
            };
            let Some(position) = actor.interpolated_position(around.partial_tick) else {
                continue;
            };
            let position = position.into_inner();
            let Some(at) = near(around, position) else {
                continue;
            };
            let flight = Flight::of(actor, around.partial_tick);
            let light = Light::Figure(stream.light_level_at(position));
            let facing = Mat4::from_translation(at) * Mat4::from_mat3(around.world_from_camera);
            let mut draw = |model: &Arc<Model>, pose, light, overlay| {
                self.draws.push(Draw {
                    model: Arc::clone(model),
                    pose,
                    light,
                    overlay,
                });
            };
            let item = match look {
                Look::Hidden => continue,
                Look::Card(item) => item,
                Look::Orb => {
                    let value = thrown::number(actor, ActorDataKey::Value);
                    let (middle, scale) = thrown::orb_pose();
                    let pose = Mat4::from_translation(middle.extend(0.0))
                        * facing
                        * Mat4::from_scale(Vec3::splat(scale));
                    let overlay = thrown::orb_overlay(flight.seconds);
                    match artwork.and_then(|artwork| artwork.orb(value)) {
                        Some(model) => draw(model, pose, Light::Own, overlay),
                        None => {
                            let pose = pose * Mat4::from_scale(Vec3::splat(0.5));
                            draw(&self.plain_orb, pose, Light::Own, overlay);
                        }
                    }
                    continue;
                }
                Look::Shape(shape) => {
                    if let Some(parts) = artwork.and_then(|artwork| artwork.parts(shape, &flight)) {
                        for (model, pose) in &parts {
                            let pose = Mat4::from_translation(at) * *pose;
                            draw(model, pose, light, [0; 4]);
                        }
                        continue;
                    }
                    shape.item()
                }
            };
            let variant = thrown::number(actor, ActorDataKey::AuxValueData);
            let look = ItemLook::named(item, u32::try_from(variant).unwrap_or(0));
            let icons = self.icons.as_deref();
            let card = self.cards.get(look, |look| {
                let card =
                    icons.and_then(|icons| Model::card((&item_sprite(look, icons)?).into(), CARD));
                Arc::new(card.unwrap_or_else(|| stand_in(look)))
            });
            draw(card, facing, light, [0; 4]);
        }
    }

    /// The player's arm or what it holds.
    pub fn hand(&mut self, around: &Around<'_>, hand: &HandView) -> Draw {
        let (model, display) = match &hand.item {
            Some(look) => {
                let artwork = self.artwork.loaded().map(|artwork| &artwork.items);
                let supplies = supplies(around, self.icons.as_deref());
                let item = self.held.get(look.clone(), |look| {
                    with_artwork(artwork, |artwork| artwork.held(look, &supplies))
                });
                let display = first_person_display(item.shape, hand.pose, HAND_VISUALS);
                let display = Mat4::from_scale_rotation_translation(
                    display.axis_scale * display.scale,
                    display.rotation,
                    display.translation,
                );
                (Arc::clone(&item.model), display)
            }
            None => (
                Arc::clone(&self.arm),
                legacy_first_person_arm(hand.pose.swing, hand.pose.equip),
            ),
        };
        Draw {
            model,
            pose: Mat4::from_translation(hand.sway.extend(0.0)) * display,
            light: Light::Figure(around.stream.light_level_at(around.eye.to_array())),
            overlay: [0; 4],
        }
    }
}

fn supplies<'a>(around: &Around<'a>, icons: Option<&'a RuntimeIconCatalog>) -> Supplies<'a> {
    Supplies {
        stream: around.stream,
        assets: around.assets,
        icons,
    }
}

/// Asks `artwork`, or an empty one while there is none.
fn with_artwork<T>(artwork: Option<&ItemArtwork>, ask: impl FnOnce(&ItemArtwork) -> T) -> T {
    match artwork {
        Some(artwork) => ask(artwork),
        None => ask(&ItemArtwork::default()),
    }
}

/// The place of `position` around the eye, unless it is too far away to show anything.
fn near(around: &Around<'_>, position: [f32; 3]) -> Option<Vec3> {
    let at = Vec3::from_array(position) - around.eye;
    (at.length_squared() < RADIUS_BLOCKS * RADIUS_BLOCKS).then_some(at)
}

fn matrix(rows: [[f32; 4]; 3]) -> Mat4 {
    let [x, y, z] = rows;
    Mat4::from_cols_array_2d(&[x, y, z, [0.0, 0.0, 0.0, 1.0]]).transpose()
}

/// Where a falling block takes its light from, which is above the blocks that it falls out of.
fn falling_light(around: &Around<'_>, center: [f32; 3], block_runtime_id: i32) -> [f32; 3] {
    let (stream, registries) = (around.stream, around.registries);
    let mode = stream.network_id_mode();
    let id = stream.resolve_block_network_id(u32::from_ne_bytes(block_runtime_id.to_ne_bytes()));
    let Some(name) = registries.block_identifier(mode, id) else {
        return center;
    };
    let world = sim::PaletteWorld::new(
        stream.collision_store(),
        registries.registry(mode),
        stream.current_dimension(),
        Default::default(),
    );
    falling_light_position(center, name, |cell| {
        registries.block_identifier(mode, world.primary_runtime_id(cell).ok()?)
    })
}
