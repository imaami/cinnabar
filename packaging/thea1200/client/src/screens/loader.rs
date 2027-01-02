//! Loads the screens beside the start of the world, which would otherwise wait for them.

use super::Screens;
use assets::{RuntimeHudCatalog, RuntimeIconCatalog};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

/// The inventory screens, or none for a bundle without their files.
#[derive(Default)]
pub struct ScreenLoader {
    thread: Option<JoinHandle<Option<Box<Screens>>>>,
    screens: Option<Box<Screens>>,
}

impl ScreenLoader {
    /// Starts to read the files in `assets_dir`. `skin` is the player's.
    pub fn start(
        assets_dir: PathBuf,
        hud: Arc<RuntimeHudCatalog>,
        icons: Arc<RuntimeIconCatalog>,
        skin: Arc<[u8]>,
    ) -> Self {
        let load = move || {
            Screens::load(&assets_dir, hud, icons, skin)
                .inspect_err(|error| eprintln!("no inventory screens: {error:#}"))
                .map(Box::new)
                .ok()
        };
        Self {
            thread: Some(thread::spawn(load)),
            screens: None,
        }
    }

    /// The screens, unless they are still loading.
    pub fn loaded(&mut self) -> Option<&mut Screens> {
        let loading = |thread: &JoinHandle<_>| !thread.is_finished();
        if self.thread.as_ref().is_some_and(loading) {
            return None;
        }
        self.wait()
    }

    /// The screens, once they have loaded.
    pub fn wait(&mut self) -> Option<&mut Screens> {
        if let Some(thread) = self.thread.take() {
            self.screens = thread.join().unwrap_or_default();
        }
        self.screens.as_deref_mut()
    }
}
