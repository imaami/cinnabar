//! A block's identity and its state properties, parsed from the registry's canonical state JSON.

use std::{collections::BTreeMap, sync::Arc};

use assets::{
    NetworkIdMode,
    facts::{BlockEntityBacking, BlockEntityFacts},
};
use gameplay::movement::PhysicsCollisionRegistries;
use serde_json::Value;

/// What the registries know about the block a block entity belongs to.
pub struct BlockInfo {
    pub name: Arc<str>,
    pub state: BlockState,
    /// The block entity the block carries, if it has one.
    pub backing: Option<BlockEntityBacking<'static>>,
}

impl BlockInfo {
    /// Looks up the block of `runtime_id`, or `None` for an id the session doesn't know.
    pub fn of(
        registries: &PhysicsCollisionRegistries,
        mode: NetworkIdMode,
        runtime_id: u32,
    ) -> Option<Self> {
        Some(Self {
            name: Arc::from(registries.block_identifier(mode, runtime_id)?),
            state: registries
                .block_canonical_state(mode, runtime_id)
                .map(BlockState::parse)
                .unwrap_or_default(),
            backing: BlockEntityFacts::pinned().for_registry(
                runtime_id,
                mode,
                registries.breg_sha256(),
            ),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum StateValue {
    Int(i64),
    Text(Box<str>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockState(BTreeMap<Box<str>, StateValue>);

impl BlockState {
    /// Accepts typed (`{"type": .., "value": ..}`) and plain values; anything else is ignored.
    pub fn parse(canonical: &str) -> Self {
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(canonical) else {
            return Self::default();
        };
        let values = map
            .into_iter()
            .filter_map(|(key, value)| {
                let raw = match value {
                    Value::Object(mut typed) => typed.remove("value")?,
                    other => other,
                };
                let value = match raw {
                    Value::Bool(flag) => StateValue::Int(i64::from(flag)),
                    Value::Number(number) => StateValue::Int(number.as_i64()?),
                    Value::String(text) => StateValue::Text(text.into()),
                    _ => return None,
                };
                Some((key.into(), value))
            })
            .collect();
        Self(values)
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        match self.0.get(key)? {
            StateValue::Int(value) => Some(*value),
            StateValue::Text(_) => None,
        }
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            StateValue::Text(value) => Some(value),
            StateValue::Int(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typed_and_plain_values() {
        let state = BlockState::parse(
            r#"{"facing_direction":{"type":"int","value":3},"minecraft:cardinal_direction":{"type":"string","value":"west"},"open_bit":true,"n":5}"#,
        );
        assert_eq!(state.int("facing_direction"), Some(3));
        assert_eq!(state.text("minecraft:cardinal_direction"), Some("west"));
        assert_eq!(state.int("open_bit"), Some(1));
        assert_eq!(state.int("n"), Some(5));
        assert_eq!(state.text("facing_direction"), None);
        assert_eq!(BlockState::parse("not json"), BlockState::default());
    }
}
