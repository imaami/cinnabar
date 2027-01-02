//! Persistent local world directory scanning and metadata (`worlds/<slug>/cinnabar-world.txt`).

use crate::cli::{LocalGameMode, LocalWorldOptions};
use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const META_FILENAME: &str = "cinnabar-world.txt";

/// Metadata for one saved local world directory under `worlds/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldEntry {
    pub dir: PathBuf,
    pub name: String,
    pub mode: LocalGameMode,
    pub flat: bool,
    /// The daylight cycle is stopped at noon.
    pub always_day: bool,
    /// It rains and storms from time to time.
    pub weather: bool,
    pub last_played: u64,
}

/// Resolves the `worlds/` directory beside the executable (or in the current directory).
pub fn default_worlds_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        return parent.join("worlds");
    }
    PathBuf::from("worlds")
}

/// The login device that this install's offline players belong to, kept with their worlds.
pub fn device_profile_file() -> PathBuf {
    default_worlds_root().join("cinnabar-device.json")
}

/// Scans `worlds_root` for saved local world folders and sorts most-recently-played first.
pub fn scan_worlds(worlds_root: &Path) -> Vec<WorldEntry> {
    let Ok(entries) = std::fs::read_dir(worlds_root) else {
        return Vec::new();
    };
    let mut worlds = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if folder_name(&path).is_none_or(|name| name.starts_with('.')) {
            continue;
        }
        let meta_path = path.join(META_FILENAME);
        let has_save = meta_path.is_file() || path.join("db").is_dir();
        if !has_save {
            continue;
        }
        worlds.push(read_world(&path));
    }
    worlds.sort_by(|a, b| {
        b.last_played
            .cmp(&a.last_played)
            .then_with(|| a.name.cmp(&b.name))
    });
    worlds
}

fn folder_name(dir: &Path) -> Option<&str> {
    dir.file_name().and_then(|name| name.to_str())
}

/// The world `options` open: what it was saved with, in the mode and terrain they ask for.
pub fn open_world(options: &LocalWorldOptions) -> WorldEntry {
    let dir = options
        .world_dir
        .clone()
        .unwrap_or_else(|| default_worlds_root().join("default"));
    WorldEntry {
        mode: options.game_mode,
        flat: options.flat,
        ..read_world(&dir)
    }
}

/// Reads the world saved in `dir`; its folder name stands in for a missing name and mode.
fn read_world(dir: &Path) -> WorldEntry {
    let folder_name = folder_name(dir).unwrap_or_default();
    let mut name = if folder_name == "default" {
        String::from("My World")
    } else {
        folder_name.replace(['-', '_'], " ")
    };
    let mut mode = if folder_name.to_ascii_lowercase().starts_with("survival") {
        LocalGameMode::Survival
    } else {
        LocalGameMode::Creative
    };
    let mut flat = false;
    let mut always_day = false;
    let mut weather = true;
    let mut last_played = 0u64;

    if let Ok(contents) = std::fs::read_to_string(dir.join(META_FILENAME)) {
        for line in contents.lines() {
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "name" if !val.trim().is_empty() => name = val.trim().to_owned(),
                "mode" => {
                    mode = if val.trim().eq_ignore_ascii_case("survival") {
                        LocalGameMode::Survival
                    } else {
                        LocalGameMode::Creative
                    };
                }
                "flat" => flat = val.trim().eq_ignore_ascii_case("true"),
                "always_day" => always_day = val.trim().eq_ignore_ascii_case("true"),
                "weather" => weather = !val.trim().eq_ignore_ascii_case("false"),
                "last_played" => {
                    if let Ok(ts) = val.trim().parse::<u64>() {
                        last_played = ts;
                    }
                }
                _ => {}
            }
        }
    }
    WorldEntry {
        dir: dir.to_path_buf(),
        name,
        mode,
        flat,
        always_day,
        weather,
        last_played,
    }
}

/// Records `entry` in its world directory.
pub fn save_world(entry: &WorldEntry) -> Result<()> {
    std::fs::create_dir_all(&entry.dir)
        .with_context(|| format!("create world dir {}", entry.dir.display()))?;
    let body = format!(
        "name={}\nmode={}\nflat={}\nalways_day={}\nweather={}\nlast_played={}\n",
        entry.name,
        entry.mode.as_flag(),
        entry.flat,
        entry.always_day,
        entry.weather,
        entry.last_played
    );
    write_durably(&entry.dir.join(META_FILENAME), &body)
}

