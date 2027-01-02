//! Live Bedrock session orchestration, core process management, and camera math.

mod artwork;
mod block_entities;
pub mod client;
pub mod core_process;
pub mod interact;
mod interact_blocks;
mod interact_items;
pub mod item_facts;
pub mod items;
mod lighting;
pub mod local_server;
mod painter;
#[cfg(test)]
mod play_tests;
#[cfg(test)]
mod test_world;
mod tick_clock;
mod tick_input;
mod world_state;

use glam::{Mat4, Vec3};

/// Builds a right-handed OpenGL camera-relative view-projection matrix from Bedrock `[pitch, yaw]` degrees.
pub fn camera_view_proj(
    pitch_deg: f32,
    yaw_deg: f32,
    fov_y_rad: f32,
    aspect: f32,
    far: f32,
) -> Mat4 {
    let dir = sim::view_direction(pitch_deg, yaw_deg);
    let forward = Vec3::new(dir.x as f32, dir.y as f32, dir.z as f32).normalize_or_zero();
    let target = if forward.length_squared() > 1e-6 {
        forward
    } else {
        Vec3::Z
    };
    let proj = glam::camera::rh::proj::opengl::perspective(fov_y_rad, aspect.max(0.1), 0.1, far);
    let view = glam::camera::rh::view::look_at_mat4(Vec3::ZERO, target, Vec3::Y);
    proj * view
}

/// Applies look deltas in degrees, clamping pitch to Bedrock's vertical bounds.
pub fn apply_look_delta(rotation: &mut [f32; 2], [delta_yaw, delta_pitch]: [f32; 2]) {
    rotation[0] = (rotation[0] + delta_pitch).clamp(-89.9, 89.9);
    rotation[1] = (rotation[1] + delta_yaw).rem_euclid(360.0);
}
