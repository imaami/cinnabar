//! The screen over a sleeping player.

use super::{Devices, Screens};
use client_ui::sound_requests;
use client_ui::ui_runtime::UiRuntime;
use oreui::BedHit;
use ui::UiPoint;

impl Screens {
    /// Lets the mouse press the button that leaves the bed.
    pub(super) fn lie_in_bed(&mut self, ui: &mut UiRuntime, devices: &Devices<'_>) {
        let [x, y] = devices.mouse;
        let pointer = UiPoint::new(x, y).ok();
        self.presentation.set_bed_pointer(pointer);
        let on = pointer.and_then(|at| self.presentation.hit_test_bed(at));
        if devices.input.primary.pressed && on == Some(BedHit::LeaveBed) {
            sound_requests::ui_click();
            ui.request_wake();
        }
    }

    /// Whether sleep darkens the picture, as it still does for a moment after waking.
    pub fn darkened_by_sleep(&self, now_millis: u64) -> bool {
        self.presentation.hud_frame().sleep.strength(now_millis) > 0.0
    }
}
