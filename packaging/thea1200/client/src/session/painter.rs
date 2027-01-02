//! Draws the world around the player.

use crate::gles::WorldView;
use crate::gles::block_entities::BlockEntityRenderer;
use crate::gles::entities::EntityRenderer;
use crate::gles::objects::ObjectRenderer;
use crate::gles::particles::ParticleRenderer;
use crate::gles::sky::{Backdrop, SkyArtwork, SkyRenderer};
use crate::gles::terrain::{OPAQUE_PASSES, TRANSLUCENT_PASSES, TerrainPipeline};
use crate::gles::textures::GpuTerrainTextures;
use crate::gles::weather::WeatherRenderer;
use crate::loader::Loader;
use crate::session::block_entities::{BlockEntities, Surroundings};
use crate::session::happenings::Happenings;
use crate::session::objects::{Around, Objects, figures};
use crate::session::particles::{self, Particles};
use crate::session::sight::Sight;
use crate::session::world_state::ActiveWorld;
use crate::session::{FIELD_OF_VIEW_DEGREES, camera_from_world, hand};
use crate::world_renderer::{Drawn, WorldRenderer};
use assets::{RuntimeAssets, RuntimeFontCatalog};

/// The moment a frame shows, and from where.
pub struct Moment<'a> {
    pub view: WorldView,
    /// The distance from which on no land is drawn.
    pub cut: f32,
    /// The pitch and yaw of the view.
    pub rotation: [f32; 2],
    pub backdrop: Backdrop,
    /// Width of the window over its height.
    pub aspect: f32,
    /// How far the frame lies between two ticks.
    pub partial_tick: f32,
    /// Counted from the start of the session.
    pub seconds: f32,
    /// How long the last frame took.
    pub frame_seconds: f32,
    /// What took place since the last frame.
    pub happenings: &'a Happenings,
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
    sight: Sight,
    entities: EntityRenderer,
    models: BlockEntityRenderer,
    block_entities: Loader<BlockEntities>,
    object_renderer: ObjectRenderer,
    objects: Objects,
    particle_renderer: ParticleRenderer,
    particles: Loader<Particles>,
    weather: WeatherRenderer,
}

impl WorldPainter {
    /// `block_entities` and `particles` may still be loading.
    pub fn new(
        gl: &glow::Context,
        sky: &SkyArtwork,
        block_entities: Loader<BlockEntities>,
        objects: Objects,
        particles: Loader<Particles>,
    ) -> Result<Self, String> {
        let sheet = sky.weather.as_ref().map(|textures| &textures.weather);
        Ok(Self {
            sky: SkyRenderer::new(gl, sky)?,
            sight: Sight::default(),
            entities: EntityRenderer::new(gl)?,
            models: BlockEntityRenderer::new(gl)?,
            block_entities,
            object_renderer: ObjectRenderer::new(gl)?,
            objects,
            particle_renderer: ParticleRenderer::new(gl)?,
            particles,
            weather: WeatherRenderer::new(gl, sheet)?,
        })
    }

    /// Draws `world` and the player's hand. Returns how much of it was terrain.
    /// Signs stay blank without `font`.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        world: &ActiveWorld,
        terrain: Terrain<'_>,
        font: Option<&RuntimeFontCatalog>,
        moment: &Moment<'_>,
    ) -> Drawn {
        let view = &moment.view;
        let Terrain {
            pipeline, textures, ..
        } = terrain;
        self.sky.draw(
            gl,
            view.view_proj,
            view.camera,
            &moment.backdrop,
            world.world_time_ticks,
            moment.seconds,
        );
        let in_sight = self.sight.before(&world.stream, view.camera);
        let blocks = terrain.renderer.visible(*view, moment.cut, Some(in_sight));
        let mut drawn = blocks.draw(gl, pipeline, textures, OPAQUE_PASSES);

        let crack = world.interactions.mining_crack(&world.stream);
        let mut plain_crack = crack;
        if let Some(block_entities) = self.block_entities.loaded() {
            let pictures = block_entities.take_pictures();
            let frame = block_entities.frame(&Surroundings {
                stream: &world.stream,
                registries: &world.physics_tables,
                eye: view.camera,
                crack,
                font,
                now_seconds: f64::from(moment.seconds),
                frame_seconds: moment.frame_seconds,
            });
            match self.models.update(gl, frame, &pictures) {
                Ok(()) => plain_crack = None,
                Err(error) => {
                    eprintln!("chests, beds and signs stay invisible: {error}");
                    self.block_entities = Loader::default();
                }
            }
        }
        self.models.draw_models(gl, textures, view);
        let world_from_camera = camera_from_world(moment.rotation).transpose();
        let around = Around {
            stream: &world.stream,
            registries: &world.physics_tables,
            assets: terrain.assets,
            eye: view.camera,
            world_from_camera,
            yaw: moment.rotation[1],
            partial_tick: moment.partial_tick,
        };
        let block_entities = self.block_entities.loaded();
        let on_blocks = block_entities.map_or(&[][..], |block_entities| block_entities.items());
        let objects = self.objects.frame(&around, on_blocks);
        self.object_renderer.draw(gl, textures, view, objects);
        self.entities.draw_figures(gl, view, figures(&around));
        self.follow_particles(gl, world, moment);
        self.particle_renderer.draw_solid(gl, textures, view);

        drawn += blocks.draw(gl, pipeline, textures, TRANSLUCENT_PASSES);
        self.models.draw_effects(gl, textures, view);
        self.particle_renderer.draw_translucent(gl, textures, view);
        let (falling, bolts) = (world.weather.falling(), world.weather.bolts());
        self.weather
            .draw(gl, textures, view, falling, bolts, moment.partial_tick);
        if world.death.is_some() || world.items.ui.local_sleeping() {
            // Bedrock shows the dead from outside, where neither hand nor target is, and the hands
            // of sleepers rest.
            return drawn;
        }
        let outline = world.interactions.target().and_then(|at| at.outline);
        self.entities.draw_target(gl, view, outline, plain_crack);

        let aspect = moment.aspect;
        let hand = hand::view(world, moment.partial_tick, aspect);
        let hand = self.objects.hand(&around, &hand);
        self.object_renderer
            .draw_hand(gl, textures, &hand, world_from_camera, aspect);
        drawn
    }

    /// Lets the particles fly on and takes over what `moment` shows of them.
    fn follow_particles(&mut self, gl: &glow::Context, world: &ActiveWorld, moment: &Moment<'_>) {
        let Some(particles) = self.particles.loaded() else {
            return;
        };
        let height = FIELD_OF_VIEW_DEGREES.to_radians();
        let view = particles::view(moment.view.camera, moment.rotation, height, moment.aspect);
        particles.follow(world, moment.happenings, &view, moment.frame_seconds);
        let (system, shown) = (&mut particles.system, &particles.shown);
        if let Err(error) = self.particle_renderer.update(gl, system, shown) {
            eprintln!("nothing flies off blocks or out of fire: {error}");
            self.particles = Loader::default();
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.weather.destroy(gl);
        self.particle_renderer.destroy(gl);
        self.models.destroy(gl);
        self.object_renderer.destroy(gl);
        self.entities.destroy(gl);
        self.sky.destroy(gl);
    }
}
