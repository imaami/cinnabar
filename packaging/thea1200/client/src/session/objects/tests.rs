//! Follows items and thrown things from what a server sends to what a frame draws.

use super::draws::FLASH;
use super::*;
use crate::gles::objects::{Draw, Light};
use crate::loader::Loader;
use crate::model::Model;
use crate::screens::tests::{icons, local_assets};
use crate::session::artwork;
use crate::session::test_world::{PLAYER, TestWorld, wire_id};
use assets::{IconEntry, IconSprite, RuntimeIconCatalog, encode_icon_catalog};
use block_entity_presentation::describe::{HeldItem, PlantBlock};
use block_entity_presentation::placed_items::{cooking, framed, potted};
use protocol::{
    ActorEvent, ActorMetadata, ActorMetadataValue, ActorSpawnEvent, ItemRegistryEntry,
    ItemRegistryEvent, NetworkItemStack, WorldEvent,
};
use protocol_ids::ActorDataKey;
use render_model::{ItemFrameModel, StaticItemPlacement};
use std::sync::Arc;
use test_time::eventually;

const EYE: [f32; 3] = [8.5, 8.0, 8.5];
const AHEAD: [f32; 3] = [8.5, 8.0, 10.5];
/// Where a frame hangs, and the side that it shows its item to.
const FRAME: [i32; 3] = [8, 8, 11];
const NORTH: u8 = 2;
const POTION: &str = "minecraft:potion";
const SPLASH_POTION: &str = "minecraft:splash_potion";
const SWIFTNESS: u32 = 14;
const STRENGTH: u32 = 31;
const BLUE: [u8; 4] = [40, 90, 250, 255];
const RED: [u8; 4] = [250, 40, 30, 255];

/// A player who looks at what the server puts into the air.
struct Scene {
    world: TestWorld,
    registry: Arc<[ItemRegistryEntry]>,
    assets: RuntimeAssets,
    objects: Objects,
    last_id: u64,
}

impl Scene {
    fn new(icons: RuntimeIconCatalog) -> Self {
        Self::with(
            Arc::new(icons),
            RuntimeAssets::diagnostic(),
            Loader::default(),
        )
    }

    /// The game's own pictures and models, if they are there.
    fn real() -> Option<Self> {
        let dir = local_assets()?;
        let world = std::fs::read(dir.join(assets::carriers::WORLD.output)).unwrap();
        let world = RuntimeAssets::decode(&world).unwrap();
        let mut artwork = artwork::load(Some(&dir), None, [].into(), None).objects;
        assert!(artwork.wait().is_some());
        Some(Self::with(icons(&dir), world, artwork))
    }

    fn with(
        icons: Arc<RuntimeIconCatalog>,
        assets: RuntimeAssets,
        artwork: Loader<ObjectArtwork>,
    ) -> Self {
        let mut world = TestWorld::new(EYE);
        let registry = protocol::vanilla_item_registry();
        assert!(world.stream.seed_item_registry(ItemRegistryEvent {
            entries: Arc::clone(&registry),
        }));
        let arm = Arc::new(Model::plain([200, 150, 120, 255]));
        Self {
            world,
            registry,
            assets,
            objects: Objects::new(Some(icons), artwork, arm),
            last_id: PLAYER,
        }
    }

    fn spawn(&mut self, kind: ActorKind, held: NetworkItemStack, data: &[(ActorDataKey, i32)]) {
        self.last_id += 1;
        let metadata = data.iter().map(|(key, value)| ActorMetadata {
            key: key.wire_value(),
            value: ActorMetadataValue::Int(*value),
        });
        let event = ActorEvent::Spawn(ActorSpawnEvent {
            dimension: 0,
            unique_id: self.last_id as i64,
            runtime_id: self.last_id,
            kind,
            position: AHEAD,
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            head_yaw: 0.0,
            body_yaw: 0.0,
            held_item: held,
            metadata: metadata.collect(),
            attributes: [].into(),
            properties: [].into(),
            links: [].into(),
        });
        self.world.receive(WorldEvent::Actor(event));
    }

