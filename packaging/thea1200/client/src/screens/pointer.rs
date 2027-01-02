//! Presses, scrolling and typing on the open screen.

use super::pad::PointerEdges;
use super::{Devices, Screens};
use crate::input::Stroke;
use client_ui::sound_requests;
use client_ui::ui_runtime::{
    UiRuntime,
    interaction::{dispatch_inventory_hotbar, dispatch_inventory_key},
    inventory_drag::{PointerAction, PointerFrame},
    presentation::inventory_pointer::InventoryScreen,
};
use inventory::inventory_ledger::{DropSource, InventoryTarget};
use json_ui::{Draggable, HitKind, ScrollMetrics};
use player_state::PlayerState;
use semantic_input::KeyboardKey;
use ui::UiPoint;
use ui_engine::frame::EngineFrame;
use ui_screens::container_actions::{InventoryCellHit, Widget};
use ui_screens::containers::presses::HeldStackPress;

/// The keys that swap the stack under the pointer with a hotbar slot, from the first slot on.
const HOTBAR_KEYS: [KeyboardKey; protocol::HOTBAR_SLOT_COUNT as usize] = [
    KeyboardKey::Digit1,
    KeyboardKey::Digit2,
    KeyboardKey::Digit3,
    KeyboardKey::Digit4,
    KeyboardKey::Digit5,
    KeyboardKey::Digit6,
    KeyboardKey::Digit7,
    KeyboardKey::Digit8,
    KeyboardKey::Digit9,
];

impl Screens {
    /// Applies what the devices did to the open inventory or container.
    pub(super) fn drive_container(
        &self,
        player: &mut PlayerState,
        ui: &mut UiRuntime,
        devices: &Devices<'_>,
    ) {
        let input = devices.input;
        let mut edges = self.drive_pad(player, ui, devices);
        edges.primary_pressed |= input.primary.pressed;
        edges.secondary_pressed |= input.secondary.pressed;
        // A mouse button let go late must not end the controller's own drag. One pressed again
        // within the frame holds on.
        if ui.screen_state().controller.position().is_none() {
            edges.primary_released |= input.primary.released && !input.primary.held;
            edges.secondary_released |= input.secondary.released && !input.secondary.held;
        }
        self.drive_pointer(player, ui, devices, edges);
    }

    /// Where the pointer stands in the window.
    pub fn pointer(&self, ui: &UiRuntime, window: [i32; 2], mouse: [f32; 2]) -> [f32; 2] {
        let window = window.map(|side| side.max(1).unsigned_abs());
        ui.screen_state()
            .controller
            .position()
            .and_then(|gui| self.presentation.inventory_window_point(gui, window, 1.0))
            .map_or(mouse, |point| [point.x(), point.y()])
    }

