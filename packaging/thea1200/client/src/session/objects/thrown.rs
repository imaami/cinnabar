//! Arrows, eggs, orbs and the other things in the world that are neither items nor alive.

use crate::model::{Model, Picture};
use actor_animation::AnimatedActor;
use anyhow::{Context, Result};
use assets::facts::entity::NativeEntityClass;
use assets::facts::{
    ARROW_IDENTIFIER, END_CRYSTAL_IDENTIFIER, FIREWORK_ROCKET_IDENTIFIER, WIND_CHARGE_IDENTIFIER,
    thrown_item,
};
use assets::{RuntimeEntityAssets, carriers, read_actor_textures};
use client_world::ActorSnapshot;
use glam::{Mat4, Vec2, Vec3};
use protocol::{ActorKind, ActorMetadataValue};
use protocol_ids::{ActorDataKey, ActorFlag};
use render_model::equipment::{BoneChannels, authored_rotation};
use render_model::{EntityRigId, entity_geometry, find_geometry_index, resolve_geometry_bones};
use simulation_clock::TICKS_PER_SECOND;
use std::f32::consts::PI;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

/// How something looks that is neither an item nor alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The picture of this item, which always faces the camera.
    Card(&'static str),
    Shape(Shape),
    Orb,
    /// Not at all.
    Hidden,
}

/// A thing with a model of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Arrow,
    Rocket,
    WindCharge,
    Crystal,
}

/// How `actor` looks, unless it is a player, a creature or something unknown.
pub fn look(actor: &ActorSnapshot) -> Option<Look> {
    match &actor.kind {
        ActorKind::Entity { identifier } => look_of(actor.entity_fact.native_class, identifier),
        _ => None,
    }
}

fn look_of(class: NativeEntityClass, identifier: &str) -> Option<Look> {
    Some(match class {
        NativeEntityClass::XpOrb => Look::Orb,
        NativeEntityClass::AreaEffectCloud | NativeEntityClass::LightningBolt => Look::Hidden,
        _ => {
            let item = thrown_item(identifier)?;
            let mut shapes = Shape::ALL.into_iter();
            match shapes.find(|shape| shape.item() == item) {
                Some(shape) => Look::Shape(shape),
                None => Look::Card(item),
            }
        }
    })
}

impl Shape {
    const ALL: [Self; 4] = [Self::Arrow, Self::Rocket, Self::WindCharge, Self::Crystal];

    const fn geometry(self) -> &'static str {
        match self {
            Self::Arrow => "geometry.arrow",
            Self::Rocket => "geometry.fireworks_rocket",
            Self::WindCharge => "geometry.wind_charge",
            Self::Crystal => "geometry.ender_crystal",
        }
    }

    const fn picture(self) -> &'static str {
        match self {
            Self::Arrow => "textures/entity/arrows",
            Self::Rocket => "textures/entity/fireworks",
            Self::WindCharge => "textures/entity/wind_charge",
            Self::Crystal => "textures/entity/endercrystal/endercrystal",
        }
    }

    /// The item that the thing comes from, which stands for it where its model is missing.
    pub const fn item(self) -> &'static str {
        match self {
            Self::Arrow => ARROW_IDENTIFIER,
            Self::Rocket => FIREWORK_ROCKET_IDENTIFIER,
            Self::WindCharge => WIND_CHARGE_IDENTIFIER,
            Self::Crystal => END_CRYSTAL_IDENTIFIER,
        }
    }

    /// How the thing's own animation moves `bone`, and `None` to hide it.
    fn channels(self, bone: &str, flight: &Flight) -> Option<BoneChannels> {
        let along = [flight.shake - flight.pitch, -flight.yaw, 0.0];
        let life = flight.seconds;
        Some(match (self, bone) {
            (Self::Arrow, _) => BoneChannels {
                rotation: along,
                scale: [0.7, 0.7, 0.9],
                ..Default::default()
            },
            (Self::Rocket, _) => BoneChannels {
                translation: [0.0, -3.5, 0.0],
                rotation: along,
                scale: [0.6; 3],
            },
            (Self::WindCharge, _) if life < 0.2 => return None,
            (Self::WindCharge, "wind") => BoneChannels {
                rotation: [0.0, -life * 320.0, 0.0],
                ..Default::default()
            },
            (Self::WindCharge, "wind_charge") => BoneChannels {
                rotation: [0.0, life * 320.0, 0.0],
                ..Default::default()
            },
            (Self::WindCharge, _) => BoneChannels::default(),
            (Self::Crystal, "base") if !flight.shows_bottom => return None,
            (Self::Crystal, "base") => BoneChannels::default(),
            (Self::Crystal, _) => {
                let wave = (life * 230.0 + flight.offset).to_radians().sin();
                let turn = 14.5 - life * 60.0 + flight.offset;
                let (height, scale) = match bone {
                    "outerglass" => (16.0 + wave * 8.0, 1.0),
                    _ => (0.0, 0.875),
                };
                let tilt = if bone == "crystal" { 219.2 } else { 39.2 };
                BoneChannels {
                    translation: [0.0, height, 0.0],
                    rotation: [tilt, turn, -39.2],
                    scale: [scale; 3],
                }
            }
        })
    }
}

