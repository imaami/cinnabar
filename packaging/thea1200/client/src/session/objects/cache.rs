//! Keeps what one frame made for the next.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::Hash;

/// How many values a [`Cache`] keeps when no frame needs them.
const KEPT_VALUES: usize = 96;

/// Values that are made when a frame first needs them.
pub struct Cache<K, V> {
    values: HashMap<K, (V, u32)>,
    frame: u32,
}

impl<K, V> Default for Cache<K, V> {
    fn default() -> Self {
        Self {
            values: HashMap::new(),
            frame: 0,
        }
    }
}

impl<K: Eq + Hash, V> Cache<K, V> {
    /// Starts a frame. If there are many values, it drops those the last one did not need.
    pub fn next_frame(&mut self) {
        if self.values.len() > KEPT_VALUES {
            let last = self.frame;
            self.values.retain(|_, (_, used)| *used == last);
        }
        self.frame = self.frame.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        self.values.clear();
    }

    /// The value of `key`, which `make` makes the first time.
    pub fn get(&mut self, key: K, make: impl FnOnce(&K) -> V) -> &V {
        let (value, used) = match self.values.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let value = make(entry.key());
                entry.insert((value, 0))
            }
        };
        *used = self.frame;
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_values_go_only_when_there_are_many() {
        let mut cache = Cache::default();
        let mut made = Vec::new();
        for frame in 0..3 {
            cache.next_frame();
            for key in 0..KEPT_VALUES + 1 {
                if frame != 1 || key != 0 {
                    cache.get(key, |key| made.push(*key));
                }
            }
        }
        assert_eq!(made.len(), KEPT_VALUES + 2, "only 0 was made again");
        assert_eq!(made.last(), Some(&0));

        let mut few = Cache::default();
        few.get(1, |_| "first");
        few.next_frame();
        few.next_frame();
        assert_eq!(few.get(1, |_| "second"), &"first");
    }
}
