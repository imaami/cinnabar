//! The sign that the server asks the player to write on.

use super::items::PlayerItems;
use super::world_state::ActiveWorld;
use client_session::NetworkHandle;
use client_ui::ui_runtime::sign_editor::SignEdit;
use client_world::SignEditRequest;
use glam::Vec3;
use world::BlockEntityKey;

/// The bundled server ends the session over a sign that is further from the eye, or that a dead
/// player wrote on.
const SERVER_REACH: f32 = 8.0;

impl ActiveWorld {
    /// Opens a sign when the server asks for its text, and sends the text back when the player is
    /// done.
    pub fn follow_sign(&mut self, net: &NetworkHandle<usize>) {
        let eye = self.current_eye();
        let PlayerItems { player, ui, .. } = &mut self.items;
        ui.close_scenes_on_player_hurt(player, None);
        let editor = ui.sign_editor_mut();
        let distance = editor.active().map_or(0.0, |sign| {
            let middle = sign.position().map(|axis| axis as f32 + 0.5);
            eye.distance(Vec3::from_array(middle))
        });
        if distance > SERVER_REACH || self.respawn.awaiting_respawn() {
            editor.close();
        } else if distance > SERVER_REACH - 1.0 {
            editor.request_finish();
        }
        if editor.take_finish_request() {
            // A text that cannot be sent yet stays for the next frame.
            editor.finish(|packet| net.send_inventory_packet(packet).map_err(|_| ()));
        }
        if !self.items.screen_open()
            && let Some(request) = self.stream.take_pending_sign_edit()
        {
            let sign = self.sign(request);
            self.items.ui.sign_editor_mut().open(sign);
        }
    }

    /// The sign of `request` with its present text and looks.
    fn sign(&self, SignEditRequest { position, front }: SignEditRequest) -> SignEdit {
        let stream = &self.stream;
        let [x, y, z] = position;
        let key = BlockEntityKey::new(stream.current_dimension(), x, y, z);
        let store = stream.collision_store();
        let record = store.block_entity(key).and_then(|record| record.parse());
        let mut sign = SignEdit::new(position, front, record.unwrap_or_default());
        sign.resolve_block(|_| {
            let [x, y, z] = position.map(|axis| (axis & 15) as u8);
            let block = store.sub_chunk(key.sub_chunk())?.runtime_id(0, x, y, z)?;
            self.physics_tables
                .block_identifier(stream.network_id_mode(), block)
        });
        sign
    }
}
