use serde_json::json;
use sound_routing::{destroy_block_request, level_sound_request};

use super::*;

#[test]
fn dead_bush_break_packets_produce_audible_offline_sources() {
    let tables = SoundEventTables::from_json(
        &json!({"block_sounds": {
            "deadbush": {"base": "grass", "events": {"ambient": "bush.rustle"}},
            "grass": {"events": {"break": {
                "sound": "dig.grass", "volume": 0.7, "pitch": [0.8, 1.0]
            }}}
        }}),
        &json!({"deadbush": "deadbush"}),
    );
    assert_audible_dead_bush_breaks(engine(&[("dig.grass", "block")]), &tables);
}

/// Checks both server break routes through the actual mixer source without opening a device.
fn assert_audible_dead_bush_breaks(mut engine: AudioEngine, tables: &SoundEventTables) -> Vec<f32> {
    let position = [1.5, 2.5, 3.5];
    let event = protocol::LevelAudioEvent {
        sound_event: Arc::from("break"),
        position,
        data: 7,
        actor_identifier: Arc::from(""),
        is_baby: false,
        is_global: false,
        actor_unique_id: 0,
        fire_at_position: None,
    };
    let identifier = |id| (id == 7).then(|| "minecraft:deadbush".to_owned());
    let requests = [
        level_sound_request(tables, &event, &identifier, None).expect("dead bush break sound"),
        destroy_block_request(tables, 2001, position, 7, &identifier, None)
            .expect("dead bush destroy sound"),
    ];
    let grass = tables.block("grass", "break").expect("grass break route");
    let listener = Listener {
        position,
        right: [1.0, 0.0, 0.0],
    };
    let mut captured = Vec::new();
    for request in requests {
        assert_eq!(&*request.name, &*grass.sound);
        assert_eq!(request.volume, grass.volume);
        assert_eq!(request.pitch, grass.pitch);
        assert_eq!(request.position, Some(position));
        engine.enqueue(request);
        let mut sources = Vec::new();
        test_time::eventually("dead bush sound decoded and started", || {
            sources = engine.pump(Some(listener), 0.0, &AudioSettings::default());
            !sources.is_empty()
        });
        assert_eq!(sources.len(), 1);
        let samples: Vec<_> = sources.pop().unwrap().collect();
        assert!(!samples.is_empty());
        assert!(samples.iter().all(|sample| sample.is_finite()));
        assert!(samples.iter().any(|sample| sample.abs() > 0.0001));
        captured.extend(samples);
    }
    captured
}

#[test]
fn dead_bush_break_uses_loaded_audio_carriers_offline() {
    let (Some(bank_path), Some(catalog_path)) = (
        std::env::var_os("CINNABAR_TEST_AUDIO_BANK"),
        std::env::var_os("CINNABAR_TEST_AUDIO_CATALOG"),
    ) else {
        eprintln!("missing-fixture: CINNABAR_TEST_AUDIO_BANK and CINNABAR_TEST_AUDIO_CATALOG");
        return;
    };
    let catalog = assets::RuntimeAudioCatalog::decode(
        &std::fs::read(catalog_path).expect("audio catalog fixture"),
    )
    .expect("valid audio catalog fixture");
    let bank = SoundBank::open(std::path::Path::new(&bank_path), Some(Arc::new(catalog)))
        .expect("valid audio bank fixture")
        .expect("audio bank fixture present");
    let tables = bank.tables().clone();
    let samples = assert_audible_dead_bush_breaks(AudioEngine::new(Some(bank)), &tables);
    let peak = samples
        .iter()
        .map(|sample| sample.abs())
        .fold(0.0_f32, f32::max);
    eprintln!(
        "dead bush offline output: {} stereo samples, peak {peak}",
        samples.len()
    );
    if let Some(path) = std::env::var_os("CINNABAR_TEST_AUDIO_CAPTURE") {
        let bytes: Vec<_> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        std::fs::write(path, bytes).expect("offline f32 stereo capture");
    }
}
