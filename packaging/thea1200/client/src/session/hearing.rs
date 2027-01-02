//! What the player hears of the world: their own deeds at once, the rest when the server tells.

use super::happenings::Happenings;
use super::interact::InteractionCue;
use super::world_state::ActiveWorld;
use crate::audio::SoundOrder;
use assets::SoundEventTables;
use meshing::CameraMedium;
use protocol::{AudioEvent, LevelAudioEvent, LevelParticleEvent, ParticleEvent};
use simulation_clock::TICK_DURATION;
use sound_routing::{
    ACTOR_ECHO_SECONDS, BLOCK_ECHO_SECONDS, EchoLedger, EchoOrigin, EchoSubject, HIT_INTERVAL,
    LocalMotion, MotionSample, SoundRequest, block_request, consume_request, destroy_block_request,
    drop_request, fishing_bite_request, level_event_request, level_sound_request, motion_request,
    play_request, player_request, status_sound, submersion_request,
};

/// What the player already heard, in seconds of the simulation.
#[derive(Default)]
pub struct Hearing {
    echoes: EchoLedger,
    motion: LocalMotion,
    /// The last tick whose movement was heard.
    moved: Option<u64>,
    /// The block the player dug at last, and when.
    dug: Option<([i32; 3], f64)>,
    /// When the player last struck someone.
    struck: Option<f64>,
    /// What happened to the player that they did not cry about yet: `hurt` or `death`.
    pub woes: Vec<&'static str>,
    underwater: bool,
}

impl Hearing {
    /// Whether another blow falls on the block at `cell`, which the player digs at.
    fn digs(&mut self, cell: [i32; 3], now: f64) -> bool {
        // Blows fall on ticks, so that one may come just before its time.
        let interval = f64::from(HIT_INTERVAL) - TICK_DURATION.as_secs_f64() / 2.0;
        let waits = self
            .dug
            .is_some_and(|(dug, at)| dug == cell && now - at < interval);
        if !waits {
            self.dug = Some((cell, now));
        }
        !waits
    }

    /// Whether `event` repeats a blow that the player already heard. The server of the real game
    /// tells only others about it, but the bundled one tells everyone.
    fn is_own_blow(&self, event: &LevelAudioEvent, now: f64) -> bool {
        match &*event.sound_event {
            "hit" => self.dug.is_some_and(|(cell, at)| {
                cell == cell_of(event.position) && now - at < BLOCK_ECHO_SECONDS
            }),
            name => {
                name.starts_with("attack.")
                    && self.struck.is_some_and(|at| now - at < ACTOR_ECHO_SECONDS)
            }
        }
    }
}

fn cell_of(position: [f32; 3]) -> [i32; 3] {
    position.map(|axis| axis.floor() as i32)
}

impl ActiveWorld {
    /// Takes what the player heard since the last call, and what `happenings` sound like. `roll`
    /// draws numbers from 0 to 1, which pick between the sounds that one event may have.
    pub fn hear(
        &mut self,
        happenings: &Happenings,
        tables: &SoundEventTables,
        mut roll: impl FnMut() -> f32,
    ) -> Vec<SoundOrder> {
        let now = self.sim_time.as_secs_f64();
        let mut hearing = std::mem::take(&mut self.hearing);
        let mut heard = self.hear_deeds(&mut hearing, tables, &happenings.deeds, now);
        for woe in std::mem::take(&mut hearing.woes) {
            let player = EchoSubject::Actor(self.stream.authority().local_player_unique_id());
            let (origin, window) = (EchoOrigin::Client, ACTOR_ECHO_SECONDS);
            if hearing.echoes.admit(origin, woe, player, window, now) {
                heard.extend(player_request(tables, woe, self.curr_eye.to_array()));
            }
        }
        heard.extend(self.hear_movement(&mut hearing, tables));
        let ear = self.curr_eye.to_array();
        heard.extend(self.weather.take_sounds(&self.stream, ear, &mut roll));
        for notice in &happenings.notices {
            let cry = status_sound(tables, self.stream.authority(), notice).filter(|cry| {
                let (origin, window) = (EchoOrigin::Client, ACTOR_ECHO_SECONDS);
                hearing
                    .echoes
                    .admit(origin, cry.event, cry.subject, window, now)
            });
            heard.extend(fishing_bite_request(tables, notice));
            heard.extend(cry.map(|cry| cry.request));
        }
        for effect in &happenings.effects {
            if let ParticleEvent::Level(level) = &effect.event {
                heard.extend(self.hear_break(&mut hearing, tables, level, now));
            }
        }
        let mut orders: Vec<_> = heard.into_iter().map(SoundOrder::Start).collect();
        for event in self.stream.take_committed_audio() {
            if event.dimension_epoch != self.stream.form_dimension_epoch() {
                continue;
            }
            let request = match event.event {
                AudioEvent::Stop(stop) => {
                    orders.push(if stop.stop_all_sounds {
                        SoundOrder::StopAll
                    } else {
                        SoundOrder::Stop(stop.name)
                    });
                    continue;
                }
                AudioEvent::Play(play) => Some(play_request(&play)),
                AudioEvent::LevelEvent(event) => level_event_request(tables, &event, roll()),
                AudioEvent::Level(level) => {
                    let origin = if event.client_generated {
                        EchoOrigin::Client
                    } else {
                        EchoOrigin::Packet
                    };
                    self.hear_level(tables, &level).filter(|_| {
                        !hearing.is_own_blow(&level, now)
                            && hearing.echoes.admit_level(origin, &level, now)
                    })
                }
            };
            orders.extend(request.map(SoundOrder::Start));
        }
        self.hearing = hearing;
        orders
    }

