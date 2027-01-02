//! Follows block entities from the packets that place them to the models they become.

use super::*;
use crate::session::artwork::entity_shapes;
use crate::session::test_world::Field::{self, Fields, Int, Text};
use crate::session::test_world::{AIR, TestWorld, record};
use assets::block_entity_geometry::textures::AtlasTexture;
use assets::{BlockEntityPlacement, RuntimeAssets};
use protocol::{BlockEventEvent, WorldEvent};
use render_model::{BlockEntityVertex, MIN_DYNAMIC_ATLAS_WIDTH};

const BEACON: &str = "minecraft:beacon";
const BED: &str = "minecraft:bed";
const CHEST: &str = "minecraft:chest";
const END_PORTAL: &str = "minecraft:end_portal";
const HERE: [i32; 3] = [4, 3, 4];
const BESIDE: [i32; 3] = [5, 3, 4];
/// The event with which a server reports how many players look into a container.
const VIEWERS: i32 = 1;
const FRAME_SECONDS: f32 = 0.05;

/// Chests, beams, End portals and cracks that are drawn with one white pixel.
fn plain_models() -> BlockEntityScene {
    let placements = [
        AtlasTexture::EntityBeaconBeam.path(),
        "textures/entity/chest/double_normal",
        "textures/entity/chest/normal",
        AtlasTexture::EntityEndPortal.path(),
        "textures/environment/destroy_stage_5",
        AtlasTexture::EnvironmentEndPortalColors.path(),
    ]
    .map(|name| BlockEntityPlacement {
        name: name.into(),
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    });
    let width = MIN_DYNAMIC_ATLAS_WIDTH;
    let pixels = vec![255; width as usize * 4];
    let carrier =
        assets::encode_block_entity_catalog(b"{}", width, 1, &pixels, &placements).unwrap();
    let mut scene = BlockEntityScene::default();
    scene.install_assets(&RuntimeBlockEntityAssets::decode(&carrier).unwrap());
    scene
}

/// A world and the models in it.
struct Scene {
    world: TestWorld,
    entities: BlockEntities,
    crack: Option<([i32; 3], f32)>,
    font: Option<Arc<RuntimeFontCatalog>>,
    seconds: f64,
}

impl Scene {
    fn new(models: BlockEntityScene) -> Self {
        Self {
            world: TestWorld::new([8.0, 5.0, 8.0]),
            entities: BlockEntities::new(models),
            crack: None,
            font: None,
            seconds: 0.0,
        }
    }

    fn report_viewers(&mut self, position: [i32; 3], count: i32) {
        self.world.receive(WorldEvent::BlockEvent(BlockEventEvent {
            dimension: 0,
            position,
            event_type: VIEWERS,
            event_value: count,
        }));
    }

    fn frame(&mut self) -> BlockEntityFrame {
        self.seconds += f64::from(FRAME_SECONDS);
        let around = Surroundings {
            stream: &self.world.stream,
            registries: &self.world.registries,
            eye: self.world.eye.into(),
            crack: self.crack,
            font: self.font.as_deref(),
            now_seconds: self.seconds,
            frame_seconds: FRAME_SECONDS,
        };
        self.entities.frame(&around).clone()
    }

    /// The models once every lid and book is at rest.
    fn settled(&mut self) -> BlockEntityFrame {
        for _ in 0..40 {
            self.frame();
        }
        self.frame()
    }
}

/// How high `vertices` reach above the block at `HERE`.
fn height(vertices: &[BlockEntityVertex]) -> f32 {
    let top = vertices.iter().map(|vertex| vertex.position[1]);
    top.fold(f32::MIN, f32::max) - HERE[1] as f32
}

#[test]
fn a_chest_shows_until_it_is_removed() {
    let mut scene = Scene::new(plain_models());
    assert!(scene.frame().solid.is_empty());
    scene
        .world
        .set_block_entity(HERE, CHEST, record("Chest", &[]));
    let chest = scene.frame().solid;
    assert!(!chest.is_empty());
    for vertex in chest.iter() {
        for (axis, start) in HERE.into_iter().enumerate() {
            let inside = vertex.position[axis] - start as f32;
            assert!((-0.01..=1.01).contains(&inside), "{vertex:?}");
        }
    }
    scene.world.set_block(HERE, AIR);
    assert!(scene.frame().solid.is_empty());
}

#[test]
fn a_chest_is_open_while_a_player_looks_into_it() {
    let mut scene = Scene::new(plain_models());
    scene
        .world
        .set_block_entity(HERE, CHEST, record("Chest", &[]));
    let closed = height(&scene.settled().solid);
    scene.report_viewers(HERE, 1);
    let opening = height(&scene.frame().solid);
    let open = height(&scene.settled().solid);
    assert!(
        closed < opening && opening < open,
        "{closed} {opening} {open}"
    );
    scene.report_viewers(HERE, 0);
    assert_eq!(height(&scene.settled().solid), closed);
}

