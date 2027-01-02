use actor_animation::ActorClipEffects;
use bevy::prelude::IntoScheduleConfigs;
use std::sync::Arc;

use assets::RuntimeIconCatalog;
use bevy::camera::Projection;
use bevy::prelude::{
    App, DetectChangesMut, Local, MessageReader, Query, Res, ResMut, Resource, Time, Transform,
    Update, With, resource_exists,
};
use chunk_pipeline::WorldStream;
use client_world::{ActorStatusNotice, ParticleQueue};
use particle_routing::{
    AmbientParticles, Routing, StreamParticleWorld, follow_bound_emitters, route_block_break,
    route_event, route_notice, spawn_local_bite, spawn_mining_cracks,
};
use particles::{ParticleSystem, crack_cadence_due, named_request};
use protocol::ParticleEvent;
use render_scene::{
    CameraPositionRemainder, ParticleGpuFrame, ParticleSimulation, RainSplashQueue, particle_view,
    update_particle_frame,
};
use session_scope::{SessionScopeExt, SessionScoped};

use super::actors::{
    ActorParticleCommand, ActorParticleFrame, follow_actor_particles, play_clip_effects,
    queue_actor_particles, route_actor_particles,
};
use super::cosmetics::CosmeticEmitters;
use {
    client_interaction::{
        movement::PhysicsCollisionRegistries, survival_mining::SurvivalMiningRuntime,
    },
    client_presentation::camera::FlyCamera,
    session_world::ClientWorld,
};

mod brush_dust;
mod idle;
pub(crate) use brush_dust::LocalBrushDust;

#[cfg(test)]
#[path = "drive/worldless_tests.rs"]
mod worldless_tests;

#[cfg(test)]
#[path = "drive/wither_tests.rs"]
mod wither_tests;

/// Committed particle triggers and actor status notices waiting for the next frame's drive.
#[derive(Resource, Debug, Default)]
pub(crate) struct ParticleInbox {
    actor_commands: Vec<ActorParticleCommand>,
    /// Sounds and particles actor animations passed since the last drive.
    clip_effects: Vec<ActorClipEffects>,
    events: ParticleQueue,
    notices: Vec<ActorStatusNotice>,
    /// Level events `(id, position, data)` the audio runtime drains; separate so particles can consume theirs.
    level_audio: Vec<(i32, [f32; 3], i32)>,
    /// Actor status notices copied for the audio runtime.
    status_audio: Vec<ActorStatusNotice>,
}

impl SessionScoped for ParticleInbox {
    fn next_session(&mut self) -> Self {
        Self::default()
    }
}

impl ParticleInbox {
    /// Drops everything queued, including audio's copies.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Drops the actor effects and particle events queued for any other session or dimension.
    fn retain_identity(&mut self, identity: (u64, i32)) {
        self.actor_commands.clear();
        self.clip_effects
            .retain(|span| (span.actor.session_id, span.actor.dimension) == identity);
        self.events.retain_dimension(identity.1);
    }

    pub(crate) fn take_status_audio(&mut self) -> Vec<ActorStatusNotice> {
        std::mem::take(&mut self.status_audio)
    }

    /// Whether audio has actor notices to drain, including after a disconnect.
    pub(crate) fn status_audio_pending(&self) -> bool {
        !self.status_audio.is_empty()
    }

    pub(crate) fn take_level_audio(&mut self) -> Vec<(i32, [f32; 3], i32)> {
        std::mem::take(&mut self.level_audio)
    }
}

/// Item icons the particle system can turn into break/crumb pieces.
#[derive(Resource, Clone)]
pub(crate) struct ParticleIcons(pub(crate) Arc<RuntimeIconCatalog>);

const MAX_QUEUED_INBOX: usize = 512;
const MAX_RAIN_SPLASHES_PER_FRAME: usize = 64;

const RAIN_SPLASH_EFFECT: &str = assets::facts::ParticleEffect::RainSplashParticle.identifier();

pub(crate) fn drain_committed_particles(stream: &mut WorldStream, inbox: &mut ParticleInbox) {
    inbox.clip_effects.extend(stream.take_actor_clip_effects());
    let clip_excess = inbox.clip_effects.len().saturating_sub(MAX_QUEUED_INBOX);
    inbox.clip_effects.drain(..clip_excess);
    let committed = stream.take_committed_particle_queue();
    for committed in committed.bounded_events() {
        if let ParticleEvent::Level(level) = &committed.event
            && inbox.level_audio.len() < MAX_QUEUED_INBOX
        {
            inbox
                .level_audio
                .push((level.event_id, level.position, level.data));
        }
    }
    inbox.events.append(committed);
    let notices = stream.take_actor_status_notices();
    let room = MAX_QUEUED_INBOX.saturating_sub(inbox.status_audio.len());
    inbox
        .status_audio
        .extend(notices.iter().take(room).cloned());
    inbox.notices.extend(notices);
    let notices_excess = inbox.notices.len().saturating_sub(MAX_QUEUED_INBOX);
    inbox.notices.drain(..notices_excess);
}