    /// What the player did with their hands and mouth.
    fn hear_deeds(
        &mut self,
        hearing: &mut Hearing,
        tables: &SoundEventTables,
        deeds: &[InteractionCue],
        now: f64,
    ) -> Vec<SoundRequest> {
        let eye = self.curr_eye.to_array();
        let mut heard = Vec::new();
        for deed in deeds {
            heard.extend(match *deed {
                InteractionCue::Break { position, block } => {
                    let (origin, cell) = (EchoOrigin::Client, EchoSubject::Cell(position));
                    let new = hearing
                        .echoes
                        .admit(origin, "break", cell, BLOCK_ECHO_SECONDS, now);
                    self.material(tables, block)
                        .filter(|_| new)
                        .and_then(|material| block_request(tables, "break", material, position))
                }
                InteractionCue::Strike(event) => {
                    hearing.struck = Some(now);
                    player_request(tables, event, eye)
                }
                InteractionCue::Consume(step) => {
                    let item = self.stream.authority().item_use_profile(step.network_id);
                    consume_request(tables, item.consumption, eye)
                }
            });
        }
        if let Some((cell, _)) = self.interactions.mining.destroying_target()
            && hearing.digs(cell, now)
        {
            let material = self
                .block_at(cell)
                .and_then(|block| self.material(tables, block));
            heard
                .extend(material.and_then(|material| block_request(tables, "hit", material, cell)));
        }
        let drops = self.items.player.inventory.ledger_mut().take_world_drops();
        heard.extend((0..drops).filter_map(|_| drop_request(tables, eye)));
        heard
    }

    /// Steps, jumps, landings and strokes, and the water closing over the player.
    fn hear_movement(&self, hearing: &mut Hearing, tables: &SoundEventTables) -> Vec<SoundRequest> {
        let mut heard = Vec::new();
        let latest = self.physics.state().map(|state| state.tick);
        if hearing.moved > latest {
            hearing.moved = None;
        }
        self.physics.visit_completed_ticks(
            hearing.moved,
            &mut |tick, environment, entry_velocity| {
                if hearing.moved.is_none_or(|moved| tick.tick != moved + 1) {
                    hearing.motion.reset();
                }
                hearing.moved = Some(tick.tick);
                let sample = MotionSample {
                    position: tick.feet(),
                    velocity_y: f64::from(tick.velocity[1]),
                    entry_velocity,
                    movement: tick.movement,
                    on_ground: tick.grounded_after_tick,
                    sneaking: tick.sneaking,
                    in_water: environment.in_water,
                };
                for cue in hearing.motion.advance(sample) {
                    let ground = self
                        .block_at(sample.ground(cue))
                        .and_then(|block| self.material(tables, block));
                    heard.extend(motion_request(tables, cue, &sample, ground));
                }
            },
        );
        let medium = self.stream.camera_medium(self.curr_eye.to_array());
        let underwater = medium == CameraMedium::Water;
        if underwater != hearing.underwater {
            hearing.underwater = underwater;
            heard.push(submersion_request(underwater));
        }
        heard
    }

    /// The end of a block that the player did not hear yet.
    fn hear_break(
        &self,
        hearing: &mut Hearing,
        tables: &SoundEventTables,
        effect: &LevelParticleEvent,
        now: f64,
    ) -> Option<SoundRequest> {
        // The stream already put the client's own number for the block into it.
        let (name, material) = self.names(effect.data as u32);
        let request = destroy_block_request(
            tables,
            effect.event_id,
            effect.position,
            effect.data,
            &|_| name.map(str::to_owned),
            material,
        )?;
        let (origin, cell) = (EchoOrigin::Packet, cell_of(effect.position));
        let subject = EchoSubject::Cell(cell);
        hearing
            .echoes
            .admit(origin, "break", subject, BLOCK_ECHO_SECONDS, now)
            .then_some(request)
    }

    fn hear_level(
        &self,
        tables: &SoundEventTables,
        event: &LevelAudioEvent,
    ) -> Option<SoundRequest> {
        let (name, material) = match event.data {
            // A sound without a block.
            -1 => (None, None),
            number => self.names(self.stream.resolve_block_network_id(number as u32)),
        };
        level_sound_request(tables, event, &|_| name.map(str::to_owned), material)
    }

    /// What `block` is called, and the material a block of a server says it sounds like.
    fn names(&self, block: u32) -> (Option<&str>, Option<&str>) {
        let mode = self.stream.network_id_mode();
        (
            self.physics_tables.block_identifier(mode, block),
            self.physics_tables.block_sound_material(mode, block),
        )
    }

    /// What steps on `block` and blows to it sound like.
    fn material<'a>(&'a self, tables: &'a SoundEventTables, block: u32) -> Option<&'a str> {
        let (name, own) = self.names(block);
        Some(tables.material_of_with_component(name?, own))
    }
}
