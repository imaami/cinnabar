//! How block entities look: their retained NBT, backing block state, server cues and break
//! progress turned into the models of `render-model`. Hosts scan the world and draw the result.

pub mod beacon_beams;
pub mod bell_rings;
pub mod books;
pub mod cells;
mod chalkboard;
pub mod containers;
pub mod cracks;
pub mod describe;
pub mod light;
pub mod piston_arms;
pub mod placed_items;
pub mod routed;
pub mod sign_text;
pub mod state;