/// Where a thing is and how it moves, as its animation reads it. Angles are in degrees.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flight {
    pub pitch: f32,
    pub yaw: f32,
    /// How long it has existed.
    pub seconds: f32,
    /// How an arrow that just hit something still trembles.
    pub shake: f32,
    /// Keeps things that came at the same time from moving in step.
    pub offset: f32,
    /// Whether an End crystal stands on its bedrock base.
    pub shows_bottom: bool,
}

impl Flight {
    /// The flight of `actor`, `partial_tick` of the way from its last tick to the next.
    pub fn of(actor: &ActorSnapshot, partial_tick: f32) -> Self {
        let from = actor.previous_pose;
        let between = |from: f32, to: f32| {
            let turn = (to - from + 180.0).rem_euclid(360.0) - 180.0;
            from + turn * partial_tick
        };
        let shake = actor.status.shake_time as f32 - partial_tick;
        Self {
            pitch: between(from.pitch, actor.pitch),
            yaw: between(from.yaw, actor.yaw),
            seconds: (actor.status.age_ticks as f32 + partial_tick) / TICKS_PER_SECOND as f32,
            shake: if shake > 0.0 {
                -(shake * 200.0).to_radians().sin() * shake
            } else {
                0.0
            },
            offset: (actor.runtime_id.wrapping_mul(97) % 360) as f32,
            shows_bottom: AnimatedActor::flag(actor, ActorFlag::ShowBottom.wire_value()),
        }
    }
}

/// The number in `actor`'s data under `key`, or 0.
pub fn number(actor: &ActorSnapshot, key: ActorDataKey) -> i32 {
    match actor.metadata.get(&key.wire_value()) {
        Some(ActorMetadataValue::Byte(value)) => (*value).into(),
        Some(ActorMetadataValue::Short(value)) => (*value).into(),
        Some(ActorMetadataValue::Int(value)) => *value,
        _ => 0,
    }
}

/// One rigid part of a thing.
struct Bone {
    name: Box<str>,
    /// Which earlier bone carries it.
    parent: Option<usize>,
    pivot: Vec3,
    model: Option<Arc<Model>>,
}

/// The experience that an orb of each picture but the last can hold.
const ORB_VALUES: [i32; 10] = [2, 6, 16, 36, 72, 148, 306, 616, 1236, 2476];
const ORB_PICTURE: &str = "textures/entity/experience_orb";
/// How many orbs the picture shows side by side, and the size of each in texels.
const ORB_COLUMNS: usize = 4;
const ORB_SIDE: usize = 16;
/// An orb is drawn this much smaller than its model of one block.
const ORB_SCALE: f32 = 0.3;

/// The models of things.
#[derive(Default)]
pub struct ThrownArtwork {
    shapes: [Vec<Bone>; Shape::ALL.len()],
    orbs: Vec<Arc<Model>>,
}

