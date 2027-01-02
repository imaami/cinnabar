//! Live Bedrock session orchestration, core process management, and camera math.

mod artwork;
mod backdrop;
mod bed;
mod block_entities;
pub mod client;
pub mod core_process;
pub mod death;
mod frame_log;
mod hand;
mod happenings;
mod hearing;
pub mod interact;
mod interact_blocks;
mod interact_items;
pub mod item_facts;
pub mod items;
mod lighting;
pub mod local_server;
mod objects;
pub mod out_of_memory;
mod painter;
mod particles;
#[cfg(test)]
mod play_tests;
mod reach;
mod sight;
mod sign;
#[cfg(test)]
pub mod test_world;
mod tick_clock;
mod tick_input;
mod weather;
mod world_state;

use glam::{Mat3, Mat4, Vec3};

/// Turns the axes of the world into those of a camera that looks along Bedrock's `[pitch, yaw]`
/// in degrees: to the right, up and back.
pub fn camera_from_world([pitch, yaw]: [f32; 2]) -> Mat3 {
    let dir = sim::view_direction(pitch, yaw);
    let forward = Vec3::new(dir.x as f32, dir.y as f32, dir.z as f32).normalize_or(Vec3::Z);
    Mat3::from_mat4(glam::camera::rh::view::look_at_mat4(
        Vec3::ZERO,
        forward,
        Vec3::Y,
    ))
}

/// The angle that the player sees from top to bottom.
const FIELD_OF_VIEW_DEGREES: f32 = 70.0;

/// Builds a right-handed OpenGL camera-relative view-projection matrix from Bedrock `[pitch, yaw]` degrees.
pub fn camera_view_proj(rotation: [f32; 2], fov_y_rad: f32, aspect: f32, far: f32) -> Mat4 {
    let proj = glam::camera::rh::proj::opengl::perspective(fov_y_rad, aspect.max(0.1), 0.1, far);
    proj * Mat4::from_mat3(camera_from_world(rotation))
}

/// Applies look deltas in degrees, clamping pitch to Bedrock's vertical bounds.
pub fn apply_look_delta(rotation: &mut [f32; 2], [delta_yaw, delta_pitch]: [f32; 2]) {
    rotation[0] = (rotation[0] + delta_pitch).clamp(-89.9, 89.9);
    rotation[1] = (rotation[1] + delta_yaw).rem_euclid(360.0);
}
