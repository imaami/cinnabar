//! Pieces of blocks and food, smoke, sparks and leaves in the air around the player.

use super::camera_from_world;
use super::happenings::Happenings;
use super::interact::InteractionCue;
use super::world_state::ActiveWorld;
use anyhow::{Context as _, Result};
use assets::facts::ParticleEffect;
use assets::{RuntimeIconCatalog, RuntimeParticleAssets, carriers};
use glam::Vec3;
use particle_routing::{
    AmbientParticles, Routing, StreamParticleWorld, follow_bound_emitters, route_block_break,
    route_event, route_notice, spawn_local_bite, spawn_mining_cracks,
};
use particles::{DrawLists, ParticleSystem, ParticleView, crack_cadence_due, named_request};
use sim::ParticleCollisionScratch;
use sound_routing::{EchoLedger, EchoOrigin, predicts_bites};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// The particles of the dimension that the player is in.
pub struct Particles {
    pub system: ParticleSystem,
    /// What the last frame shows of them.
    pub shown: DrawLists,
    icons: Option<Arc<RuntimeIconCatalog>>,
    ambient: AmbientParticles,
    scratch: ParticleCollisionScratch,
    /// The blocks that fell apart already, which the server's word does not repeat.
    broken: EchoLedger,
    /// Counts the seconds to the next pieces of a block that someone digs at.
    crack_timer: f32,
    /// The session and the dimension that they belong to.
    place: Option<(u64, i32)>,
}

impl Particles {
    /// Reads the effects. Food falls into pieces of its picture in `icons`.
    pub fn load(assets_dir: &Path, icons: Arc<RuntimeIconCatalog>) -> Result<Self> {
        let path = assets_dir.join(carriers::PARTICLE.output);
        let bytes = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let assets = RuntimeParticleAssets::decode(&bytes)?;
        Ok(Self::new(ParticleSystem::from_assets(&assets), Some(icons)))
    }

    pub fn new(system: ParticleSystem, icons: Option<Arc<RuntimeIconCatalog>>) -> Self {
        Self {
            system,
            shown: DrawLists::default(),
            icons,
            ambient: AmbientParticles::default(),
            scratch: ParticleCollisionScratch::default(),
            broken: EchoLedger::default(),
            crack_timer: 0.0,
            place: None,
        }
    }

    /// Lets `seconds` pass, in which `happenings` took place, and finds out what `view` shows.
    pub fn follow(
        &mut self,
        world: &ActiveWorld,
        happenings: &Happenings,
        view: &ParticleView,
        seconds: f32,
    ) {
        let (stream, tables) = (&world.stream, &world.physics_tables);
        let mode = stream.network_id_mode();
        let place = (
            stream.authority().actor_session_id(),
            stream.current_dimension(),
        );
        if self.place != Some(place) {
            self.place = Some(place);
            self.system.clear();
            self.ambient.reset();
            self.broken = EchoLedger::default();
        }
        let sight = StreamParticleWorld::with_scratch(
            stream,
            tables.registry(mode),
            Some(tables),
            std::mem::take(&mut self.scratch),
        );
        let routing = Routing {
            world: &sight,
            stream,
            mode,
            icons: self.icons.as_deref(),
        };
        let now = world.sim_time.as_secs_f64();
        let eye = view.position.map(|axis| axis as f32);
        let system = &mut self.system;
        system.set_camera(eye);
        let passed = Duration::from_secs_f32(seconds);
        self.ambient
            .drive(passed, view, stream, &sight, tables, system);
        for deed in &happenings.deeds {
            match *deed {
                InteractionCue::Break { position, block } => {
                    let (broken, own) = (&mut self.broken, EchoOrigin::Client);
                    route_block_break(system, &routing, broken, own, block as i32, position, now);
                }
                InteractionCue::Consume(step) => {
                    let authority = stream.authority();
                    let item = authority.item_use_profile(step.network_id);
                    if predicts_bites(item.consumption)
                        && let Some(food) = authority.item_identifier(step.network_id)
                    {
                        spawn_local_bite(system, &routing, view, true, &food, step.metadata);
                    }
                }
                InteractionCue::Strike(_) => {}
            }
        }
        for effect in &happenings.effects {
            route_event(system, &routing, &mut self.broken, effect, now);
        }
        for notice in &happenings.notices {
            route_notice(system, &routing, notice);
        }
        for &splash in &happenings.splashes {
            let effect = ParticleEffect::RainSplashParticle.identifier();
            system.spawn(&named_request(effect, splash, None));
        }
        if crack_cadence_due(&mut self.crack_timer, seconds) {
            let target = world.interactions.mining.destroying_target();
            spawn_mining_cracks(system, &routing, target, eye);
        }
        follow_bound_emitters(system, stream);
        system.tick(seconds, &sight);
        system.build_draw_into_with_visibility(view, &sight, |_, _| false, &mut self.shown);
        self.scratch = sight.into_scratch();
    }
}

/// How particles see a camera at `eye` that looks along `[pitch, yaw]` in degrees and covers
/// `height` radians from top to bottom, `aspect` times as wide.
pub fn view(eye: Vec3, rotation: [f32; 2], height: f32, aspect: f32) -> ParticleView {
    let axes = camera_from_world(rotation);
    ParticleView {
        position: eye.as_dvec3().to_array(),
        right: axes.row(0).to_array(),
        up: axes.row(1).to_array(),
        forward: (-axes.row(2)).to_array(),
        half_diagonal: ((height / 2.0).tan() * aspect.hypot(1.0)).atan(),
    }
}
