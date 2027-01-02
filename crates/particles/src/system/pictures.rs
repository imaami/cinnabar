//! The pictures of a particle world, which its renderer uploads.

use std::sync::Arc;

use super::{ParticleAtlas, ParticleSystem};

impl ParticleSystem {
    #[must_use]
    pub fn atlas(&self) -> &ParticleAtlas {
        &self.atlas
    }

    /// The atlas's static-region snapshot; see [`ParticleAtlas::base`].
    pub fn atlas_base(&mut self) -> Arc<[u8]> {
        self.atlas.base()
    }

    /// The same snapshot for its only upload; see [`ParticleAtlas::take_base`].
    pub fn take_atlas_base(&mut self) -> Arc<[u8]> {
        self.atlas.take_base()
    }
}
