//! Positional, category-mixed sound playback driven by packets, local motion and ambience.

pub mod ambient;
mod bank;
pub mod engine;
pub mod inventory;
pub mod listener;
#[cfg(not(target_arch = "wasm32"))]
pub mod media;
mod music;
pub mod predicted;
mod recordings;
mod server;
pub mod settings;
pub mod systems;
pub(crate) mod voice;
pub mod weather;

pub use bank::{SoundBank, SoundDecodeDriver, SoundDecodeRequest, sound_bank_path};

pub use engine::AudioEngine;
pub use predicted::LocalBlockCue;
#[cfg(any(test, feature = "test-support"))]
pub use server::{SERVER_SOUNDS_TEST_LOCK, current_generation as server_sounds_generation};
pub use server::{ServerSoundPack, publish_server_sounds};
#[allow(unused_imports)]
pub use settings::AudioSettings;
#[allow(unused_imports)]
pub use systems::UiSoundCue;
pub use voice::OUTPUT_RATE;