    fn drive_pointer(
        &self,
        player: &mut PlayerState,
        ui: &mut UiRuntime,
        devices: &Devices<'_>,
        edges: PointerEdges,
    ) {
        let presentation = &self.presentation;
        let input = devices.input;
        let shift = input.shift.down() || edges.quick_move;
        ui.observe_inventory_window(player);
        ui.observe_inventory_search_focus(player);
        let [x, y] = self.pointer(ui, devices.window, devices.mouse);
        let gui = UiPoint::new(x, y)
            .ok()
            .and_then(|point| presentation.inventory_gui_point(point, devices.window_size(), 1.0));
        ui.set_inventory_pointer_gui(gui);
        let hit = gui.and_then(|gui| presentation.engine_container_hit(gui));
        let frame = presentation.engine_container_frame();
        let state = ui.screen_state_mut();
        if gui.is_none() || frame.is_none() {
            state.container_scroll_drag = None;
        }
        if InventoryScreen::of_runtime(player, ui) == InventoryScreen::Book {
            ui.screen_state_mut().container_close_armed = false;
        }

        // The close button closes the screen on a release over the button it was pressed on.
        let on_close = hit == Some(InventoryCellHit::Widget(Widget::Close));
        if edges.primary_pressed {
            let state = ui.screen_state_mut();
            state.container_scroll_drag = None;
            state.container_close_armed = on_close;
            if let Some(sound) = gui.and_then(|gui| presentation.engine_container_press_sound(gui))
            {
                sound_requests::ui_control_sound(sound);
            }
        }
        if ui.screen_state().container_close_armed {
            if edges.primary_released {
                ui.screen_state_mut().container_close_armed = false;
                if on_close {
                    ui.close_inventory(player);
                }
            }
            return;
        }

        let notches = input.wheel as f32;
        ui.screen_state_mut().set_hover(hit);
        ui.scroll_bundle(player, (input.wheel != 0).then_some(notches));
        let state = ui.screen_state_mut();
        if edges.primary_pressed || edges.primary_released {
            let on_page = state.book.as_ref().is_some_and(|book| book.editable)
                && gui.is_some_and(|gui| presentation.inventory_text_hit(gui));
            let on_field = on_page
                || matches!(
                    hit,
                    Some(
                        InventoryCellHit::CreativeSearch
                            | InventoryCellHit::Widget(Widget::AnvilName | Widget::CartographyName)
                    )
                );
            if edges.primary_pressed {
                state.press_text_field(on_field, [x, y]);
            }
            state.move_text_field_press([x, y]);
            if edges.primary_released {
                state.release_text_field(on_field);
            }
        } else {
            state.move_text_field_press([x, y]);
        }

        let on_scrollbar = gui.zip(frame).is_some_and(|(gui, frame)| {
            scroll(
                ui,
                frame,
                gui,
                notches,
                edges.primary_pressed,
                edges.primary_released,
            )
        });
        self.type_keys(player, ui, devices, hit);
        if on_scrollbar {
            return;
        }

        let ledger = ui.inventory_ledger(player);
        let holding = ledger.cursor_stack().is_some();
        let hit_stack = match hit {
            Some(InventoryCellHit::Player(slot)) => ledger.displayed_stack(slot).cloned(),
            Some(InventoryCellHit::Storage(slot)) => ledger.storage_stack(slot).cloned(),
            Some(InventoryCellHit::Craft(slot)) => {
                ledger.target_stack(InventoryTarget::Craft(slot)).cloned()
            }
            _ => None,
        };
        let actions = ui.screen_state_mut().pointer.step(PointerFrame {
            primary_pressed: edges.primary_pressed,
            primary_released: edges.primary_released,
            secondary_pressed: edges.secondary_pressed,
            secondary_released: edges.secondary_released,
            shift,
            quick_move: edges.quick_move,
            holding,
            hit,
            hit_stack,
            now_millis: devices.now_millis,
        });
        // A Shift-click on a creative hotbar slot deletes its stack.
        let destroys =
            shift && gui.is_some_and(|gui| presentation.inventory_auto_place_destroys(gui));
        for action in actions {
            match action {
                PointerAction::QuickMove(hit) if destroys => {
                    let _ = ui.destroy_on_auto_place(player, hit);
                }
                action => ui.perform_pointer_action(player, action),
            }
        }
        if hit.is_some() {
            return;
        }
        // Beside the screen's panels a held stack is dropped: all of it on a primary press, one
        // item on a secondary one. The creative list's empty background deletes it.
        match gui.and_then(|gui| presentation.inventory_held_stack_press(gui)) {
            Some(HeldStackPress::Drop) if edges.primary_pressed || edges.secondary_pressed => {
                let amount = (!edges.primary_pressed).then_some(1);
                let _ = ui
                    .inventory_ledger_mut(player)
                    .begin_drop(DropSource::Cursor, amount);
            }
            Some(HeldStackPress::Destroy) if edges.primary_pressed && !edges.quick_move => {
                let _ = ui.destroy_held_on_item_grid(player);
            }
            _ => {}
        }
    }

