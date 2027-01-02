//! What flies off the things that the player breaks and eats.

use super::*;
use ::particles::{DrawLists, ParticleSystem};
use assets::{
    BlockFlags, BlockOverlay, BlockVisual, ContributorRole, IconEntry, IconSprite, LightProperties,
    Material, RuntimeIconCatalog, TextureArray, TextureMip, TextureRef, encode_icon_catalog,
};

const SAND_COLOR: [u8; 4] = [220, 210, 160, 255];
const STONE_COLOR: [u8; 4] = [125, 125, 125, 255];
const BREAD_COLOR: [u8; 4] = [180, 130, 40, 255];

/// Art in which sand and stone have one color each.
fn painted() -> RuntimeAssets {
    let registry = assets::pinned_block_registry_bytes();
    let version = assets::active_content_registry_protocol();
    let blocks = assets::read_registry_for_protocol(registry, version).unwrap();
    let plain = BlockVisual::diagnostic(BlockFlags::empty(), ContributorRole::Primary);
    let mut visuals = vec![plain; blocks.len()];
    for (material, name) in (0..).zip(["minecraft:sand", "minecraft:stone"]) {
        let block = blocks.iter().rfind(|block| *block.name == *name).unwrap();
        // The diagnostic art has one block already.
        visuals[block.sequential_id as usize - 1].faces = [material; 6];
    }
    let mips = (0..assets::MIP_COUNT).map(|level| {
        let size = assets::TILE_SIZE >> level;
        let colors = [SAND_COLOR, STONE_COLOR];
        let paint = |color: [u8; 4]| color.repeat((size * size) as usize);
        TextureMip {
            size,
            rgba8: colors.into_iter().flat_map(paint).collect(),
        }
    });
    let overlay = BlockOverlay {
        light_properties: vec![LightProperties::OPAQUE_DARK; visuals.len()],
        visuals,
        materials: (0..2)
            .map(|layer| Material {
                texture: TextureRef::new(1, layer).unwrap(),
                ..Material::unvaried()
            })
            .collect(),
        textures: vec![TextureArray {
            layers: 2,
            mips: mips.collect(),
        }],
        ..BlockOverlay::default()
    };
    let assets = RuntimeAssets::diagnostic();
    assets.with_block_overlay(1, &overlay).unwrap()
}

fn icons() -> RuntimeIconCatalog {
    let sprite = IconSprite {
        width: 1,
        height: 1,
        rgba8: BREAD_COLOR.into(),
    };
    let entry = IconEntry {
        identifier: BREAD.into(),
        metadata: 0,
        sprite: 0,
    };
    RuntimeIconCatalog::decode(&encode_icon_catalog([0; 32], &[sprite], &[entry]).unwrap()).unwrap()
}

/// Effects that hang in the air for a while, in as many pieces as the game asks for.
fn effects() -> ParticleSystem {
    let mut system = ParticleSystem::default();
    for (name, atlas, count) in [
        (
            "block_destruct",
            "atlas.terrain",
            "v.emitter_particles_count",
        ),
        ("breaking_item_icon", "atlas.items", "v.num_particles"),
        ("rain_splash_particle", "textures/particle/particles", "1"),
    ] {
        let effect = serde_json::json!({"particle_effect": {
            "description": {
                "identifier": format!("minecraft:{name}"),
                "basic_render_parameters": {"material": "particles_alpha", "texture": atlas}
            },
            "components": {
                "minecraft:emitter_lifetime_once": {},
                "minecraft:emitter_rate_instant": {"num_particles": count},
                "minecraft:particle_lifetime_expression": {"max_lifetime": 1},
                "minecraft:particle_appearance_billboard": {"size": [0.05, 0.05]}
            }
        }});
        assert!(system.register_effect(effect.to_string().as_bytes()));
    }
    system
}

