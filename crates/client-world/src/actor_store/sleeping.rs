//! How a player lies asleep in a bed.

/// A sleeping player's offset from its feet to its native actor-state position (its eye).
pub const SLEEPING_PLAYER_NETWORK_OFFSET: f32 = 0.2;
/// Height of a bed's top above its block, where a sleeper lies.
const BED_TOP_HEIGHT: f32 = 0.5625;

/// The eye and feet a player sleeping in `bed` presents: lying on the bed top at the block's
/// centre, with the eye at the sleeping actor-state offset.
#[must_use]
pub fn sleeping_subject_position(bed: [i32; 3]) -> ([f32; 3], [f32; 3]) {
    let [x, y, z] = bed.map(|axis| axis as f32);
    let feet = [x + 0.5, y + BED_TOP_HEIGHT, z + 0.5];
    let eye = [feet[0], feet[1] + SLEEPING_PLAYER_NETWORK_OFFSET, feet[2]];
    (eye, feet)
}

/// The yaw in degrees a player sleeping with `sleep_rotation` degrees looks along, level: from
/// the pillow toward the foot of the bed, matching the sleeping animation's `270 - rotation` turn.
///
/// Provisional: the native first-person sleeping view is unmeasured.
#[must_use]
pub fn sleeping_view_yaw(sleep_rotation: f32) -> f32 {
    270.0 - sleep_rotation
}