impl ThrownArtwork {
    /// Takes the shapes from `entities` and their pictures from `assets_dir`.
    pub fn load(assets_dir: &Path, entities: &RuntimeEntityAssets) -> Result<Self> {
        let path = assets_dir.join(carriers::ACTOR.output);
        let file = File::open(&path).with_context(|| format!("read {}", path.display()))?;
        let [first, second, third, fourth] = Shape::ALL.map(Shape::picture);
        let paths = [first, second, third, fourth, ORB_PICTURE];
        let [pictures @ .., orbs] =
            read_actor_textures(&mut BufReader::new(file), entities, paths)?;
        let mut shapes = Shape::ALL.into_iter().zip(&pictures);
        let orbs = orbs.map(|sheet| orb_models((&sheet).into()));
        Ok(Self {
            shapes: std::array::from_fn(|_| {
                let (shape, picture) = shapes.next()?;
                bones(entities, shape.geometry(), picture.as_ref()?.into())
            })
            .map(Option::unwrap_or_default),
            orbs: orbs.flatten().unwrap_or_default(),
        })
    }

    /// The parts of `shape` and where they are around the thing's position. There are none if its
    /// files are missing.
    pub fn parts(&self, shape: Shape, flight: &Flight) -> Option<Vec<(Arc<Model>, Mat4)>> {
        let bones = &self.shapes[shape as usize];
        let mut poses: Vec<Option<Mat4>> = Vec::with_capacity(bones.len());
        let mut parts = Vec::new();
        for bone in bones {
            let carrier = match bone.parent {
                Some(parent) => poses[parent],
                None => Some(Mat4::from_rotation_y(PI)),
            };
            let pose = carrier.and_then(|carrier| {
                let channels = shape.channels(&bone.name, flight)?;
                Some(carrier * bone_pose(bone.pivot, channels))
            });
            if let Some((model, pose)) = bone.model.as_ref().zip(pose) {
                parts.push((Arc::clone(model), pose));
            }
            poses.push(pose);
        }
        (!bones.is_empty()).then_some(parts)
    }

    /// The card of an orb that holds `value` experience.
    pub fn orb(&self, value: i32) -> Option<&Arc<Model>> {
        let index = ORB_VALUES.iter().position(|most| value <= *most);
        self.orbs.get(index.unwrap_or(ORB_VALUES.len()))
    }
}

/// Where the middle of an orb's card is from the orb's position, and how large the card is.
pub fn orb_pose() -> (Vec2, f32) {
    (Vec2::splat(0.5 * ORB_SCALE), ORB_SCALE)
}

/// The color that glows over an orb, `seconds` after it came.
pub fn orb_overlay(seconds: f32) -> [u8; 4] {
    let angle = seconds * 500.0;
    let wave = |degrees: f32| degrees.to_radians().sin() + 1.0;
    [wave(angle) * 0.5, 1.0, wave(angle + 240.0) * 0.1, 0.5].map(|value| (value * 255.0) as u8)
}

fn orb_models(sheet: Picture<'_>) -> Option<Vec<Arc<Model>>> {
    let row_bytes = ORB_COLUMNS * ORB_SIDE * 4;
    let fits = sheet.width as usize * 4 == row_bytes && sheet.height == sheet.width;
    fits.then_some(())?;
    (0..=ORB_VALUES.len())
        .map(|index| {
            let column = index % ORB_COLUMNS;
            // The reference rounds here, so a row of the sheet begins two orbs early.
            let row = (index + ORB_COLUMNS / 2) / ORB_COLUMNS;
            let rows = sheet
                .rgba8
                .chunks_exact(row_bytes)
                .skip(row * ORB_SIDE)
                .take(ORB_SIDE);
            let texels: Vec<u8> = rows
                .flat_map(|row| &row[column * ORB_SIDE * 4..][..ORB_SIDE * 4])
                .copied()
                .collect();
            let picture = Picture {
                width: ORB_SIDE as u32,
                height: ORB_SIDE as u32,
                rgba8: &texels,
            };
            Some(Arc::new(Model::card(picture, [-0.5, -0.5, 0.5, 0.5])?))
        })
        .collect()
}

/// Where `channels` move a bone that turns around `pivot`, in blocks.
fn bone_pose(pivot: Vec3, channels: BoneChannels) -> Mat4 {
    // Models are mirrored from how their files describe them.
    let [x, y, z] = channels.translation;
    let moved = Vec3::new(-x, y, z) / 16.0;
    Mat4::from_scale_rotation_translation(
        Vec3::from_array(channels.scale),
        authored_rotation(channels.rotation),
        pivot + moved,
    ) * Mat4::from_translation(-pivot)
}