    /// Lets the thing `identifier` appear.
    fn send(&mut self, identifier: &str, data: &[(ActorDataKey, i32)]) {
        let identifier = identifier.into();
        let kind = ActorKind::Entity { identifier };
        self.spawn(kind, NetworkItemStack::empty(), data);
    }

    /// Lets `count` items lie there.
    fn lay(&mut self, identifier: &str, metadata: u32, count: u16) {
        let item = self.stack(identifier, metadata, count);
        let kind = ActorKind::Entity {
            identifier: "minecraft:item".into(),
        };
        self.spawn(kind, item, &[]);
    }

    fn stack(&self, identifier: &str, metadata: u32, count: u16) -> NetworkItemStack {
        let mut entries = self.registry.iter();
        let entry = entries.find(|entry| entry.identifier.as_ref() == identifier);
        NetworkItemStack {
            network_id: entry.unwrap().network_id,
            metadata,
            count,
            stack_network_id: 1,
            block_runtime_id: self.block_id(identifier),
            ..NetworkItemStack::empty()
        }
    }

    /// The server's number for the block `identifier`, or 0.
    fn block_id(&self, identifier: &str) -> i32 {
        wire_id(&self.world.stream, identifier).unwrap_or_default() as i32
    }

    fn clear(&mut self) {
        for unique_id in PLAYER + 1..=self.last_id {
            let gone = protocol::ActorRemoveEvent {
                dimension: 0,
                unique_id: unique_id as i64,
            };
            self.world
                .receive(WorldEvent::Actor(ActorEvent::Remove(gone)));
        }
    }

    /// What a frame draws, and the simple figures in it.
    fn frame(&mut self) -> (Vec<Draw>, usize) {
        let around = around(&self.world, &self.assets);
        let draws = self.objects.frame(&around, &[]).to_vec();
        (draws, figures(&around).count())
    }

    /// How an item that lies on a block shows, if it does.
    fn on_block(&mut self, item: StaticItemPlacement) -> Option<Draw> {
        let around = around(&self.world, &self.assets);
        let draws = self.objects.frame(&around, &[item]);
        assert!(draws.len() < 2, "{draws:?}");
        draws.first().cloned()
    }

    /// How `identifier` shows in a frame that hangs on a wall ahead.
    fn framed(&mut self, identifier: &str, metadata: u32, glow: bool) -> Option<Draw> {
        let frame = ItemFrameModel {
            glow,
            outward: NORTH,
            full_face: false,
            map: None,
        };
        let item = framed(
            &contents(identifier, metadata),
            FRAME,
            &frame,
            0.0,
            &self.world.stream,
        );
        self.on_block(item.expect("no map"))
    }

    /// The only thing that a frame draws.
    fn only_draw(&mut self) -> Draw {
        let (draws, figures) = self.frame();
        assert_eq!((draws.len(), figures), (1, 0), "{draws:?}");
        draws.into_iter().next().unwrap()
    }

    /// What the hand shows while it holds `identifier`, or nothing.
    fn hand(&mut self, identifier: Option<(&str, u32)>) -> Draw {
        let item = identifier.map(|(identifier, metadata)| ItemLook {
            identifier: identifier.into(),
            metadata,
            block_runtime_id: self.block_id(identifier),
        });
        let pose = FirstPersonHand {
            swing: 0.0,
            equip: 1.0,
            consume: None,
            aspect: 1.5,
        };
        let sway = Vec2::ZERO;
        let around = around(&self.world, &self.assets);
        let hand = HandView { item, pose, sway };
        self.objects.hand(&around, &hand)
    }
}

/// An item as the record of a block keeps it.
fn contents(identifier: &str, metadata: u32) -> HeldItem {
    HeldItem {
        identifier: identifier.into(),
        metadata,
        shield_pattern: None,
        trim: None,
    }
}

/// The corners of the box that `draw` fills, seen from the eye.
fn corners(draw: &Draw) -> [Vec3; 2] {
    let positions = draw.model.vertices.iter().map(|vertex| vertex.position);
    let points = positions.map(|position| draw.pose.transform_point3(position.into()));
    points.fold([Vec3::MAX, Vec3::MIN], |[low, high], point| {
        [low.min(point), high.max(point)]
    })
}