pub(crate) fn configure_particles(app: &mut App) {
    app.init_session_resource::<ParticleInbox>()
        .add_message::<LocalBrushDust>()
        .add_systems(
            Update,
            drive_particles
                .run_if(resource_exists::<PhysicsCollisionRegistries>)
                .after(client_presentation::camera::FlyCameraUpdateSet)
                // Hand locators need this frame's published bones alongside its hand FOV.
                .after(client_state::ClientFrameSet::ActorPublication)
                // A late session end's restart can wait for the end of the frame.
                .after_ignore_deferred(crate::environment::update_seasonal_foliage),
        );
}

/// Local cues and camera authority that place local break, brush and eating particles.
type ParticleCues<'w, 's> = (
    MessageReader<'w, 's, client_audio::audio::LocalBlockCue>,
    MessageReader<'w, 's, client_audio::audio::predicted::LocalEatingCue>,
    MessageReader<'w, 's, LocalBrushDust>,
    Option<Res<'w, client_presentation::camera::CameraSettingsAuthority>>,
    Option<Res<'w, client_presentation::camera::ServerCameraView>>,
);

/// Frame inputs and scratch buffers for particle simulation.
type ParticleFrameContext<'w, 's> = (
    Res<'w, session_world::visibility::CaveVisibilityCache>,
    Option<Res<'w, render_scene::RuntimeStageProfiler>>,
    Option<Res<'w, client_presentation::actor_publication::CosmeticEmitterPlacements>>,
    Local<'s, CosmeticEmitters>,
    Option<Res<'w, client_interaction::movement::LocalPhysicsController>>,
    Local<'s, super::ground_effects::GroundEffects>,
    Option<Res<'w, client_presentation::actor_publication::GroundEffectWearers>>,
    Option<Res<'w, client_interaction::movement::MovementTicker>>,
    Local<'s, sim::ParticleCollisionScratch>,
    Option<Res<'w, render_scene::ActorRenderFrame>>,
    Option<Res<'w, render_scene::HandRigScene>>,
);

