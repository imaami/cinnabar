//! What happened around the player since the last frame.

use super::interact::InteractionCue;
use super::world_state::ActiveWorld;
use client_world::{ActorStatusNotice, CommittedParticleEvent};

/// What the player both hears and sees.
#[derive(Default)]
pub struct Happenings {
    /// What the player did.
    pub deeds: Vec<InteractionCue>,
    /// What befell people, animals and things.
    pub notices: Vec<ActorStatusNotice>,
    /// What the server shows in the player's dimension, such as the end of a block.
    pub effects: Vec<CommittedParticleEvent>,
    /// Where rain splashed on the ground.
    pub splashes: Vec<[f32; 3]>,
}

impl ActiveWorld {
    /// Takes what happened since the last call.
    pub fn take_happenings(&mut self) -> Happenings {
        let dimension = self.stream.current_dimension();
        let mut effects = self.stream.take_committed_particles();
        effects.retain(|effect| effect.dimension == dimension);
        Happenings {
            deeds: self.interactions.take_cues(),
            notices: self.stream.take_actor_status_notices(),
            effects,
            splashes: self.weather.take_splashes(),
        }
    }
}
