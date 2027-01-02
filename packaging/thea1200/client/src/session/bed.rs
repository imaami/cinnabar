//! What a player who lies in bed sees, and getting up again.

use super::world_state::ActiveWorld;
use client_session::NetworkHandle;
use glam::Vec3;

impl ActiveWorld {
    /// Lies down and gets up when the server says so, and asks it to when the player wants to.
    pub fn follow_sleep(&mut self, net: &NetworkHandle<usize>) {
        let player = self.stream.authority().local_player_ui();
        let ui = &mut self.items.ui;
        ui.set_local_sleeping(player.is_sleeping());
        // What cannot be sent yet stays for the next frame.
        ui.flush_wake_request(Some(player.runtime_id()), |packet| {
            net.send_inventory_packet(packet).map_err(|_| ())
        });
    }

    /// The eye of a player who is asleep, and the pitch and yaw it looks along.
    pub fn view_from_bed(&self) -> Option<(Vec3, [f32; 2])> {
        let (bed, _) = self.stream.authority().local_sleeping_bed()?;
        let (eye, _) = client_world::sleeping_subject_position(bed);
        let ids = self.stream.network_id_mode();
        let block = self.block_at(bed);
        let turn = block.and_then(|block| self.physics_tables.bed_rotation_degrees(ids, block));
        let yaw = client_world::sleeping_view_yaw(turn.unwrap_or_default());
        Some((Vec3::from_array(eye), [0.0, yaw]))
    }
}