#[allow(clippy::too_many_arguments)]
fn drive_particles(
    frame_time: (
        Res<Time>,
        Option<Res<client_presentation::actor_publication::ActorFramePartialTick>>,
    ),
    mut inbox: ResMut<ParticleInbox>,
    mut system: ResMut<ParticleSimulation>,
    mut frame: ResMut<ParticleGpuFrame>,
    mut client_world: ResMut<ClientWorld>,
    collisions: Res<PhysicsCollisionRegistries>,
    cameras: Query<(&Transform, &CameraPositionRemainder, &Projection), With<FlyCamera>>,
    icons: Option<Res<ParticleIcons>>,
    splashes: Option<ResMut<RainSplashQueue>>,
    mining: Option<Res<SurvivalMiningRuntime>>,
    mut session: Local<(u64, i32)>,
    mut crack_timer: Local<f32>,
    (mut block_cues, mut eating_cues, mut brush_strokes, camera_settings, server_camera): ParticleCues<
        '_,
        '_,
    >,
    mut break_echoes: Local<sound_routing::EchoLedger>,
    mut ambient: Local<AmbientParticles>,
    (
        cave,
        profiler,
        cosmetic_placements,
        mut cosmetics,
        physics,
        mut ground,
        ground_wearers,
        movement,
        mut scratch,
        actors,
        hand,
    ): ParticleFrameContext<'_, '_>,
) {
    let (time, actor_alpha) = frame_time;
    // Timed inside the system: a span around it would also count systems ordered in between.
    let _timer = profiler
        .as_deref()
        .map(|profiler| profiler.time(render_scene::RuntimeStage::Particles));
    let Some(stream) = client_world.stream_mut() else {
        if system.emitter_count() > 0 {
            system.clear();
        }
        inbox.clear();
        block_cues.clear();
        eating_cues.clear();
        brush_strokes.clear();
        ambient.reset();
        cosmetics.reset();
        return;
    };
    drain_committed_particles(stream, &mut inbox);
    let Ok((transform, camera_remainder, projection)) = cameras.single() else {
        return;
    };
    let identity = (
        stream.authority().actor_session_id(),
        stream.current_dimension(),
    );
    if *session != identity {
        *session = identity;
        *break_echoes = sound_routing::EchoLedger::default();
        system.clear();
        inbox.retain_identity(identity);
        ambient.reset();
        cosmetics.reset();
    }
    inbox.events.retain_live_sources(|lifetime| {
        stream.authority().actor_lifetime(lifetime.runtime_id) == Some(lifetime)
    });
    system.stop_retired_actor_ticks(|runtime_id, revision| {
        stream
            .authority()
            .actor(runtime_id)
            .is_some_and(|actor| actor.spawn_revision == revision)
    });
    let mode = stream.network_id_mode();
    let world = StreamParticleWorld::with_scratch(
        stream,
        collisions.registry(mode),
        Some(&collisions),
        std::mem::take(&mut *scratch),
    );
    let routing = Routing {
        world: &world,
        stream,
        mode,
        icons: icons.as_ref().map(|icons| &*icons.0),
    };
    let view = particle_view(&(*transform).into(), *camera_remainder, projection);
    let camera_position = transform.translation.to_array();
    let first_person = client_presentation::camera::hand_first_person(
        camera_settings.as_deref(),
        server_camera.as_deref(),
    );
    system.set_camera(camera_position);
    ambient.drive(
        time.delta(),
        &view,
        stream,
        &world,
        &collisions,
        &mut system,
    );

    // Vanilla emits local destruction effects before a server echo. The cue carries the
    // destroyed id because the world already predicts air; a missing local texture must not
    // consume the server packet's echo slot.
    for cue in block_cues.read() {
        let client_audio::audio::LocalBlockCue::Break {
            position,
            block_runtime_id,
        } = *cue;
        route_block_break(
            &mut system,
            &routing,
            &mut break_echoes,
            sound_routing::EchoOrigin::Client,
            block_runtime_id,
            position,
            time.elapsed_secs_f64(),
        );
    }
    for stroke in brush_strokes.read() {
        brush_dust::spawn_brush_dust(&mut system, &routing, stroke);
    }
    let mut ready = inbox
        .events
        .take_ready(system.actor_tick_slots(time.delta_secs()));
    for committed in ready.drain() {
        route_event(
            &mut system,
            &routing,
            &mut break_echoes,
            &committed,
            time.elapsed_secs_f64(),
        );
    }
    for notice in inbox.notices.drain(..) {
        route_notice(&mut system, &routing, &notice);
    }
    for cue in eating_cues.read() {
        spawn_local_bite(
            &mut system,
            &routing,
            &view,
            first_person,
            &cue.identifier,
            cue.metadata,
        );
    }
    if let Some(mut splashes) = splashes {
        for position in splashes
            .positions
            .drain(..)
            .take(MAX_RAIN_SPLASHES_PER_FRAME)
        {
            system.spawn(&named_request(RAIN_SPLASH_EFFECT, position, None));
        }
    }
    if crack_cadence_due(&mut crack_timer, time.delta_secs()) {
        let local_target = mining
            .as_ref()
            .and_then(|mining| mining.destroying_target());
        spawn_mining_cracks(&mut system, &routing, local_target, camera_position);
    }
    let mut actor_frame =
        ActorParticleFrame::new(stream, actor_alpha.as_ref().map_or(0.0, |alpha| alpha.0));
    if first_person
        && let Some(actors) = actors.as_deref()
        && let Some(fov) = hand
            .as_deref()
            .and_then(render_scene::HandRigScene::model_layers)
    {
        actor_frame.set_hand(&actors.rig, view, projection, fov);
    }
    queue_actor_particles(&mut actor_frame, &mut system, &mut inbox.actor_commands);
    route_actor_particles(&mut system, &mut inbox.actor_commands);
    play_clip_effects(&mut actor_frame, &mut system, inbox.clip_effects.drain(..));
    if system.emitter_count() != 0 {
        follow_bound_emitters(&mut system, stream);
        follow_actor_particles(&mut system, &mut actor_frame);
    }
    cosmetics.sync(
        &mut system,
        cosmetic_placements
            .as_deref()
            .map_or(&[], |placements| &placements.0),
    );
    ground.drive(
        &mut system,
        physics
            .as_deref()
            .zip(movement.as_deref())
            .map(|(physics, movement)| {
                (physics, movement.interaction_authority_identity().1.get())
            }),
        &world,
        stream,
        ground_wearers.as_deref().map_or(&[], |wearers| &wearers.0),
        time.delta_secs(),
        actor_alpha.as_ref().map_or(0.0, |alpha| alpha.0),
    );
    if idle::already_empty(&mut system, &frame) {
        idle::trim(&mut system, frame.bypass_change_detection());
        system.set_camera(view.position.map(|value| value as f32));
        system.tick(time.delta_secs(), &world);
        *scratch = world.into_scratch();
        return;
    }
    let camera =
        session_world::camera_sub_chunk_key(stream.current_dimension(), transform.translation);
    let generation = stream.connectivity_generation();
    // Mark the frame for extraction only when its published contents changed.
    let changed = update_particle_frame(
        &mut system,
        frame.bypass_change_detection(),
        time.delta_secs(),
        &view,
        &world,
        |low, high| {
            cave.hides_box(
                camera,
                generation,
                |key| stream.has_sub_chunk_connectivity(key),
                low,
                high,
            )
        },
    );
    cosmetics.retire_hidden(
        &mut system,
        cosmetic_placements
            .as_deref()
            .map_or(&[], |placements| &placements.0),
        &view,
    );
    ground.retire_hidden(
        &mut system,
        ground_wearers.as_deref().map_or(&[], |wearers| &wearers.0),
        &view,
    );
    *scratch = world.into_scratch();
    if changed {
        frame.set_changed();
    }
}