#[test]
fn a_double_chest_opens_from_either_half() {
    for clicked in [HERE, BESIDE] {
        let mut scene = Scene::new(plain_models());
        let partner =
            |[x, _, z]: [i32; 3]| record("Chest", &[("pairx", Int(x)), ("pairz", Int(z))]);
        scene.world.set_block_entity(HERE, CHEST, partner(BESIDE));
        scene.world.set_block_entity(BESIDE, CHEST, partner(HERE));
        let closed = height(&scene.settled().solid);
        scene.report_viewers(clicked, 1);
        assert!(height(&scene.settled().solid) > closed, "{clicked:?}");
    }
}

/// The terrain has the board. The font loads after the models.
#[test]
fn a_sign_is_readable_once_the_font_is_there() {
    let mut scene = Scene::new(plain_models());
    let sign = record("Sign", &[("Text", Text("2020"))]);
    scene
        .world
        .set_block_entity(HERE, "minecraft:standing_sign", sign);
    assert!(scene.frame().solid.is_empty());
    scene.font = Some(ui_engine::test_support::fixture_font());
    assert!(!scene.frame().solid.is_empty());
}

#[test]
fn a_breaking_block_cracks() {
    let mut scene = Scene::new(plain_models());
    scene
        .world
        .set_block_entity(HERE, CHEST, record("Chest", &[]));
    assert!(scene.frame().crack.is_empty());
    scene.crack = Some((HERE, 0.5));
    assert!(!scene.frame().crack.is_empty());
    scene.crack = None;
    assert!(scene.frame().crack.is_empty());
}

/// The GPU takes over a scene only when its revision changes.
#[test]
fn a_scene_at_rest_keeps_its_revision() {
    let mut scene = Scene::new(plain_models());
    scene
        .world
        .set_block_entity(HERE, CHEST, record("Chest", &[]));
    let revision = scene.settled().revision;
    assert_eq!(scene.frame().revision, revision);
    scene.world.set_block(BESIDE, "minecraft:stone");
    assert_eq!(scene.frame().revision, revision);
}

/// A world keeps no record of the portals that grew with its End, and the way home is one.
#[test]
fn an_end_portal_shows_with_and_without_a_record() {
    let mut scene = Scene::new(plain_models());
    assert!(scene.frame().portal.is_empty());
    scene.world.set_block(HERE, END_PORTAL);
    let portal = scene.frame().portal;
    assert!(!portal.is_empty());
    scene
        .world
        .set_block_entity(HERE, END_PORTAL, record("EndPortal", &[]));
    assert_eq!(scene.frame().portal, portal);
    scene.world.set_block(HERE, AIR);
    assert!(scene.frame().portal.is_empty());
}

/// How many corners of light beams are white and how many are red.
fn beams(scene: &mut Scene) -> [usize; 2] {
    let beams = scene.frame().overlay;
    let is_red = |[red, _, blue, _]: [f32; 4]| red - blue > 0.1;
    let red = beams.iter().filter(|corner| is_red(corner.color)).count();
    [beams.len() - red, red]
}

