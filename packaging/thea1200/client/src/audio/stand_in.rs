//! Made-up sounds for a bundle without Minecraft's, so that clicks and blows are not silent.

use super::clips::Clip;
use super::library::Library;
use crate::sdl::AUDIO_SAMPLE_RATE;
use assets::{
    AudioAlternative, AudioDefinition, RuntimeAudioCatalog, SoundEventTables, encode_audio_catalog,
};
use client_ui::sound_requests::UI_CLICK;
use serde_json::json;
use std::f32::consts::TAU;
use std::sync::Arc;

/// A short tone that falls, with or without noise.
struct Thud {
    name: &'static str,
    hertz: f32,
    millis: u32,
    loudness: f32,
    noisy: bool,
}

const fn thud(name: &'static str, hertz: f32, millis: u32, loudness: f32, noisy: bool) -> Thud {
    Thud {
        name,
        hertz,
        millis,
        loudness,
        noisy,
    }
}

const THUDS: [Thud; 8] = [
    thud(UI_CLICK, 640.0, 28, 0.20, false),
    thud("break", 155.0, 95, 0.90, true),
    thud("place", 220.0, 70, 0.84, false),
    thud("step", 130.0, 45, 0.28, true),
    thud("splash", 260.0, 120, 0.40, true),
    thud("bite", 190.0, 60, 0.20, true),
    thud("gulp", 240.0, 80, 0.20, false),
    thud("burp", 90.0, 160, 0.40, true),
];

/// Every block sounds the same, and only what the player does makes a sound.
pub fn library() -> Library {
    let sounds = json!({
        "block_sounds": {"stone": {"events": {
            "break": "break", "hit": "step", "place": "place"}}},
        "interactive_sounds": {"block_sounds": {"stone": {"events": {
            "step": "step", "land": "step"}}}},
        "entity_sounds": {"entities": {"player": {"events": {
            "splash": "splash", "eat": "bite", "drink": "gulp", "drink.honey": "gulp",
            "hurt": "break"}}}},
        "individual_event_sounds": {"events": {"burp": "burp"}}
    });
    let definitions = THUDS.map(|thud| AudioDefinition {
        identifier: thud.name.into(),
        category: (thud.name == UI_CLICK).then(|| "ui".into()),
        subtitle: None,
        min_distance: None,
        max_distance: None,
        volume: None,
        pitch: None,
        use_legacy_max_distance: None,
        alternatives: [AudioAlternative {
            object_form: false,
            name: thud.name.into(),
            weight: 1,
            volume: None,
            pitch: None,
            is_3d: None,
            stream: None,
            load_on_low_memory: None,
        }]
        .into(),
    });
    let encoded = encode_audio_catalog([0; 32], [0; 32], &definitions);
    let definitions = encoded.and_then(|bytes| RuntimeAudioCatalog::decode(&bytes));
    Library {
        tables: Arc::new(SoundEventTables::from_json(&sounds, &json!({}))),
        definitions: definitions.expect("the made-up sounds are well-formed"),
    }
}

/// The made-up sound called `name`.
pub fn clip(name: &str) -> Option<Clip> {
    let thud = THUDS.iter().find(|thud| thud.name == name)?;
    let frames = AUDIO_SAMPLE_RATE * thud.millis / 1_000;
    let mut noise = 0x51a7_3c11_u32;
    let samples = (0..frames).map(|frame| {
        let (played, seconds) = (
            frame as f32 / frames as f32,
            frame as f32 / AUDIO_SAMPLE_RATE as f32,
        );
        let tone = (seconds * thud.hertz * TAU * (1.0 - 0.35 * played)).sin() * 0.65;
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let hiss = ((noise >> 16) as f32 / 32_768.0 - 1.0) * 0.45;
        let wave = tone + if thud.noisy { hiss } else { 0.0 };
        (wave * (1.0 - played).powi(2) * thud.loudness * 32_000.0) as i16
    });
    Some(Clip {
        channels: 1,
        rate: AUDIO_SAMPLE_RATE,
        samples: samples.collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_that_makes_a_made_up_sound_has_one() {
        let Library {
            tables,
            definitions,
        } = library();
        let routes = [
            tables.block("stone", "break"),
            tables.block("stone", "hit"),
            tables.block("stone", "place"),
            tables.interactive("minecraft:player", "step", "stone"),
            tables.interactive("minecraft:player", "land", "stone"),
            tables.entity("minecraft:player", "splash", None),
            tables.entity("minecraft:player", "eat", None),
            tables.entity("minecraft:player", "drink", None),
            tables.entity("minecraft:player", "drink.honey", None),
            tables.entity("minecraft:player", "hurt", None),
            tables.individual("burp").cloned(),
        ];
        let names = routes.map(|route| route.expect("a route").sound.to_string());
        for name in names.iter().map(String::as_str).chain([UI_CLICK]) {
            let definition = definitions.lookup(name).expect(name);
            let clip = clip(&definition.alternatives[0].name).expect(name);
            assert!(clip.samples.iter().any(|sample| sample.abs() > 1_000));
        }
    }
}
