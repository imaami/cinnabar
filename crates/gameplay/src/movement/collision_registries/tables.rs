//! Carrier rows shared by both network ID views and their session-local additions.

use super::{BTreeMap, InteractionBlock, RegistryRecord, mining, multipart, sleeping};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(super) struct Rows<T> {
    pub(super) carrier: Arc<[T]>,
    pub(super) hashes: Option<assets::NetworkHashIndex>,
    pub(super) custom: BTreeMap<u32, T>,
}

impl<T> Rows<T> {
    /// Keeps unbuilt ID modes empty even if the other mode has a complete carrier.
    pub(super) fn views(
        rows: Vec<T>,
        sequential: bool,
        hashes: Option<&assets::NetworkHashIndex>,
    ) -> (Arc<Self>, Arc<Self>) {
        let rows: Arc<[T]> = rows.into();
        let view = |enabled, hashes| {
            Arc::new(Self {
                carrier: if enabled {
                    Arc::clone(&rows)
                } else {
                    Arc::default()
                },
                hashes,
                custom: BTreeMap::new(),
            })
        };
        (
            view(sequential, None),
            view(hashes.is_some(), hashes.cloned()),
        )
    }

    /// Hashes which miss the carrier may belong to a custom session state.
    pub(super) fn get(&self, id: &u32) -> Option<&T> {
        let row = match &self.hashes {
            Some(hashes) => hashes.get(*id),
            None => Some(*id),
        };
        row.and_then(|index| self.carrier.get(index as usize))
            .or_else(|| self.custom.get(id))
    }
}

pub(super) type InteractionBlocks = Rows<InteractionBlock>;
pub(super) type StateIds = hashbrown::HashMap<u32, hashbrown::HashMap<Arc<str>, (u32, u32)>>;

pub(super) struct State {
    pub(super) canonical: Arc<str>,
    pub(super) key: Arc<str>,
    pub(super) values: Option<protocol::DiggerStates>,
    pub(super) bed_rotation: Option<f32>,
    pub(super) second_part: Option<[i32; 3]>,
}

#[derive(Default)]
pub(super) struct States {
    scratch: Vec<u8>,
    pub(super) rows: Vec<State>,
    /// The first row of each canonical state, whose strings all later ones share.
    first: hashbrown::HashMap<Arc<str>, usize>,
}

impl States {
    /// Reuses canonical JSON for reverse lookup when it already has the serializer's order.
    pub(super) fn push(
        &mut self,
        record: &RegistryRecord,
        fields: &serde_json::Map<String, serde_json::Value>,
    ) {
        let (canonical, key, values) = match self.first.get(record.canonical_state.as_ref()) {
            Some(&row) => {
                let state = &self.rows[row];
                (
                    Arc::clone(&state.canonical),
                    Arc::clone(&state.key),
                    state.values.clone(),
                )
            }
            None => self.read(record, fields),
        };
        let facts = assets::facts::BlockFact {
            traits: record.traits,
            ..Default::default()
        };
        self.rows.push(State {
            canonical,
            key,
            values,
            bed_rotation: sleeping::rotation(fields),
            second_part: multipart::second_part_offset(facts, fields),
        });
    }

    /// The strings of a canonical state that the next row is the first to have.
    fn read(
        &mut self,
        record: &RegistryRecord,
        fields: &serde_json::Map<String, serde_json::Value>,
    ) -> (Arc<str>, Arc<str>, Option<protocol::DiggerStates>) {
        let canonical: Arc<str> = record.canonical_state.as_ref().into();
        self.first.insert(Arc::clone(&canonical), self.rows.len());
        self.scratch.clear();
        serde_json::to_writer(&mut self.scratch, fields).expect("state fields serialize");
        let key = if self.scratch == canonical.as_bytes() {
            Arc::clone(&canonical)
        } else {
            Arc::from(std::str::from_utf8(&self.scratch).expect("JSON is UTF-8"))
        };
        (canonical, key, mining::native_states(Some(fields)))
    }
}
