//! Which particles the events and blocks of a live world give off, for every client that draws
//! them: what the server announces, what the player digs or eats, and what fire, leaves, candles
//! and portals do by themselves. Also where its rain, snow and lightning fall.

mod ambient;
mod notices;
mod route;
mod tiles;
mod weather;
mod world;

pub use ambient::AmbientParticles;
pub use notices::{route_notice, spawn_local_bite};
pub use route::{
    BLOCK_BREAK_EFFECT, Routing, follow_bound_emitters, route_block_break, route_event,
    spawn_mining_cracks,
};
pub use tiles::{BlockTile, block_tile};
pub use weather::{LightningBolts, PrecipitationCadence, in_rain, weather_column};
pub use world::StreamParticleWorld;

#[cfg(test)]
#[global_allocator]
static ALLOCATOR: test_alloc::CountingAllocator = test_alloc::CountingAllocator;
