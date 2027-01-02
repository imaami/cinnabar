//! The chests, beds, signs and other block entities around the player, as they look right now.

use anyhow::{Context, Result};
use assets::carriers;
use assets::{RuntimeBlockEntityAssets, RuntimeEntityAssets, RuntimeFontCatalog};
use block_entity_presentation::{
    bell_rings::{BELL_RING_EVENT_TYPE, BellRings, bell_elapsed, prune_bell_rings},
    books::{TableBooks, book_readers},
    containers::{ContainerKind, ContainerLids, cue_is_open},
    cracks::{cracks_on_blocks, layers_at},
    describe::{Template, describe},
    light::light,
    piston_arms::{self, PistonMotions},
    routed::{ColumnEntity, routed_entities},
    sign_text::{SignTextSpec, rasterize},
    state::BlockInfo,
};
use chunk_pipeline::WorldStream;
use client_world::ActiveBlockCrack;
use gameplay::movement::PhysicsCollisionRegistries;
use glam::Vec3;
use render_model::block_entity::PreparedHeldBlockModels;
use render_model::{
    BellModel, BlockEntityFrame, BlockEntityKind, BlockEntityScene, BlockEntitySubmission,
    ChestPair, ConduitModel, CrackInstance, CrackShapeCache, SceneClock, SignFace, SignModel,
};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Weak};
use ui::TextLayoutCache;
use world::{BlockEntityKey, BlockEntityNbt, Chunk, ChunkKey, SUB_CHUNK_SIDE, SubChunk};

/// How far from the eye block entities show.
const RADIUS_BLOCKS: f32 = 64.0;

/// Laid-out sign texts to keep, and their size in memory.
const SIGN_LAYOUTS: (usize, usize) = (256, 2 << 20);

/// What the world around the eye looks like this frame.
pub struct Surroundings<'a> {
    pub stream: &'a WorldStream,
    pub registries: &'a PhysicsCollisionRegistries,
    pub eye: Vec3,
    /// The block that breaks, and how far it has.
    pub crack: Option<([i32; 3], f32)>,
    /// Signs stay blank without it.
    pub font: Option<&'a RuntimeFontCatalog>,
    /// Counted from any fixed moment.
    pub now_seconds: f64,
    pub frame_seconds: f32,
}

/// A column's block entities, valid while its blocks and their records stay the same.
struct Column {
    sub_chunks: Weak<BTreeMap<i32, Arc<SubChunk>>>,
    records: Weak<BTreeMap<BlockEntityKey, Arc<BlockEntityNbt>>>,
    entities: Vec<ColumnEntity>,
}

impl Column {
    fn is_current(&self, chunk: &Chunk) -> bool {
        chunk.holds_sub_chunks(&self.sub_chunks) && chunk.holds_block_entities(&self.records)
    }
}

/// What moves between two frames of one world.
#[derive(Default)]
struct Motion {
    lids: ContainerLids,
    books: TableBooks,
    pistons: PistonMotions,
    bells: BellRings,
}

/// Turns the block entities of a world into models.
pub struct BlockEntities {
    scene: BlockEntityScene,
    /// The world and dimension that the fields below describe.
    place: Option<(u64, i32)>,
    columns: BTreeMap<ChunkKey, Column>,
    blocks: HashMap<u32, Option<Arc<BlockInfo>>>,
    motion: Motion,
    shapes: CrackShapeCache,
    sign_layouts: TextLayoutCache,
}

impl BlockEntities {
    /// Reads the models and their pictures in `assets_dir`. Without `shapes`, beds, statues and
    /// some heads stay invisible.
    pub fn load(assets_dir: &Path, shapes: Option<&RuntimeEntityAssets>) -> Result<Self> {
        let path = assets_dir.join(carriers::BLOCK_ENTITY.output);
        let bytes = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let mut scene = BlockEntityScene::default();
        scene.install_assets(&RuntimeBlockEntityAssets::decode(&bytes)?);
        if let Some(shapes) = shapes {
            scene.install_entity_assets(shapes);
        }
        Ok(Self::new(scene))
    }

