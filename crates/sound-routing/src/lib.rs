//! Which sound an event plays, how loud, and from where. Clients bring the sound bank and the mixer.

mod cues;
mod echo;
mod motion;
mod request;
mod route;
mod start;
mod water;

pub use cues::{
    HIT_INTERVAL, StatusSound, attack_request, block_request, consume_event, consume_requests,
    drop_request, fishing_bite_request, motion_request, predicts_bites, status_sound,
    submersion_request,
};
pub use echo::{ACTOR_ECHO_SECONDS, BLOCK_ECHO_SECONDS, EchoLedger, EchoOrigin, EchoSubject};
pub use motion::{ElytraMotion, LocalCue, LocalMotion, MotionSample};
pub use request::SoundRequest;
pub use route::{
    SPLASH_EVENT, destroy_block_request, from_actor_route, level_event_request,
    level_sound_request, play_request, record_sound_name,
};
pub use start::{Listener, Pick, Rolloff, START_ROLLS, pan_for, priority};