#[test]
fn a_beacon_shines_once_it_is_powered() {
    let mut scene = Scene::new(plain_models());
    // Nothing is loaded above that could stop the light.
    let [x, y, z] = [4, 15, 4];
    let beacon = |fields: &[(&str, Field<'_>)]| record("Beacon", fields);
    for (levels, shines) in [(0, false), (1, true)] {
        let record = beacon(&[("Levels", Int(levels))]);
        scene.world.set_block_entity([x, y, z], BEACON, record);
        assert_eq!(beams(&mut scene)[0] > 0, shines, "{levels} levels");
    }
    // Some servers leave the levels to the player's own eyes.
    scene.world.set_block_entity([x, y, z], BEACON, beacon(&[]));
    assert_eq!(beams(&mut scene), [0, 0]);
    for (x, z) in (x - 1..=x + 1).flat_map(|x| (z - 1..=z + 1).map(move |z| (x, z))) {
        scene.world.set_block([x, y - 1, z], "minecraft:iron_block");
    }
    assert!(beams(&mut scene)[0] > 0);
    scene.world.set_block([x, y, z], AIR);
    assert_eq!(beams(&mut scene), [0, 0]);
}

#[test]
fn glass_colors_the_light_of_a_beacon_and_stone_stops_it() {
    let Some(dir) = crate::screens::tests::local_assets() else {
        return;
    };
    let assets = std::fs::read(dir.join(carriers::WORLD.output)).unwrap();
    let assets = Arc::new(RuntimeAssets::decode(&assets).unwrap());
    let mut scene = Scene::new(plain_models());
    scene.world = TestWorld::with_assets(scene.world.eye, assets);
    let [x, y, z] = HERE;
    let record = record("Beacon", &[("Levels", Int(1))]);
    scene.world.set_block_entity(HERE, BEACON, record);
    let free = beams(&mut scene);
    assert!(free[0] > 0 && free[1] == 0, "{free:?}");
    for (above, expected) in [
        ("minecraft:red_stained_glass", [true, true]),
        ("minecraft:stone", [false, false]),
        (AIR, [true, false]),
    ] {
        scene.world.set_block([x, y + 2, z], above);
        assert_eq!(
            beams(&mut scene).map(|corners| corners > 0),
            expected,
            "{above}"
        );
    }
}

#[test]
fn what_a_block_holds_lies_on_it() {
    let mut scene = Scene::new(plain_models());
    let apple = Fields(&[("Name", Text("minecraft:apple")), ("Damage", Int(0))]);
    let beef = Fields(&[("Name", Text("minecraft:beef"))]);
    let poppy = Fields(&[("name", Text("minecraft:poppy"))]);
    for (block, id, fields, held) in [
        (
            "minecraft:frame",
            "ItemFrame",
            vec![("Item", apple)],
            "apple",
        ),
        (
            "minecraft:campfire",
            "Campfire",
            vec![("Item3", beef)],
            "beef",
        ),
        (
            "minecraft:flower_pot",
            "FlowerPot",
            vec![("PlantBlock", poppy)],
            "poppy",
        ),
    ] {
        scene
            .world
            .set_block_entity(HERE, block, record(id, &fields));
        scene.frame();
        let [item] = scene.entities.items() else {
            panic!("{block}: {:?}", scene.entities.items());
        };
        assert_eq!(item.identifier.as_ref(), format!("minecraft:{held}"));
        for (row, block) in item.world_from_item.iter().zip(HERE) {
            assert!(
                (0.0..=1.0).contains(&(row[3] - block as f32)),
                "{block}: {item:?}"
            );
        }
        scene.world.set_block_entity(HERE, block, record(id, &[]));
        scene.frame();
        assert_eq!(scene.entities.items(), [], "{block}");
    }
}

/// Beds and the heads of bosses take their shapes from another file than chests do.
#[test]
fn the_game_files_have_the_models_children_build_with() {
    let Some(dir) = crate::screens::tests::local_assets() else {
        return;
    };
    let shapes = entity_shapes(&dir).unwrap();
    for (block, id, fields) in [
        (CHEST, "Chest", &[] as &[(&str, Field<'_>)]),
        ("minecraft:ender_chest", "EnderChest", &[]),
        (BED, "Bed", &[("color", Int(14))]),
        ("minecraft:pink_shulker_box", "ShulkerBox", &[]),
        ("minecraft:standing_banner", "Banner", &[("Base", Int(4))]),
        ("minecraft:creeper_head", "Skull", &[]),
        ("minecraft:dragon_head", "Skull", &[]),
        ("minecraft:enchanting_table", "EnchantTable", &[]),
        ("minecraft:decorated_pot", "DecoratedPot", &[]),
        ("minecraft:frame", "ItemFrame", &[]),
    ] {
        let mut scene = Scene::new(BlockEntities::load(&dir, Some(&shapes)).unwrap().scene);
        scene
            .world
            .set_block_entity(HERE, block, record(id, fields));
        let frame = scene.frame();
        assert!(!frame.solid.is_empty(), "{block}");
    }
}

#[test]
fn a_bed_is_red_until_its_record_names_a_color() {
    let Some(dir) = crate::screens::tests::local_assets() else {
        return;
    };
    let shapes = entity_shapes(&dir).unwrap();
    let mut scene = Scene::new(BlockEntities::load(&dir, Some(&shapes)).unwrap().scene);
    let mut bed = |color: Option<i32>| {
        scene.world.set_block(HERE, AIR);
        scene.world.set_block(HERE, BED);
        if let Some(color) = color {
            let record = record("Bed", &[("color", Int(color))]);
            scene.world.set_block_entity(HERE, BED, record);
        }
        let corners = scene.frame().solid;
        corners.iter().map(|corner| corner.uv).collect::<Vec<_>>()
    };
    let (unnamed, red, blue) = (bed(None), bed(Some(14)), bed(Some(11)));
    assert!(!unnamed.is_empty());
    assert_eq!(unnamed, red);
    assert_ne!(unnamed, blue);
}
