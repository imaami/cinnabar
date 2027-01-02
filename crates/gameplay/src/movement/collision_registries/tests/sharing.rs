//! Most states of the palette look and behave like others, so the tables keep what they have in common
//! only once.

use std::collections::HashSet;

use super::*;

#[test]
fn equal_states_share_their_memory_and_keep_their_meaning() {
    let records = assets::read_registry_for_protocol(BREG_V2259, 2259).unwrap();
    let physics = assets::read_physics_registry_for_protocol(
        include_bytes!("../../../../../assets/data/block-physics-v2259.bin"),
        BREG_V2259,
        &records,
        2259,
    )
    .unwrap();
    let registries = PhysicsCollisionRegistries::from_decoded(&records, &physics).unwrap();
    let texts = &registries.canonical_states.carrier;
    let blocks = &registries.interaction_blocks.carrier;
    assert_eq!((texts.len(), blocks.len()), (records.len(), records.len()));

    for ((record, text), block) in records.iter().zip(texts.iter()).zip(blocks.iter()) {
        assert_eq!(**text, *record.canonical_state);
        assert_eq!(*block.identifier, *record.name);
        let fields = serde_json::from_str::<serde_json::Value>(text).unwrap();
        let states = super::super::mining::native_states(fields.as_object());
        assert_eq!(block.states, states, "{} {text}", record.name);
        let shapes = physics.by_sequential_id(record.sequential_id).unwrap();
        let tags = shapes.shapes.as_ref().unwrap().tags.iter();
        assert!(
            block
                .tags
                .iter()
                .map(AsRef::as_ref)
                .eq(tags.map(AsRef::as_ref))
        );
    }

    let kept: HashSet<_> = texts.iter().map(|text| text.as_ptr()).collect();
    let distinct: HashSet<_> = texts.iter().collect();
    assert_eq!(kept.len(), distinct.len());
    let states = blocks.iter().filter_map(|block| block.states.as_ref());
    let kept: HashSet<_> = states.map(|states| states.as_ptr()).collect();
    assert!(kept.len() <= distinct.len());
    let kept: HashSet<_> = blocks
        .iter()
        .map(|block| block.identifier.as_ptr())
        .collect();
    let distinct: HashSet<_> = blocks.iter().map(|block| &block.identifier).collect();
    assert!(
        kept.len() < distinct.len() * 11 / 10,
        "{} names",
        kept.len()
    );
    let kept: HashSet<_> = blocks.iter().map(|block| block.tags.as_ptr()).collect();
    assert!(kept.len() < 2 * distinct.len(), "{} tag lists", kept.len());
}
