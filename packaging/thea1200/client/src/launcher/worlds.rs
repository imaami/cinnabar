//! Persistent local world directory scanning and metadata (`worlds/<slug>/cinnabar-world.txt`).

use crate::cli::LocalGameMode;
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
        let Some(folder_name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if folder_name.starts_with('.') {
            continue;
        }
        let meta_path = path.join(META_FILENAME);
        let has_save = meta_path.is_file() || path.join("db").is_dir();
        if !has_save {
            continue;
        }
        worlds.push(read_world_entry(&path, folder_name));
    }
    worlds.sort_by(|a, b| {
        b.last_played
            .cmp(&a.last_played)
            .then_with(|| a.name.cmp(&b.name))
    });
    worlds
}

fn read_world_entry(dir: &Path, folder_name: &str) -> WorldEntry {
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
        last_played,
    }
}

fn write_world_meta(entry: &WorldEntry) -> Result<()> {
    std::fs::create_dir_all(&entry.dir)
        .with_context(|| format!("create world dir {}", entry.dir.display()))?;
    let body = format!(
        "name={}\nmode={}\nflat={}\nlast_played={}\n",
        entry.name,
        entry.mode.as_flag(),
        entry.flat,
        entry.last_played
    );
    let meta_path = entry.dir.join(META_FILENAME);
    let mut file = std::fs::File::create(&meta_path)
        .with_context(|| format!("create world metadata in {}", entry.dir.display()))?;
    file.write_all(body.as_bytes())
        .with_context(|| format!("write world metadata in {}", entry.dir.display()))?;
    // Flush metadata immediately so async-mounted USB sticks never leave 0-byte descriptors.
    file.sync_all()
        .with_context(|| format!("sync world metadata in {}", entry.dir.display()))?;
    if let Ok(dir) = std::fs::File::open(&entry.dir) {
        let _ = dir.sync_all();
    }
    Ok(())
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
    write_world_meta(&updated)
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
        last_played: unix_now(),
    };
    write_world_meta(&entry)?;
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
    fn recovers_mode_from_folder_name_when_metadata_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("worlds");
        let survival_dir = root.join("survival-1");
        std::fs::create_dir_all(&survival_dir).expect("mkdir");
        std::fs::write(survival_dir.join(META_FILENAME), "").expect("empty meta");

        let scanned = scan_worlds(&root);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].mode, LocalGameMode::Survival);
    }
}
