//! App wiring for the particle engine: optional carrier loading, protocol trigger routing, and
//! the per-frame drive that ticks and draws the simulation against the live world.

mod actors;
mod carrier;
mod cosmetics;
mod drive;
mod ground_effects;

pub(crate) use carrier::load_optional_carrier;
pub(crate) use drive::{
    LocalBrushDust, ParticleIcons, ParticleInbox, configure_particles, drain_committed_particles,
};
