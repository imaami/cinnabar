//! Decoded sounds. Another thread reads them, so no frame waits for a file.

use super::library::SoundFiles;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};

/// Decoded sounds that stay in memory. Most take less than 100 KiB.
const BUDGET_BYTES: usize = 8 * 1024 * 1024;

/// One decoded sound.
#[derive(Debug)]
pub struct Clip {
    pub channels: usize,
    pub rate: u32,
    /// Interleaved.
    pub samples: Box<[i16]>,
}

impl Clip {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    fn bytes(&self) -> usize {
        size_of_val(&*self.samples)
    }
}

/// A file that was read, or that has nothing to play.
pub type Loaded = (Box<str>, Option<Clip>);

/// What is known about a file.
enum Entry {
    Loading,
    Silent,
    Ready { clip: Arc<Clip>, last_use: u64 },
}

/// Where a wanted sound stands.
pub enum Lookup {
    Loading,
    Silent,
    Ready(Arc<Clip>),
}

/// The sounds that were played lately.
pub struct Clips {
    wanted: Sender<Box<str>>,
    loaded: Receiver<Loaded>,
    entries: HashMap<Box<str>, Entry>,
    bytes: usize,
    uses: u64,
}

impl Clips {
    /// Asks for files through `wanted` and gets them from `loaded`, as [`serve`] answers.
    pub fn new(wanted: Sender<Box<str>>, loaded: Receiver<Loaded>) -> Self {
        Self {
            wanted,
            loaded,
            entries: HashMap::new(),
            bytes: 0,
            uses: 0,
        }
    }

    /// Looks up the file at `path`, which starts to load when it is new.
    pub fn get(&mut self, path: &str) -> Lookup {
        while let Ok((path, clip)) = self.loaded.try_recv() {
            self.keep(path, clip);
        }
        match self.entries.get_mut(path) {
            Some(Entry::Loading) => Lookup::Loading,
            Some(Entry::Silent) => Lookup::Silent,
            Some(Entry::Ready { clip, last_use }) => {
                self.uses += 1;
                *last_use = self.uses;
                Lookup::Ready(Arc::clone(clip))
            }
            None if self.wanted.send(path.into()).is_ok() => {
                self.entries.insert(path.into(), Entry::Loading);
                Lookup::Loading
            }
            None => Lookup::Silent,
        }
    }

    fn keep(&mut self, path: Box<str>, clip: Option<Clip>) {
        let Some(clip) = clip else {
            self.entries.insert(path, Entry::Silent);
            return;
        };
        self.bytes += clip.bytes();
        self.uses += 1;
        let entry = Entry::Ready {
            clip: Arc::new(clip),
            last_use: self.uses,
        };
        self.entries.insert(path, entry);
        while self.bytes > BUDGET_BYTES && self.forget_oldest() {}
    }

    /// Drops the sound that was not played for the longest time, unless it is the only one.
    fn forget_oldest(&mut self) -> bool {
        let ready = self.entries.iter().filter_map(|(path, entry)| match entry {
            Entry::Ready { clip, last_use } if *last_use != self.uses => {
                Some((*last_use, path, clip.bytes()))
            }
            _ => None,
        });
        let Some((_, path, bytes)) = ready.min_by_key(|(last_use, ..)| *last_use) else {
            return false;
        };
        let path = path.clone();
        self.entries.remove(&path);
        self.bytes -= bytes;
        true
    }
}

/// Reads every file that is `wanted` until nobody listens any more.
pub fn serve(mut files: SoundFiles, wanted: &Receiver<Box<str>>, loaded: &Sender<Loaded>) {
    for path in wanted {
        let clip = files.read(&path);
        if loaded.send((path, clip)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn clip(bytes: usize) -> Option<Clip> {
        Some(Clip {
            channels: 1,
            rate: 44_100,
            samples: vec![0; bytes / 2].into(),
        })
    }

    #[test]
    fn a_file_is_asked_for_once_and_then_stays() {
        let (wanted, asked) = channel();
        let (answer, loaded) = channel();
        let mut clips = Clips::new(wanted, loaded);
        assert!(matches!(clips.get("dig"), Lookup::Loading));
        assert!(matches!(clips.get("dig"), Lookup::Loading));
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), ["dig".into()]);
        answer.send(("dig".into(), clip(8))).unwrap();
        assert!(matches!(clips.get("dig"), Lookup::Ready(clip) if clip.frames() == 4));
        // A file that cannot be played is not read again either.
        assert!(matches!(clips.get("record"), Lookup::Loading));
        answer.send(("record".into(), None)).unwrap();
        assert!(matches!(clips.get("record"), Lookup::Silent));
        assert_eq!(asked.try_iter().count(), 1);
    }

    #[test]
    fn the_least_used_sounds_make_room() {
        let (wanted, asked) = channel();
        let (answer, loaded) = channel();
        let mut clips = Clips::new(wanted, loaded);
        for path in ["old", "step", "new"] {
            clips.get(path);
            answer
                .send((path.into(), clip(BUDGET_BYTES / 5 * 2)))
                .unwrap();
            if path == "new" {
                // Played since "old" was, so "old" is the one to go.
                clips.get("step");
            }
        }
        assert!(matches!(clips.get("step"), Lookup::Ready(_)));
        assert!(matches!(clips.get("new"), Lookup::Ready(_)));
        asked.try_iter().for_each(drop);
        assert!(matches!(clips.get("old"), Lookup::Loading));
        assert_eq!(asked.try_iter().count(), 1);
        // One sound larger than everything else together still plays.
        clips.get("thunder");
        answer
            .send(("thunder".into(), clip(BUDGET_BYTES * 2)))
            .unwrap();
        assert!(matches!(clips.get("thunder"), Lookup::Ready(_)));
        assert!(clips.bytes >= BUDGET_BYTES * 2);
        assert!(matches!(clips.get("step"), Lookup::Loading));
    }
}
