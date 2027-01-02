//! Draws the world around the player.

use crate::gles::WorldView;
use crate::gles::block_entities::BlockEntityRenderer;
use crate::gles::entities::EntityRenderer;
use crate::gles::sky::SkyRenderer;
use crate::gles::terrain::{OPAQUE_PASSES, TRANSLUCENT_PASSES, TerrainPipeline};
use crate::gles::textures::GpuTerrainTextures;
use crate::loader::Loader;
use crate::session::block_entities::{BlockEntities, Surroundings};
use crate::session::world_state::ActiveWorld;
use crate::world_renderer::WorldRenderer;
use assets::{RuntimeAssets, RuntimeAtmosphereAssets, RuntimeFontCatalog};

/// The moment a frame shows, and from where.
pub struct Moment {
    pub view: WorldView,
    /// Width of the window over its height.
    pub aspect: f32,
    pub underwater: bool,
    /// How far the frame lies between two ticks.
    pub partial_tick: f32,
    /// Counted from the start of the session.
    pub seconds: f32,
    /// How long the last frame took.
    pub frame_seconds: f32,
}

/// The terrain and everything it is drawn with.
#[derive(Clone, Copy)]
pub struct Terrain<'a> {
    pub renderer: &'a WorldRenderer,
    pub pipeline: &'a TerrainPipeline,
    pub textures: &'a GpuTerrainTextures,
    pub assets: &'a RuntimeAssets,
}

/// Draws all of the world but the terrain's own blocks, which it puts in between.
pub struct WorldPainter {
    sky: SkyRenderer,
    entities: EntityRenderer,
    models: BlockEntityRenderer,
    block_entities: Loader<BlockEntities>,
}

impl WorldPainter {
    /// `block_entities` may still be loading.
    pub fn new(
        gl: &glow::Context,
        atmosphere: Option<&RuntimeAtmosphereAssets>,
        block_entities: Loader<BlockEntities>,
    ) -> Result<Self, String> {
        Ok(Self {
            sky: SkyRenderer::new(gl, atmosphere)?,
            entities: EntityRenderer::new(gl)?,
            models: BlockEntityRenderer::new(gl)?,
            block_entities,
        })
    }

    /// Draws `world` and the player's hand. Returns the number of draw calls for terrain.
    /// Signs stay blank without `font`.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        world: &ActiveWorld,
        terrain: Terrain<'_>,
        font: Option<&RuntimeFontCatalog>,
        moment: &Moment,
    ) -> usize {
        let view = &moment.view;
        let Terrain {
            pipeline, textures, ..
        } = terrain;
        self.sky.draw(
            gl,
            view.view_proj,
            view.camera,
            world.world_time_ticks,
            moment.underwater,
            moment.seconds,
        );
        let blocks = terrain.renderer.visible(*view);
        let mut draw_calls = blocks.draw(gl, pipeline, textures, OPAQUE_PASSES);

        let crack = world.interactions.mining_crack(&world.stream);
        let mut plain_crack = crack;
        if let Some(block_entities) = self.block_entities.loaded() {
            let frame = block_entities.frame(&Surroundings {
                stream: &world.stream,
                registries: &world.physics_tables,
                eye: view.camera,
                crack,
                font,
                now_seconds: f64::from(moment.seconds),
                frame_seconds: moment.frame_seconds,
            });
            match self.models.update(gl, frame) {
                Ok(()) => plain_crack = None,
                Err(error) => {
                    eprintln!("chests, beds and signs stay invisible: {error}");
                    self.block_entities = Loader::default();
                }
            }
        }
        self.models.draw_models(gl, textures, view);
        let authority = world.stream.authority();
        let (partial_tick, seconds) = (moment.partial_tick, moment.seconds);
        self.entities
            .draw_actors(gl, view, authority, partial_tick, seconds);

        draw_calls += blocks.draw(gl, pipeline, textures, TRANSLUCENT_PASSES);
        self.models.draw_effects(gl, textures, view);
        let outline = world.interactions.target().and_then(|at| at.outline);
        self.entities.draw_target(gl, view, outline, plain_crack);

        let held = world.items.held_view();
        self.entities.draw_first_person_hand(
            gl,
            moment.aspect,
            terrain.assets,
            authority.network_id_mode(),
            textures,
            held.as_ref().map(|held| held.identifier.as_str()),
            held.as_ref().map_or(0, |held| held.block_runtime_id),
            world.interactions.swing_progress(moment.partial_tick),
            world.walk_bob,
        );
        draw_calls
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.models.destroy(gl);
        self.entities.destroy(gl);
        self.sky.destroy(gl);
    }
}