/// Replaces `path` whole, so a console switched off at any moment keeps the old file or the new.
pub fn write_durably(path: &Path, body: &str) -> Result<()> {
    let staged = path.with_extension("new");
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&staged, path)?;
        if let Some(dir) = path.parent()
            && let Ok(dir) = std::fs::File::open(dir)
        {
            let _ = dir.sync_all();
        }
        Ok(())
    };
    write().with_context(|| format!("write {}", path.display()))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Updates `last_played` so this world floats to the top of the launcher list.
pub fn touch_world(entry: &WorldEntry) -> Result<()> {
    let mut updated = entry.clone();
    updated.last_played = unix_now();
    save_world(&updated)
}

/// Creates a new numbered Creative or Survival world directory under `worlds_root`.
pub fn create_world(worlds_root: &Path, mode: LocalGameMode, flat: bool) -> Result<WorldEntry> {
    std::fs::create_dir_all(worlds_root)
        .with_context(|| format!("create worlds root {}", worlds_root.display()))?;
    let (prefix, label_prefix) = match mode {
        LocalGameMode::Creative => ("creative", "Creative World"),
        LocalGameMode::Survival => ("survival", "Survival World"),
    };
    let mut n = 1u32;
    let dir = loop {
        let candidate = worlds_root.join(format!("{prefix}-{n}"));
        if !candidate.exists() {
            break candidate;
        }
        n = n.saturating_add(1);
    };
    let entry = WorldEntry {
        dir,
        name: format!("{label_prefix} {n}"),
        mode,
        flat,
        always_day: false,
        weather: true,
        last_played: unix_now(),
    };
    save_world(&entry)?;
    Ok(entry)
}

/// Deletes a world directory after verifying it resides directly inside `worlds_root`.
pub fn delete_world(worlds_root: &Path, entry: &WorldEntry) -> Result<()> {
    if entry.dir.parent() != Some(worlds_root) {
        anyhow::bail!("refusing to delete directory outside worlds root");
    }
    if entry.dir.exists() {
        std::fs::remove_dir_all(&entry.dir)
            .with_context(|| format!("delete world {}", entry.dir.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_scans_and_deletes_worlds_with_metadata() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("worlds");
        assert!(scan_worlds(&root).is_empty());

        let w1 = create_world(&root, LocalGameMode::Creative, false).expect("create w1");
        let w2 = create_world(&root, LocalGameMode::Survival, false).expect("create w2");
        assert_eq!(w1.name, "Creative World 1");
        assert_eq!(w2.name, "Survival World 1");
        assert_eq!(scan_worlds(&root).len(), 2);

        delete_world(&root, &w1).expect("delete w1");
        let remaining = scan_worlds(&root);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].name, "Survival World 1");
        assert_eq!(remaining[0].mode, LocalGameMode::Survival);
    }

    #[test]
    fn a_world_reopens_with_the_settings_it_was_left_in() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut world = create_world(dir.path(), LocalGameMode::Survival, false).expect("create");
        assert!(!world.always_day && world.weather);
        world.always_day = true;
        world.weather = false;
        world.mode = LocalGameMode::Creative;
        save_world(&world).expect("save");

        assert_eq!(scan_worlds(dir.path()), [world.clone()]);
        let opened = open_world(&LocalWorldOptions {
            world_dir: Some(world.dir.clone()),
            server: None,
            game_mode: LocalGameMode::Creative,
            flat: false,
        });
        assert_eq!(opened, world);
    }

    #[test]
    fn recovers_mode_from_folder_name_when_metadata_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("worlds");
        let survival_dir = root.join("survival-1");
        std::fs::create_dir_all(&survival_dir).expect("mkdir");
        std::fs::write(survival_dir.join(META_FILENAME), "").expect("empty meta");

        let scanned = scan_worlds(&root);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].mode, LocalGameMode::Survival);
        assert!(scanned[0].weather, "older worlds have weather too");
    }
}