fn around<'a>(world: &'a TestWorld, assets: &'a RuntimeAssets) -> Around<'a> {
    Around {
        stream: &world.stream,
        registries: &world.registries,
        assets,
        eye: EYE.into(),
        world_from_camera: Mat3::IDENTITY,
        yaw: 0.0,
        partial_tick: 0.0,
    }
}

/// Pictures of a single color for some items.
fn colors(items: &[(&str, u32, [u8; 4])]) -> RuntimeIconCatalog {
    let sprites = items.iter().map(|(.., color)| IconSprite {
        width: 2,
        height: 2,
        rgba8: color.repeat(4).into(),
    });
    let sprites: Vec<_> = sprites.collect();
    let entries = items.iter().zip(0..);
    let entries = entries.map(|((identifier, metadata, _), sprite)| IconEntry {
        identifier: (*identifier).into(),
        metadata: *metadata,
        sprite,
    });
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by(|a, b| (&a.identifier, a.metadata).cmp(&(&b.identifier, b.metadata)));
    let catalog = encode_icon_catalog([1; 32], &sprites, &entries).unwrap();
    RuntimeIconCatalog::decode(&catalog).unwrap()
}

/// Both potions in the hand, on the ground and flying.
fn potions(scene: &mut Scene) -> [[Arc<Model>; 2]; 3] {
    let held = [SWIFTNESS, STRENGTH].map(|kind| scene.hand(Some((POTION, kind))).model);
    let lying = [SWIFTNESS, STRENGTH].map(|kind| {
        scene.clear();
        scene.lay(POTION, kind, 1);
        scene.only_draw().model
    });
    let flying = [SWIFTNESS, STRENGTH].map(|kind| {
        scene.clear();
        scene.send(SPLASH_POTION, &[(ActorDataKey::AuxValueData, kind as i32)]);
        scene.only_draw().model
    });
    [held, lying, flying]
}

#[test]
fn every_potion_keeps_its_color_in_the_hand_on_the_ground_and_in_the_air() {
    let mut scene = Scene::new(colors(&[
        (POTION, SWIFTNESS, BLUE),
        (POTION, STRENGTH, RED),
        (SPLASH_POTION, SWIFTNESS, BLUE),
        (SPLASH_POTION, STRENGTH, RED),
    ]));
    for [swiftness, strength] in potions(&mut scene) {
        assert_eq!(swiftness.pictures, BLUE.repeat(4));
        assert_eq!(strength.pictures, RED.repeat(4));
    }

    let Some(mut scene) = Scene::real() else {
        return;
    };
    for [swiftness, strength] in potions(&mut scene) {
        assert_ne!(swiftness.pictures, strength.pictures);
    }
}

#[test]
fn only_people_and_creatures_look_like_people() {
    let mut scene = Scene::new(colors(&[]));
    let block = scene.block_id("minecraft:gravel");
    let things = [
        (
            "minecraft:falling_block",
            vec![(ActorDataKey::Variant, block)],
        ),
        ("minecraft:tnt", vec![(ActorDataKey::FuseTime, 80)]),
        ("minecraft:snowball", vec![]),
        ("minecraft:arrow", vec![]),
        ("minecraft:fireworks_rocket", vec![]),
        ("minecraft:wind_charge_projectile", vec![]),
        ("minecraft:ender_crystal", vec![]),
        ("minecraft:xp_orb", vec![(ActorDataKey::Value, 3)]),
    ];
    for (thing, data) in things {
        scene.clear();
        scene.send(thing, &data);
        // A falling block waits until the terrain can have lost it.
        eventually(thing, || scene.frame().0.len() == 1);
        assert_eq!(scene.frame().1, 0, "{thing}");
    }
    scene.clear();
    scene.lay("minecraft:stick", 0, 1);
    scene.only_draw();

    scene.clear();
    scene.send("minecraft:lightning_bolt", &[]);
    let (draws, figures) = scene.frame();
    assert_eq!((draws.len(), figures), (0, 0));

    scene.send("minecraft:cow", &[]);
    let kind = ActorKind::Player {
        uuid: [7; 16],
        username: "Friend".into(),
    };
    scene.spawn(kind, NetworkItemStack::empty(), &[]);
    let (draws, figures) = scene.frame();
    assert_eq!((draws.len(), figures), (0, 2));
}

