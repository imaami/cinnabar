//! Where a released trident points.

/// Converts the first effective action facing to the protocol angles shared by input and launch.
pub(super) fn release_facing(
    aim: Option<bevy::prelude::Quat>,
    view: &client_presentation::local_player::LocalViewPose,
) -> gameplay::item_use::RiptideFacing {
    let (yaw, pitch, _) = aim
        .unwrap_or_else(|| view.rotation())
        .to_euler(bevy::prelude::EulerRot::YXZ);
    gameplay::item_use::RiptideFacing {
        rotation: [
            -pitch.to_degrees(),
            sim::wrap_degrees(180.0 - yaw.to_degrees()),
        ],
        assisted: aim.is_some(),
    }
}