/// The bones of the shape `geometry` with `picture` on them.
fn bones(
    entities: &RuntimeEntityAssets,
    geometry: &str,
    picture: Picture<'_>,
) -> Option<Vec<Bone>> {
    let index = find_geometry_index(entities, geometry)? as usize;
    let rig = entity_geometry(entities, index, EntityRigId(0)).ok()?;
    let described = resolve_geometry_bones(entities, index).ok()?;
    let bones = described.iter().zip(rig.bone_pivots.iter()).enumerate();
    Some(
        bones
            .map(|(index, (bone, pivot))| {
                let faces: Vec<_> = rig
                    .vertices
                    .iter()
                    .filter(|vertex| vertex.bone_index as usize == index)
                    .copied()
                    .collect();
                let parent = bone.parent.as_deref().and_then(|parent| {
                    described[..index]
                        .iter()
                        .position(|bone| bone.name.as_ref() == parent)
                });
                Bone {
                    name: bone.name.clone(),
                    parent,
                    pivot: Vec3::from_array(*pivot),
                    model: Model::of_shape(&faces, picture).map(Arc::new),
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::tests::{icons, local_assets};
    use crate::session::artwork::entity_shapes;
    use assets::facts::entity::EntityFacts;
    use std::collections::{BTreeMap, BTreeSet};

    /// The game draws some things as the picture of an item, and says so in their geometry.
    #[test]
    fn everything_the_game_draws_as_an_item_is_a_card() {
        let Some(dir) = local_assets() else { return };
        let shapes = entity_shapes(&dir).unwrap();
        let mut flat = BTreeSet::new();
        for rig in shapes.rig_bindings() {
            let first = rig.first_geometry as usize;
            let worn = &shapes.rig_geometries()[first..][..rig.geometry_count.into()];
            let named = |index: u32| shapes.geometries()[index as usize].identifier.as_ref();
            if worn
                .iter()
                .any(|worn| named(worn.geometry) == "geometry.item_sprite")
            {
                let entity = &shapes.symbols()[rig.entity_symbol as usize];
                flat.insert(entity.identifier.as_ref());
            }
        }
        let known = EntityFacts::pinned().records.iter();
        let cards =
            known.filter_map(
                |thing| match look_of(thing.fact.native_class, &thing.identifier)? {
                    Look::Card(item) => Some((thing.identifier.as_ref(), item)),
                    _ => None,
                },
            );
        let cards: BTreeMap<_, _> = cards.collect();
        assert_eq!(cards.keys().copied().collect::<BTreeSet<_>>(), flat);

        let icons = icons(&dir);
        for item in cards.into_values().chain(Shape::ALL.map(Shape::item)) {
            assert!(icons.lookup_index(item, 0).is_some(), "{item}");
        }
    }

    #[test]
    fn an_arrow_points_where_it_flies() {
        let artwork = ThrownArtwork {
            shapes: std::array::from_fn(|_| {
                vec![Bone {
                    name: "body".into(),
                    parent: None,
                    pivot: Vec3::ZERO,
                    model: Some(Arc::new(Model::plain([255; 4]))),
                }]
            }),
            orbs: Vec::new(),
        };
        // The head is at the low end of Z in the arrow's file.
        let head = Vec3::NEG_Z;
        for way in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::Y,
            Vec3::new(3.0, 2.0, -1.0),
            Vec3::new(-1.0, -5.0, 2.0),
        ] {
            let flight = Flight {
                pitch: way.y.atan2(way.x.hypot(way.z)).to_degrees(),
                yaw: way.x.atan2(way.z).to_degrees(),
                ..Default::default()
            };
            let parts = artwork.parts(Shape::Arrow, &flight).unwrap();
            let points = parts[0].1.transform_vector3(head).normalize();
            assert!(points.distance(way.normalize()) < 1e-3, "{points} {way}");
        }
    }

    #[test]
    fn a_wind_charge_shows_a_moment_after_it_is_thrown() {
        let flight = |seconds| Flight {
            seconds,
            ..Default::default()
        };
        let shown = |seconds| {
            let wind = Shape::WindCharge.channels("wind", &flight(seconds));
            wind.is_some()
        };
        assert!(!shown(0.1));
        assert!(shown(0.25));
    }
}