    /// The models of chests, heads and their like as items.
    pub fn item_models(&self) -> Option<PreparedHeldBlockModels> {
        self.scene.held_models().cloned()
    }

    fn new(scene: BlockEntityScene) -> Self {
        let (layouts, layout_bytes) = SIGN_LAYOUTS;
        Self {
            scene,
            place: None,
            columns: BTreeMap::new(),
            blocks: HashMap::new(),
            motion: Motion::default(),
            shapes: CrackShapeCache::default(),
            sign_layouts: TextLayoutCache::new(layouts, layout_bytes),
        }
    }

    /// The models around the eye. An unchanged scene keeps its revision.
    pub fn frame(&mut self, around: &Surroundings<'_>) -> &BlockEntityFrame {
        let stream = around.stream;
        let place = (
            stream.authority().actor_session_id(),
            stream.current_dimension(),
        );
        if self.place != Some(place) {
            self.place = Some(place);
            self.columns.clear();
            self.blocks.clear();
            self.motion = Motion::default();
        }
        self.scan(around);

        let clock = SceneClock {
            ticks: around.now_seconds * f64::from(simulation_clock::TICKS_PER_SECOND),
        };
        self.motion.lids.begin();
        self.motion.books.begin(clock.ticks);
        let columns = std::mem::take(&mut self.columns);
        let mut submissions = Vec::new();
        for entity in columns.values().flat_map(|column| &column.entities) {
            let Some(template) = &entity.template else {
                continue;
            };
            let block = entity.key.position();
            let center = Vec3::from_array(block.map(|axis| axis as f32 + 0.5));
            if center.distance_squared(around.eye) > RADIUS_BLOCKS * RADIUS_BLOCKS {
                continue;
            }
            if let Some(kind) = self.resolve(template, block, around) {
                let light = light(&kind, block, |position| stream.light_level_at(position));
                submissions.push(BlockEntitySubmission { block, light, kind });
            }
        }
        self.columns = columns;
        self.motion.lids.finish();
        self.motion.books.finish();
        piston_arms::prune(&mut self.motion.pistons, around.now_seconds);
        prune_bell_rings(&mut self.motion.bells, around.now_seconds, |position| {
            last_ring(stream, *position)
        });
        let cracks = self.cracks(around);
        self.scene.update(clock, &cracks, &submissions)
    }

    /// Finds the block entities of every column near the eye whose blocks changed.
    fn scan(&mut self, around: &Surroundings<'_>) {
        let stream = around.stream;
        let store = stream.collision_store();
        let dimension = stream.current_dimension();
        let mode = stream.network_id_mode();
        let reach = |center: f32| {
            let column = |edge: f32| (edge / SUB_CHUNK_SIDE as f32).floor() as i32;
            column(center - RADIUS_BLOCKS)..=column(center + RADIUS_BLOCKS)
        };
        let mut previous = std::mem::take(&mut self.columns);
        for x in reach(around.eye.x) {
            for z in reach(around.eye.z) {
                let key = ChunkKey::new(dimension, x, z);
                let Some(chunk) = store.chunk(key) else {
                    continue;
                };
                let known = previous.remove(&key);
                let column = match known {
                    Some(column) if column.is_current(chunk) => column,
                    stale => {
                        let blocks = &mut self.blocks;
                        let known = stale.map_or_else(Vec::new, |column| column.entities);
                        let entities = routed_entities(chunk, known, |id, block, nbt, position| {
                            let info = blocks
                                .entry(block)
                                .or_insert_with(|| {
                                    BlockInfo::of(around.registries, mode, block).map(Arc::new)
                                })
                                .as_ref()?;
                            describe(
                                id,
                                info.backing?,
                                &info.name,
                                &info.state,
                                &nbt.parse()?,
                                position,
                            )
                        });
                        Column {
                            sub_chunks: Arc::downgrade(&chunk.shared_sub_chunks()),
                            records: Arc::downgrade(&chunk.shared_block_entities()),
                            entities,
                        }
                    }
                };
                self.columns.insert(key, column);
            }
        }
    }