    /// Edits the focused text field, or applies the keys to the stack under the pointer.
    fn type_keys(
        &self,
        player: &mut PlayerState,
        ui: &mut UiRuntime,
        devices: &Devices<'_>,
        hit: Option<InventoryCellHit>,
    ) {
        let searched = ui.screen_state().search.clone();
        let painted = self.presentation.container_edit_layout();
        for &stroke in &devices.input.strokes {
            let typing = ui.screen_state().text_focused();
            match stroke {
                Stroke::Text(character) => {
                    let text = &mut [0; 4];
                    ui.screen_state_mut().type_text(character.encode_utf8(text));
                }
                Stroke::Key {
                    key: KeyboardKey::KeyA,
                    control: true,
                    ..
                } if typing => {
                    ui.screen_state_mut().select_all_text();
                }
                Stroke::Key {
                    key,
                    shift,
                    control,
                } if typing => {
                    let state = ui.screen_state_mut();
                    if !state.edit_text_key(key, shift, control, painted) {
                        ui.book_key(player, key);
                    }
                }
                Stroke::Key { key, control, .. } => {
                    if let Some(slot) = HOTBAR_KEYS.iter().position(|digit| *digit == key) {
                        let _ = dispatch_inventory_hotbar(player, ui, hit, slot as u8);
                    } else {
                        let drop = key == KeyboardKey::KeyQ;
                        let _ = dispatch_inventory_key(player, ui, hit, key, control, None, drop);
                    }
                }
            }
        }
        if ui.screen_state().search != searched {
            player.inventory.ledger_mut().clear_last_crafted_output();
        }
    }
}

/// Scrolls the list under the pointer with the wheel, or by its bar. Whether a bar has the
/// pointer's presses.
fn scroll(
    ui: &mut UiRuntime,
    frame: &EngineFrame,
    gui: [f32; 2],
    notches: f32,
    pressed: bool,
    released: bool,
) -> bool {
    let point = gui.map(f64::from);
    let state = ui.screen_state_mut();
    if let Some((key, last)) = state.container_scroll_drag.take() {
        let view = frame
            .hits
            .iter()
            .find(|view| view.key == key && view.enabled);
        if let Some((view, metrics)) = view.zip(frame.report.scrolls.get(&key)) {
            let at = view.local(point)[usize::from(!metrics.horizontal)];
            let current = at_offset(metrics, state.container_scroll.get(&key));
            let offset = current.thumb_drag_target(at - last);
            state.container_scroll.insert(key.clone(), offset);
            state.container_scroll_drag = (!released).then_some((key, at));
        }
        return true;
    }
    if pressed && let Some(target) = json_ui::hit_test(&frame.hits, point) {
        let views = frame.hits.iter().rev();
        for view in views.filter(|view| view.kind == HitKind::ScrollView && view.enabled) {
            let Some(metrics) = frame.report.scrolls.get(&view.key) else {
                continue;
            };
            let on = |part: &Option<String>| part.as_deref() == Some(target.key.as_str());
            let (on_thumb, on_track) = (on(&metrics.thumb_key), on(&metrics.track_key));
            if metrics.bar_visible == Some(false) || !(on_thumb || on_track) {
                continue;
            }
            let track_presses =
                metrics.track_button.is_some() && target.pressed == metrics.track_button;
            if on_track && !track_presses {
                break;
            }
            state.pointer.reset();
            let along = if metrics.horizontal {
                Draggable::Horizontal
            } else {
                Draggable::Vertical
            };
            let local = view.local(point);
            if !on_thumb {
                let offset = metrics.offset_for_track(local);
                state.container_scroll.insert(view.key.clone(), offset);
            } else if (metrics.box_drag == along || metrics.box_drag == Draggable::Both)
                && !released
            {
                let at = local[usize::from(!metrics.horizontal)];
                state.container_scroll_drag = Some((view.key.clone(), at));
            }
            return true;
        }
    }
    if notches != 0.0
        && let Some(view) = json_ui::scroll_target(&frame.hits, &frame.report, point)
        && let Some(metrics) = frame.report.scrolls.get(&view.key)
    {
        let current = at_offset(metrics, state.container_scroll.get(&view.key));
        let offset = current.offset_for_wheel(notches.into());
        state.container_scroll.insert(view.key.clone(), offset);
    }
    false
}

/// A list's measurements once it has moved to `offset`.
fn at_offset(metrics: &ScrollMetrics, offset: Option<&f64>) -> ScrollMetrics {
    ScrollMetrics {
        offset: offset.copied().unwrap_or(metrics.offset),
        ..metrics.clone()
    }
}