#[test]
fn a_large_stack_is_a_pile_of_one_model() {
    let mut scene = Scene::new(colors(&[("minecraft:stick", 0, RED)]));
    scene.lay("minecraft:stick", 0, 64);
    let (pile, _) = scene.frame();
    assert!(pile.len() > 2, "{}", pile.len());
    for copies in pile.windows(2) {
        assert!(Arc::ptr_eq(&copies[0].model, &copies[1].model));
        assert_ne!(copies[0].pose, copies[1].pose);
    }
    // A new model every frame would have to travel to the GPU every frame.
    let (next, _) = scene.frame();
    assert!(Arc::ptr_eq(&pile[0].model, &next[0].model));
}

#[test]
fn a_framed_item_hangs_in_front_of_the_wall_and_turns_its_picture_to_the_room() {
    let mut scene = Scene::new(colors(&[
        (POTION, SWIFTNESS, BLUE),
        (POTION, STRENGTH, RED),
    ]));
    for (kind, color) in [(SWIFTNESS, BLUE), (STRENGTH, RED)] {
        let draw = scene.framed(POTION, kind, false).expect("a picture");
        assert_eq!(draw.model.pictures, color.repeat(4));
        let [low, high] = corners(&draw).map(|corner| corner + Vec3::from_array(EYE));
        let (middle, size) = ((low + high) / 2.0, high - low);
        let wall = Vec3::new(8.5, 8.5, FRAME[2] as f32 + 1.0);
        assert!(
            (middle - wall)
                .abs()
                .cmple(Vec3::new(0.01, 0.01, 0.1))
                .all(),
            "{middle}"
        );
        assert!((0.4..0.9).contains(&size.x) && size.x == size.y, "{size}");
        assert!(draw.pose.transform_vector3(Vec3::Z).z < 0.0);
    }
    // A frame sheds no light, but what is in a glowing one is never dark.
    let light = |draw: Option<Draw>| draw.unwrap().light;
    assert_eq!(
        light(scene.framed(POTION, STRENGTH, true)),
        Light::Item((15, 15))
    );
    let dim = scene
        .world
        .stream
        .light_level_at(FRAME.map(|axis| axis as f32 + 0.5));
    assert_eq!(
        light(scene.framed(POTION, STRENGTH, false)),
        Light::Item(dim)
    );
}

#[test]
fn an_item_on_a_far_block_or_without_a_picture_does_not_show() {
    let mut scene = Scene::new(colors(&[(POTION, SWIFTNESS, BLUE)]));
    let on_fire = |block| {
        let food = [Some(contents(POTION, SWIFTNESS)), None, None, None];
        cooking(&food, block, 0.0).next().unwrap()
    };
    assert!(scene.on_block(on_fire([8, 8, 11])).is_some());
    assert!(scene.on_block(on_fire([8, 8, 99])).is_none());
    assert!(scene.framed("minecraft:stick", 0, false).is_none());
}

#[test]
fn a_frame_shows_blocks_as_small_cubes_and_a_pot_shows_its_plant() {
    let Some(mut scene) = Scene::real() else {
        return;
    };
    let size = |draw: &Draw| {
        let [low, high] = corners(draw);
        high - low
    };
    for block in ["cobblestone", "grass_block", "tnt"] {
        let draw = scene
            .framed(&format!("minecraft:{block}"), 0, false)
            .unwrap();
        let size = size(&draw);
        assert!(
            (size - Vec3::splat(size.x)).length() < 0.01,
            "{block}: {size}"
        );
        assert!((0.2..0.4).contains(&size.x), "{block}: {size}");
    }
    // Only whole blocks do. A campfire shows even those as pictures.
    for item in ["oak_stairs", "chest", "diamond_sword"] {
        let draw = scene
            .framed(&format!("minecraft:{item}"), 0, false)
            .unwrap();
        let size = size(&draw);
        assert!(size.z < size.x / 8.0 && size.x > 0.3, "{item}: {size}");
    }

    let plants = ["poppy", "dandelion", "stone"].map(|name| {
        let plant = PlantBlock {
            identifier: format!("minecraft:{name}").into(),
            states: Default::default(),
        };
        let plant = potted(&plant, FRAME, &scene.world.registries)?;
        scene.on_block(plant)
    });
    let [poppy, dandelion, stone] = plants;
    for plant in [&poppy, &dandelion] {
        let [low, high] = corners(plant.as_ref().unwrap()).map(|at| at + Vec3::from_array(EYE));
        let pot = Vec3::from_array(FRAME.map(|axis| axis as f32));
        let inside = low.cmpge(pot).all() && high.cmple(pot + Vec3::ONE).all();
        assert!(inside, "{low} {high}");
        assert!(high.y > pot.y + 0.5, "{high}");
    }
    assert_ne!(
        poppy.unwrap().model.pictures,
        dandelion.unwrap().model.pictures
    );
    assert!(stone.is_none());
}

