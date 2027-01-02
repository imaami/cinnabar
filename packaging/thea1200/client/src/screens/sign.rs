//! Writing on the open sign.

use super::{Devices, Screens};
use crate::input::Stroke;
use block_entity_presentation::sign_text::line_width_design_pixels;
use client_ui::ui_runtime::UiRuntime;
use semantic_input::KeyboardKey;
use ui::UiPoint;

/// The bundled server ends the session over a longer text.
const MAX_TEXT_BYTES: usize = 256;

impl Screens {
    /// Applies what the devices did to the open sign, as it was last drawn.
    pub fn write_sign(&mut self, ui: &mut UiRuntime, devices: &Devices<'_>) {
        let editor = ui.sign_editor_mut();
        let Some(edit) = editor.active_mut() else {
            return;
        };
        let board = edit.look().wrap_pixels() as f32;
        let (font, layouts) = (&self.font, &mut self.sign_lines);
        let mut fits = |line: &str| {
            line_width_design_pixels(line, font, layouts).is_some_and(|width| width <= board)
        };
        let mut done = false;
        for &stroke in &devices.input.strokes {
            match stroke {
                Stroke::Text(letter) => {
                    if edit.text().len() + letter.len_utf8() <= MAX_TEXT_BYTES {
                        edit.insert(letter, &mut fits);
                    }
                }
                Stroke::Key { key, .. } => match key {
                    KeyboardKey::Enter | KeyboardKey::NumpadEnter => done |= edit.newline(),
                    KeyboardKey::Backspace => edit.backspace(&mut fits),
                    KeyboardKey::Delete => edit.delete(&mut fits),
                    KeyboardKey::ArrowLeft => edit.left(),
                    KeyboardKey::ArrowRight => edit.right(),
                    KeyboardKey::ArrowUp => edit.up(),
                    KeyboardKey::ArrowDown => edit.down(),
                    KeyboardKey::Home => edit.home(),
                    KeyboardKey::End => edit.end(),
                    _ => {}
                },
            }
        }
        let [x, y] = devices.mouse;
        let beside =
            UiPoint::new(x, y).is_ok_and(|point| self.presentation.sign_editor_exit_hit(point));
        if done || (devices.input.primary.pressed && beside) {
            editor.request_finish();
        }
    }
}
