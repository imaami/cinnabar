//! The player's skin.

use assets::carriers;
use assets::starter_skins::{STARTER_SKIN_SIDE, decode_starter_skins};
use protocol::ClientSkin;
use std::path::Path;

/// The first starter skin in `assets_dir`, else a plain stand-in.
pub fn load(assets_dir: Option<&Path>) -> ClientSkin {
    let starter = assets_dir
        .and_then(|dir| std::fs::read(dir.join(carriers::STARTER_SKINS.output)).ok())
        .and_then(|bytes| {
            decode_starter_skins(&bytes)
                .inspect_err(|error| eprintln!("the player wears a stand-in skin: {error}"))
                .ok()
        })
        .and_then(|carrier| carrier.skins.into_iter().next());
    let (id, rgba8, slim) = match starter {
        Some(skin) => (skin.name.into_string(), skin.rgba8.into_vec(), skin.slim),
        None => {
            let side = STARTER_SKIN_SIDE as usize;
            ("THEA1200".to_owned(), vec![255; side * side * 4], false)
        }
    };
    ClientSkin {
        id,
        rgba8,
        width: STARTER_SKIN_SIDE,
        height: STARTER_SKIN_SIDE,
        arm_size: if slim { "slim" } else { "wide" }.to_owned(),
        cape: None,
        geometry: None,
    }
}