    /// The model `template` shows this frame. Lids, books and heads move on toward their goals.
    fn resolve(
        &mut self,
        template: &Template,
        block: [i32; 3],
        around: &Surroundings<'_>,
    ) -> Option<BlockEntityKind> {
        let stream = around.stream;
        let now = around.now_seconds;
        let motion = &mut self.motion;
        let mut lid = |kind, open| motion.lids.advance(block, kind, open, around.frame_seconds);
        Some(match template {
            Template::Static(kind) => kind.clone(),
            &Template::Chest(mut model) => {
                let open = match model.pair {
                    // The other half draws both.
                    ChestPair::Follower => return None,
                    ChestPair::Lead { partner } => is_open(stream, partner),
                    ChestPair::Single => false,
                };
                model.lid = lid(ContainerKind::Chest, open || is_open(stream, block));
                BlockEntityKind::Chest(model)
            }
            &Template::Shulker(mut model) => {
                model.open = lid(ContainerKind::Shulker, is_open(stream, block));
                BlockEntityKind::Shulker(model)
            }
            Template::EnchantTable => BlockEntityKind::EnchantTable {
                book: motion
                    .books
                    .advance(block, || book_readers(stream, around.eye)),
            },
            &Template::Conduit { active, hunting } => {
                let toward_eye = around.eye - Vec3::from_array(block.map(|axis| axis as f32 + 0.5));
                BlockEntityKind::Conduit(ConduitModel {
                    active,
                    hunting,
                    viewer_yaw_degrees: (-toward_eye.x).atan2(-toward_eye.z).to_degrees(),
                })
            }
            Template::PistonArm { .. } => {
                return piston_arms::resolve(template, block, now, &mut motion.pistons);
            }
            &Template::Bell {
                attachment,
                ring_direction,
            } => BlockEntityKind::Bell(BellModel {
                attachment,
                ring_direction,
                seconds_since_ring: bell_elapsed(
                    &mut motion.bells,
                    block,
                    last_ring(stream, block),
                    now,
                ),
            }),
            Template::ItemFrame { model, .. } => BlockEntityKind::ItemFrame(*model),
            Template::Sign { mount, front, back } => {
                let font = around.font?;
                let (scene, layouts) = (&mut self.scene, &mut self.sign_layouts);
                let mut face = |spec: &Option<SignTextSpec>| {
                    let spec = spec.as_ref()?;
                    let rect =
                        scene.text_rect(spec.cache_key(), || rasterize(spec, font, layouts))?;
                    Some(SignFace {
                        rect,
                        glowing: spec.glowing(),
                    })
                };
                BlockEntityKind::Sign(SignModel {
                    mount: *mount,
                    front: face(front),
                    back: face(back),
                })
            }
            Template::Beacon { .. }
            | Template::FlowerPot { .. }
            | Template::Campfire { .. }
            | Template::OverlayItems(_) => return None,
        })
    }

    fn cracks(&mut self, around: &Surroundings<'_>) -> Vec<CrackInstance> {
        let Some((position, progress)) = around.crack else {
            return Vec::new();
        };
        let stream = around.stream;
        let layers = layers_at(
            stream.collision_store(),
            stream.current_dimension(),
            position,
        );
        let crack = ActiveBlockCrack {
            position,
            start_sequence: 0,
            server_value: 0,
            progress,
            layers: layers.unwrap_or_default(),
        };
        cracks_on_blocks(&[crack], stream, around.registries, &mut self.shapes)
    }
}

/// Whether a player looks into the container at `block`.
fn is_open(stream: &WorldStream, block: [i32; 3]) -> bool {
    stream
        .block_event_cue(block)
        .is_some_and(|cue| cue_is_open(cue.event_type, cue.event_value))
}

/// The latest ring of the bell at `block`.
fn last_ring(stream: &WorldStream, block: [i32; 3]) -> Option<u64> {
    stream
        .block_event_cue(block)
        .filter(|cue| cue.event_type == BELL_RING_EVENT_TYPE)
        .map(|cue| cue.sequence)
}

#[cfg(test)]
#[path = "block_entities_tests.rs"]
mod tests;
