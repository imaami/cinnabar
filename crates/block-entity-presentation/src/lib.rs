//! How block entities look: their retained NBT, backing block state, server cues and break
//! progress turned into the models of `render-model`. Hosts scan the world and draw the result.

pub mod bell_rings;
pub mod books;
mod chalkboard;
pub mod containers;
pub mod cracks;
pub mod describe;
pub mod light;
pub mod piston_arms;
pub mod routed;
pub mod sign_text;
pub mod state;
