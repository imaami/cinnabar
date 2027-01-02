//! Names the controls of the device in use on the screen.

use crate::gles::ui::Ui2dRenderer;
use crate::sdl::PadModel;

const TEXT_SCALE: f32 = 1.6;
const LINE: f32 = 24.0;

/// What opens the inventory and the Game Menu.
pub fn hint(pad: Option<PadModel>) -> &'static str {
    match pad {
        None => "E: INVENTORY  ESC: MENU  F3: INFO",
        Some(pad) if pad.menu_and_home => "HOME: INVENTORY  MENU: GAME MENU",
        Some(pad) if pad.looks => "Y: INVENTORY  START: GAME MENU",
        Some(_) => "SELECT: INVENTORY  START: GAME MENU",
    }
}

/// The controls of a gamepad with one stick, which nobody knows from other games.
fn guide(pad: PadModel) -> Option<[String; 2]> {
    let (look, jump, sneak, select) = match pad {
        PadModel { looks: true, .. } => return None,
        PadModel {
            menu_and_home: true,
            ..
        } => ("Y / A", "B", "X", "HOME"),
        // The letters differ from maker to maker.
        _ => ("UPPER / LOWER BUTTON", "RIGHT", "LEFT", "SELECT"),
    };
    Some([
        format!(
            "DIRECTION PAD: WALK, TURN   {look}: LOOK UP / DOWN   {jump}: JUMP   {sneak}: SNEAK"
        ),
        format!(
            "R: BREAK   L: PLACE, USE   {select}: INVENTORY   \
             {select} + LEFT / RIGHT: CHOOSE ITEM   {select} + DOWN: DROP IT"
        ),
    ])
}

/// Draws what the buttons of an unusual gamepad do along the lower edge.
pub fn draw_guide(
    gl: &glow::Context,
    ui: &mut Ui2dRenderer,
    viewport: [i32; 2],
    pad: Option<PadModel>,
) {
    let Some(lines) = pad.and_then(guide) else {
        return;
    };
    let [w, h] = viewport.map(|side| side.max(1) as f32);
    let top = h - LINE * lines.len() as f32 - 12.0;
    ui.rect(gl, [0.0, top - 10.0, w, h], [0.02, 0.03, 0.05, 0.72]);
    for (line, row) in lines.iter().zip(0_u8..) {
        let y = top + LINE * f32::from(row);
        ui.text_centered(gl, line, w * 0.5, y, TEXT_SCALE, [0.92, 0.94, 0.98, 1.0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_are_called_what_is_printed_on_the_gamepad() {
        let own = PadModel {
            looks: false,
            menu_and_home: true,
        };
        assert_eq!(hint(Some(own)), "HOME: INVENTORY  MENU: GAME MENU");
        let [walking, hands] = guide(own).unwrap();
        assert!(walking.contains("B: JUMP") && walking.contains("Y / A: LOOK"));
        assert!(hands.contains("HOME + LEFT / RIGHT: CHOOSE ITEM"));

        let other = PadModel {
            menu_and_home: false,
            ..own
        };
        assert!(hint(Some(other)).starts_with("SELECT: INVENTORY"));
        assert!(guide(other).unwrap()[1].contains("SELECT + DOWN"));
        assert!(hint(None).starts_with("E: INVENTORY"));
        assert_eq!(guide(PadModel::default()), None);
    }
}
