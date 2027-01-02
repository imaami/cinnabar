//! The player's skin.

use crate::model::{Model, Picture};
use assets::starter_skins::{
    CLASSIC_SKIN_GEOMETRY, SLIM_SKIN_GEOMETRY, STARTER_SKIN_SIDE, decode_starter_skins,
};
use assets::{carriers, parse_skin_geometry};
use glam::Vec3;
use protocol::ClientSkin;
use render_model::{ActorRigVertex, EntityRigId, skin_geometry, textured_cube_vertices};
use std::path::Path;
use std::sync::Arc;

/// What the player looks like.
pub struct PlayerSkin {
    /// What other players get to see.
    pub shown: ClientSkin,
    /// The right arm of the player's model, hanging down.
    pub arm: Arc<Model>,
}

/// The first starter skin in `assets_dir`, else a plain stand-in.
pub fn load(assets_dir: Option<&Path>) -> PlayerSkin {
    let starter = assets_dir
        .and_then(|dir| std::fs::read(dir.join(carriers::STARTER_SKINS.output)).ok())
        .and_then(|bytes| {
            decode_starter_skins(&bytes)
                .inspect_err(|error| eprintln!("the player wears a stand-in skin: {error}"))
                .ok()
        });
    let geometry = starter.as_ref().map(|carrier| carrier.geometry.clone());
    let (id, rgba8, slim) = match starter.and_then(|carrier| carrier.skins.into_iter().next()) {
        Some(skin) => (skin.name.into_string(), skin.rgba8.into_vec(), skin.slim),
        None => {
            let side = STARTER_SKIN_SIDE as usize;
            ("THEA1200".to_owned(), vec![255; side * side * 4], false)
        }
    };
    let skin = Picture {
        width: STARTER_SKIN_SIDE,
        height: STARTER_SKIN_SIDE,
        rgba8: &rgba8,
    };
    let arm = geometry
        .and_then(|geometry| arm(&geometry, slim))
        .and_then(|arm| Model::of_shape(&arm, skin))
        .or_else(|| Model::of_shape(&plain_arm(), skin))
        .expect("a skin has pixels");
    PlayerSkin {
        arm: Arc::new(arm),
        shown: ClientSkin {
            id,
            rgba8,
            width: STARTER_SKIN_SIDE,
            height: STARTER_SKIN_SIDE,
            arm_size: if slim { "slim" } else { "wide" }.to_owned(),
            cape: None,
            geometry: None,
        },
    }
}

/// The right arm and its sleeve in the player's model that `geometry` describes.
fn arm(geometry: &str, slim: bool) -> Option<Vec<ActorRigVertex>> {
    let name = if slim {
        SLIM_SKIN_GEOMETRY
    } else {
        CLASSIC_SKIN_GEOMETRY
    };
    let choice = format!(r#"{{"geometry":{{"default":"{name}"}}}}"#);
    let skin = parse_skin_geometry(&choice, geometry).ok()??;
    let rig = skin_geometry(&skin, EntityRigId(0)).ok()?;
    let belongs = |vertex: &&ActorRigVertex| {
        let bone = skin.bones.get(vertex.bone_index as usize);
        bone.is_some_and(|bone| matches!(bone.name.as_ref(), "rightArm" | "rightSleeve"))
    };
    let faces: Vec<_> = rig.vertices.iter().filter(belongs).copied().collect();
    (!faces.is_empty()).then_some(faces)
}

/// An arm of the usual size in the first pixel of a skin.
fn plain_arm() -> Vec<ActorRigVertex> {
    let [middle, size] = [[6.0, 18.0, 0.0], [4.0, 12.0, 4.0]].map(|at| Vec3::from_array(at) / 16.0);
    let mut faces = textured_cube_vertices([[0.0; 4]; 6]);
    for vertex in &mut faces {
        vertex.position = (middle + Vec3::from_array(vertex.position) * size).to_array();
    }
    faces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::tests::local_assets;

    /// The smallest and largest coordinates of `arm`.
    fn extent(arm: &[ActorRigVertex]) -> [Vec3; 2] {
        let positions = || arm.iter().map(|vertex| Vec3::from_array(vertex.position));
        [
            positions().reduce(Vec3::min).unwrap(),
            positions().reduce(Vec3::max).unwrap(),
        ]
    }

    #[test]
    fn the_arm_comes_from_the_players_model() {
        let Some(dir) = local_assets() else { return };
        let bytes = std::fs::read(dir.join(carriers::STARTER_SKINS.output)).unwrap();
        let geometry = decode_starter_skins(&bytes).unwrap().geometry;
        let [low, high] = extent(&plain_arm());
        for (slim, width) in [(false, 4.0), (true, 3.0)] {
            let arm = arm(&geometry, slim).unwrap();
            let [arm_low, arm_high] = extent(&arm);
            // The sleeve is a quarter of a pixel wider on each side.
            let size = (arm_high - arm_low) * 16.0;
            assert!((size.x - width - 0.5).abs() < 1e-3, "{size}");
            let middle = (arm_low + arm_high - low - high).abs() * 8.0;
            assert!(middle.max_element() <= 0.5, "{middle}");
        }
    }
}
