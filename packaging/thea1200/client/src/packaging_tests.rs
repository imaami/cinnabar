//! The bundle and its instructions name every file the client reads.

use assets::carriers::{self, Carrier};

const READ: [&Carrier; 16] = [
    &carriers::WORLD,
    &carriers::HUD,
    &carriers::ICON,
    &carriers::BLOCK_ENTITY,
    &carriers::ENTITY,
    &carriers::ACTOR,
    &carriers::ATMOSPHERE,
    &carriers::WEATHER,
    &carriers::PARTICLE,
    &carriers::AUDIO_BANK,
    &carriers::AUDIO,
    &carriers::UI,
    &carriers::LANG,
    &carriers::EQUIPMENT,
    &carriers::STARTER_SKINS,
    &carriers::FONT,
];

#[test]
fn the_bundle_and_the_readme_list_every_asset_file() {
    let texts = [
        include_str!("../../build-armhf.sh"),
        include_str!("../../README.md"),
    ];
    for carrier in READ {
        for text in texts {
            assert!(text.contains(carrier.output), "{}", carrier.output);
        }
    }
}