#[test]
fn lit_tnt_blinks() {
    let mut scene = Scene::new(colors(&[]));
    let mut overlays = Vec::new();
    for fuse in [1, 6, 11] {
        scene.clear();
        scene.send("minecraft:tnt", &[(ActorDataKey::FuseTime, fuse)]);
        overlays.push(scene.only_draw().overlay);
    }
    assert_eq!(overlays, [FLASH, [0; 4], FLASH]);
}

#[test]
fn an_empty_hand_shows_the_players_arm() {
    let mut scene = Scene::new(colors(&[(POTION, SWIFTNESS, BLUE)]));
    let arm = Arc::clone(&scene.objects.arm);
    assert!(Arc::ptr_eq(&scene.hand(None).model, &arm));
    let potion = scene.hand(Some((POTION, SWIFTNESS)));
    assert!(!Arc::ptr_eq(&potion.model, &arm));
}

#[test]
fn blocks_are_solid_and_other_items_are_flat() {
    let Some(mut scene) = Scene::real() else {
        return;
    };
    // How thick an item on the ground is, in 16ths of its width.
    let thickness = |scene: &mut Scene, identifier: &str| {
        scene.clear();
        scene.lay(identifier, 0, 1);
        let model = scene.only_draw().model;
        let extent = |axis: usize| {
            let along = model.vertices.iter().map(|vertex| vertex.position[axis]);
            along.clone().fold(f32::MIN, f32::max) - along.fold(f32::MAX, f32::min)
        };
        (extent(0).min(extent(2)) / extent(0).max(extent(2)) * 16.0).round()
    };
    for block in ["cobblestone", "chest", "creeper_head"] {
        let thickness = thickness(&mut scene, &format!("minecraft:{block}"));
        assert!(thickness > 12.0, "{block}: {thickness}");
    }
    for item in ["poppy", "torch", "diamond_pickaxe"] {
        let thickness = thickness(&mut scene, &format!("minecraft:{item}"));
        assert!(thickness < 2.0, "{item}: {thickness}");
    }
}

#[test]
fn things_with_a_shape_of_their_own_show_it() {
    let Some(mut scene) = Scene::real() else {
        return;
    };
    for (thing, parts) in [
        ("minecraft:arrow", 1),
        ("minecraft:fireworks_rocket", 1),
        ("minecraft:ender_crystal", 3),
    ] {
        scene.clear();
        scene.send(thing, &[]);
        let (draws, _) = scene.frame();
        assert_eq!(draws.len(), parts, "{thing}");
        assert!(draws.iter().all(|draw| draw.model.vertices.len() > 6));
    }
    let orbs = [1, 3, 2_000].map(|value| {
        scene.clear();
        scene.send("minecraft:xp_orb", &[(ActorDataKey::Value, value)]);
        scene.only_draw().model
    });
    assert_ne!(orbs[0].pictures, orbs[1].pictures);
    assert_ne!(orbs[1].pictures, orbs[2].pictures);

    let falling = ["minecraft:gravel", "minecraft:sand"].map(|block| {
        scene.clear();
        let block = scene.block_id(block);
        scene.send("minecraft:falling_block", &[(ActorDataKey::Variant, block)]);
        eventually("the block to fall", || scene.frame().0.len() == 1);
        scene.only_draw().model
    });
    assert_ne!(falling[0].pictures, falling[1].pictures);
}