impl Play {
    /// A player who sees what flies through the air.
    pub(super) fn with_particles(mode: PlayerGameMode) -> Self {
        let mut play = Self::with(mode, painted());
        play.particles = Some(Particles::new(effects(), Some(Arc::new(icons()))));
        play
    }

    pub(super) fn flying(&self) -> usize {
        self.particles.as_ref().unwrap().system.live_particles()
    }

    fn shown(&self) -> &DrawLists {
        &self.particles.as_ref().unwrap().shown
    }

    /// Whether anything of this color was ever in the air.
    fn has_seen(&self, color: [u8; 4]) -> bool {
        let pixels = self.particles.as_ref().unwrap().system.atlas().pixels();
        pixels.as_chunks::<4>().0.contains(&color)
    }
}

#[test]
fn a_block_falls_into_its_own_pieces_once() {
    let mut play = Play::with_particles(PlayerGameMode::Creative);
    play.face(WEST_FLOOR);
    play.set_block(AIMED, "minecraft:sand");
    play.tick(10);
    assert_eq!(play.flying(), 0);
    play.tap(Action::Attack);
    let pieces = play.flying();
    assert!(pieces > 0);
    assert!(play.has_seen(SAND_COLOR) && !play.has_seen(STONE_COLOR));
    assert_eq!(
        play.shown().opaque.len(),
        pieces,
        "they fly before the player"
    );
    // The server tells everyone about it.
    play.hear_break(AIMED, "minecraft:sand");
    play.tick(1);
    assert_eq!(play.flying(), pieces);
    // Someone else breaks another one.
    play.hear_break([9, 0, 11], "minecraft:stone");
    play.tick(1);
    assert!(play.flying() > pieces);
    assert!(play.has_seen(STONE_COLOR));
}

#[test]
fn a_block_crumbles_while_the_player_digs() {
    let mut play = Play::with_particles(PlayerGameMode::Survival);
    play.face(WEST_FLOOR);
    play.press(Action::Attack);
    play.tick(10);
    assert!(play.world.interactions.mining.destroying_target().is_some());
    assert!(play.flying() > 0);
    assert!(play.has_seen(STONE_COLOR));
}

#[test]
fn each_bite_drops_crumbs() {
    let mut play = Play::with_particles(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    play.face(UP);
    play.press(Action::Use);
    play.tick(MEAL + 2);
    assert!(play.flying() > 0);
    assert!(play.has_seen(BREAD_COLOR));
}

#[test]
fn nothing_flies_on_in_another_dimension() {
    let mut play = Play::with_particles(PlayerGameMode::Creative);
    play.hear_break(AIMED, "minecraft:sand");
    play.tick(1);
    assert!(play.flying() > 0);
    // One more block breaks just as the player leaves.
    play.hear_break(AIMED, "minecraft:sand");
    play.receive(WorldEvent::ChangeDimension(ChangeDimensionEvent {
        dimension: NETHER_DIMENSION_ID,
        position: EYE,
        respawn: false,
        loading_screen_id: None,
    }));
    play.show();
    assert_eq!(play.flying(), 0);
}

#[test]
fn particles_see_along_the_players_eye() {
    let eye = Vec3::new(1.0, 2.0, 3.0);
    let near = |found: [f32; 3], expected: [f32; 3]| {
        let gap = Vec3::from(found).distance(Vec3::from(expected));
        assert!(gap < 1.0e-5, "{found:?}");
    };
    let view = particles::view(eye, SOUTH, std::f32::consts::FRAC_PI_2, 1.0);
    assert_eq!(view.position, [1.0, 2.0, 3.0]);
    near(view.right, [-1.0, 0.0, 0.0]);
    near(view.up, [0.0, 1.0, 0.0]);
    near(view.forward, [0.0, 0.0, 1.0]);
    // From the middle of a square window to its corner.
    assert!((view.half_diagonal - 2_f32.sqrt().atan()).abs() < 1.0e-6);
}
