//! Which sounds there are, what each event plays, and the files that hold them.

use super::clips::Clip;
use super::stand_in;
use anyhow::{Context as _, Result};
use assets::sound_bank::{HEADER_BYTES, SoundBankIndex, sound_bank_prefix_len};
use assets::{RuntimeAudioCatalog, SoundEventTables, carriers, decode_sound};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::sync::Arc;

/// What events sound like, and what each sound plays.
pub struct Library {
    pub tables: Arc<SoundEventTables>,
    pub definitions: RuntimeAudioCatalog,
}

/// Where the sounds' files are.
pub enum SoundFiles {
    Bank { file: File, index: SoundBankIndex },
    MadeUp,
}

impl SoundFiles {
    pub fn read(&mut self, path: &str) -> Option<Clip> {
        let Self::Bank { file, index } = self else {
            return stand_in::clip(path);
        };
        let entry = index.entry(path)?;
        let mut bytes = vec![0; entry.len as usize];
        file.seek(SeekFrom::Start(entry.offset))
            .and_then(|_| file.read_exact(&mut bytes))
            .inspect_err(|error| eprintln!("the sound {path} cannot be read: {error}"))
            .ok()?;
        let sound = decode_sound(&bytes)
            .inspect_err(|error| eprintln!("the sound {path} cannot be played: {error}"))
            .ok()?;
        Some(Clip {
            channels: usize::from(sound.channels.max(1)),
            rate: sound.sample_rate,
            samples: sound.samples.into(),
        })
    }
}

/// Opens Minecraft's sounds in `assets_dir`.
pub fn open(assets_dir: &Path) -> Result<(Library, SoundFiles)> {
    let path = assets_dir.join(carriers::AUDIO.output);
    let definitions = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    let definitions = RuntimeAudioCatalog::decode(&definitions)?;

    let path = assets_dir.join(carriers::AUDIO_BANK.output);
    let mut file = File::open(&path).with_context(|| format!("open {}", path.display()))?;
    let mut head = vec![0; HEADER_BYTES];
    file.read_exact(&mut head)?;
    head.resize(sound_bank_prefix_len(&head)?, 0);
    file.read_exact(&mut head[HEADER_BYTES..])?;
    let index = SoundBankIndex::decode_prefix(&head)?;
    drop(head);
    let sounds = pack_json::parse_jsonc(index.sounds_json())?;
    let materials = pack_json::parse_jsonc(index.materials_json())?;
    let library = Library {
        tables: Arc::new(SoundEventTables::from_json(&sounds, &materials)),
        definitions,
    };
    Ok((library, SoundFiles::Bank { file, index }))
}
