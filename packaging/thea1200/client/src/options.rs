//! Player options kept beside the saved worlds (`cinnabar-options.txt`).

use crate::worlds::{default_worlds_root, write_durably};
use std::path::{Path, PathBuf};

const FILENAME: &str = "cinnabar-options.txt";
/// Bedrock's default brightness, in percent.
const DEFAULT_BRIGHTNESS: u8 = 50;

/// Options that hold for every world.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    path: PathBuf,
    /// How much the dark is lifted, in percent.
    pub brightness: u8,
}

impl Options {
    /// Reads the player's options; missing or unreadable ones keep their defaults.
    pub fn load() -> Self {
        let worlds = default_worlds_root();
        Self::load_from(worlds.parent().unwrap_or(Path::new("")))
    }

    fn load_from(dir: &Path) -> Self {
        let path = dir.join(FILENAME);
        let mut options = Self {
            brightness: DEFAULT_BRIGHTNESS,
            path,
        };
        let saved = std::fs::read_to_string(&options.path).unwrap_or_default();
        for (key, value) in saved.lines().filter_map(|line| line.split_once('=')) {
            if key.trim() == "brightness"
                && let Ok(percent) = value.trim().parse::<u8>()
            {
                options.brightness = percent.min(100);
            }
        }
        options
    }

    /// Records the options if they changed since they were last read or recorded.
    pub fn store(&self) {
        let dir = self.path.parent().unwrap_or(Path::new(""));
        if *self == Self::load_from(dir) {
            return;
        }
        let body = format!("brightness={}\n", self.brightness);
        if let Err(error) = write_durably(&self.path, &body) {
            eprintln!("options not saved: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_survive_a_restart_and_bad_values_fall_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut options = Options::load_from(dir.path());
        assert_eq!(options.brightness, DEFAULT_BRIGHTNESS);

        options.brightness = 80;
        options.store();
        assert_eq!(Options::load_from(dir.path()), options);

        for (saved, expected) in [("brightness=250", 100), ("brightness=dark\n", 50), ("", 50)] {
            std::fs::write(dir.path().join(FILENAME), saved).expect("write");
            assert_eq!(
                Options::load_from(dir.path()).brightness,
                expected,
                "{saved}"
            );
        }
    }
}
