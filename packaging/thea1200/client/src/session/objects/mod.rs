//! Items in the hand and on the ground, falling blocks and thrown things, as they look right now.

mod cache;
mod draws;
mod items;
#[cfg(test)]
mod tests;
mod thrown;

pub use draws::Objects;
pub use items::ItemLook;

use crate::gles::entities::Figure;
use assets::facts::entity::NativeEntityClass;
use assets::{RuntimeAssets, RuntimeEntityAssets};
use chunk_pipeline::WorldStream;
use client_world::ActorSnapshot;
use gameplay::movement::PhysicsCollisionRegistries;
use glam::{Mat3, Vec2, Vec3};
use items::ItemArtwork;
use protocol::ActorKind;
use render_api::CombatVisuals;
use render_model::block_entity::PreparedHeldBlockModels;
use render_model::equipment::FirstPersonHand;
use std::path::Path;
use thrown::ThrownArtwork;

/// The hand moves as in current Bedrock, so that a tool does not dip whenever it wears.
pub const HAND_VISUALS: CombatVisuals = CombatVisuals::Modern;

/// The world that a frame shows, and from where.
#[derive(Clone, Copy)]
pub struct Around<'a> {
    pub stream: &'a WorldStream,
    pub registries: &'a PhysicsCollisionRegistries,
    pub assets: &'a RuntimeAssets,
    pub eye: Vec3,
    /// Turns what the camera sees into the axes of the world.
    pub world_from_camera: Mat3,
    /// Degrees.
    pub yaw: f32,
    pub partial_tick: f32,
}

/// What the player's hand does.
#[derive(Clone, Debug)]
pub struct HandView {
    /// What it holds.
    pub item: Option<ItemLook>,
    pub pose: FirstPersonHand,
    /// How far walking moves it to the right and up, in blocks.
    pub sway: Vec2,
}

/// What the files tell about objects. Without any, most items still have their picture.
#[derive(Default)]
pub struct ObjectArtwork {
    items: ItemArtwork,
    thrown: ThrownArtwork,
}

impl ObjectArtwork {
    /// Reads the pictures of thrown things in `assets_dir`. `special` has the models of chests,
    /// heads and their like.
    pub fn load(
        assets_dir: &Path,
        entities: &RuntimeEntityAssets,
        special: Option<PreparedHeldBlockModels>,
    ) -> Self {
        let thrown = ThrownArtwork::load(assets_dir, entities);
        Self {
            items: ItemArtwork::new(entities, special),
            thrown: thrown.unwrap_or_else(|error| {
                eprintln!("arrows and orbs show as items: {error:#}");
                ThrownArtwork::default()
            }),
        }
    }
}

/// How far from the eye players and creatures show.
const FIGURE_RADIUS_BLOCKS: f32 = 110.0;

/// Everyone and everything around the eye that no model shows, except the player.
pub fn figures<'a>(around: &Around<'a>) -> impl Iterator<Item = Figure> + use<'a> {
    let (eye, partial_tick) = (around.eye, around.partial_tick);
    let authority = around.stream.authority();
    let player = authority.local_player_runtime_id();
    authority.actor_lives().filter_map(move |(actor, life)| {
        if actor.runtime_id == player || life.dead || has_model(actor) {
            return None;
        }
        let position = actor.interpolated_position(partial_tick)?.into_inner();
        let feet = Vec3::from_array(position) - eye;
        let near = feet.length_squared() < FIGURE_RADIUS_BLOCKS * FIGURE_RADIUS_BLOCKS;
        near.then_some(Figure {
            feet,
            yaw: actor.yaw,
            is_player: matches!(actor.kind, ActorKind::Player { .. }),
        })
    })
}

/// Whether [`Objects::frame`] takes care of `actor`.
fn has_model(actor: &ActorSnapshot) -> bool {
    use NativeEntityClass::{FallingBlock, Item, Tnt};
    matches!(actor.entity_fact.native_class, Item | FallingBlock | Tnt)
        || thrown::look(actor).is_some()
}
