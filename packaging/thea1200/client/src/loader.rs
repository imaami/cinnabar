//! Loads artwork beside the start of the world, which would otherwise wait for it.

use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};

/// What another thread loads, or nothing for a bundle without its files.
pub struct Loader<T> {
    incoming: Option<Receiver<Box<T>>>,
    loaded: Option<Box<T>>,
}

impl<T> Default for Loader<T> {
    fn default() -> Self {
        Self {
            incoming: None,
            loaded: None,
        }
    }
}

impl<T> Loader<T> {
    /// Where the thread puts what it loaded. Dropping it unused means there is nothing.
    pub fn pair() -> (SyncSender<Box<T>>, Self) {
        let (outgoing, incoming) = sync_channel(1);
        let loader = Self {
            incoming: Some(incoming),
            loaded: None,
        };
        (outgoing, loader)
    }

    /// What was loaded, unless that is still going on.
    pub fn loaded(&mut self) -> Option<&mut T> {
        match self.incoming.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) => return None,
            Some(received) => {
                self.loaded = received.ok();
                self.incoming = None;
            }
            None => {}
        }
        self.loaded.as_deref_mut()
    }

    /// Whether loading is over and left nothing.
    pub fn is_missing(&mut self) -> bool {
        self.loaded().is_none() && self.incoming.is_none()
    }

    /// What was loaded, once that is over. The game would stand still meanwhile.
    #[cfg(test)]
    pub fn wait(&mut self) -> Option<&mut T> {
        if let Some(incoming) = self.incoming.take() {
            self.loaded = incoming.recv().ok();
        }
        self.loaded.as_deref_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_there_until_the_thread_delivers() {
        let (outgoing, mut loader) = Loader::pair();
        assert_eq!(loader.loaded(), None);
        assert!(!loader.is_missing());
        outgoing.send(Box::new(7)).unwrap();
        assert!(!loader.is_missing());
        assert_eq!(loader.loaded(), Some(&mut 7));
        assert_eq!(loader.wait(), Some(&mut 7));
    }

    #[test]
    fn a_thread_without_its_files_delivers_nothing() {
        let (outgoing, mut loader) = Loader::<u8>::pair();
        drop(outgoing);
        assert!(loader.is_missing());
        assert_eq!(loader.wait(), None);
        assert_eq!(loader.loaded(), None);
    }
}
