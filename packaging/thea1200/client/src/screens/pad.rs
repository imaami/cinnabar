//! A controller over the open screen, which it drives as a pointer.

use super::{Devices, Screens};
use crate::input::{ButtonState, ScreenInput, pad};
use client_ui::ui_runtime::{
    UiRuntime,
    inventory_drag::PointerAction,
    presentation::{UiPresentationRuntime, inventory_pointer::InventoryScreen},
};
use json_ui::FocusDirection;
use player_state::PlayerState;
use semantic_input::{DEFAULT_GAMEPAD_DEADZONE, InputMode, radial_deadzone};
use ui_screens::container_actions::{InventoryCellHit, inventory_tab};

/// What a device does at the pointer this frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct PointerEdges {
    pub primary_pressed: bool,
    pub primary_released: bool,
    pub secondary_pressed: bool,
    pub secondary_released: bool,
    /// The primary press moves its stack to the other section, as a Shift-click does.
    pub quick_move: bool,
}

/// What the controllers ask of the screen.
#[derive(Clone, Copy, Default)]
struct PadInput {
    /// The left stick past its deadzone, up positive.
    steer: [f32; 2],
    /// The right stick's height past its deadzone, up positive.
    scroll: f32,
    step: Option<FocusDirection>,
    take_all: ButtonState,
    take_half: ButtonState,
    quick_move: bool,
    /// Steps to the previous (`false`) or next (`true`) tab.
    tab: Option<bool>,
}

impl PadInput {
    fn read(input: &ScreenInput, sticks: [[f32; 2]; 2]) -> Self {
        let [left, right] = sticks.map(|stick| radial_deadzone(stick, DEFAULT_GAMEPAD_DEADZONE));
        let pressed = |button| input.pad(button).pressed;
        Self {
            steer: left,
            scroll: right[1],
            step: [
                (pad::UP, FocusDirection::Up),
                (pad::DOWN, FocusDirection::Down),
                (pad::LEFT, FocusDirection::Left),
                (pad::RIGHT, FocusDirection::Right),
            ]
            .into_iter()
            .find_map(|(button, direction)| pressed(button).then_some(direction)),
            take_all: input.pad(pad::A),
            take_half: input.pad(pad::X),
            quick_move: pressed(pad::Y),
            tab: [(pad::LEFT_SHOULDER, false), (pad::RIGHT_SHOULDER, true)]
                .into_iter()
                .find_map(|(button, forward)| pressed(button).then_some(forward)),
        }
    }

    /// Whether the player aims or acts at the pointer, which takes it from the mouse.
    fn points(&self) -> bool {
        self.steer != [0.0; 2]
            || self.scroll != 0.0
            || self.step.is_some()
            || self.take_all.pressed
            || self.take_half.pressed
            || self.quick_move
    }

    /// Whether a button that begins drags is down, or was let go this frame.
    fn holds(&self) -> bool {
        [self.take_all, self.take_half]
            .iter()
            .any(|button| button.held || button.released)
    }

    /// Only what ends an earlier press, for a frame whose new input belongs elsewhere.
    fn releases(self) -> Self {
        let release = |button: ButtonState| ButtonState {
            released: button.released,
            ..ButtonState::default()
        };
        Self {
            take_all: release(self.take_all),
            take_half: release(self.take_half),
            ..Self::default()
        }
    }
}

impl Screens {
    /// Moves the pointer, scrolls lists and steps tabs with the controllers. Returns what they
    /// press where the pointer now stands.
    pub(super) fn drive_pad(
        &self,
        player: &mut PlayerState,
        ui: &mut UiRuntime,
        devices: &Devices<'_>,
    ) -> PointerEdges {
        let presentation = &self.presentation;
        let Some(screen) = presentation.inventory_gui_size(devices.window_size(), 1.0) else {
            return PointerEdges::default();
        };
        let mut input = PadInput::read(devices.input, devices.sticks);
        let start = ui
            .inventory_pointer_gui()
            .unwrap_or(screen.map(|side| side / 2.0));
        let opened_by_pad = ui.input_mode() == InputMode::GamePad;
        let frame = presentation.engine_container_frame();
        let state = ui.screen_state_mut();
        let pad_had_screen = state.controller.position().is_some();
        let first_frame = state.controller.observe_mouse(Some(devices.mouse));
        let resting = input.steer == [0.0; 2] && input.scroll == 0.0;
        if !state.controller.sticks_available(resting) {
            input.steer = [0.0; 2];
            input.scroll = 0.0;
        }
        let clicked = devices.input.primary.pressed || devices.input.secondary.pressed;
        if clicked {
            state.controller.yield_to_mouse();
            input = input.releases();
        }
        // The mouse does not carry on what a held button began elsewhere.
        if pad_had_screen && state.controller.position().is_none() {
            state.end_gestures();
        }
        if input.points() || (first_frame && opened_by_pad && !clicked) {
            state.controller.take(start);
        }
        // Nor does the controller carry on what the mouse, or a pad since unplugged, began.
        if state.controller.position().is_some()
            && !(pad_had_screen && input.holds())
            && state.holds_gesture()
        {
            state.end_gestures();
        }
        let steered = state
            .controller
            .steer(frame, screen, input.steer, devices.seconds);
        let stepped = frame
            .zip(input.step)
            .and_then(|(frame, direction)| state.controller.step(frame, direction));
        // The pointer now stands where the scrolled list will be, not on what is still drawn.
        if steered.is_some() || stepped.is_some() {
            input = PadInput {
                tab: input.tab,
                ..input.releases()
            };
        }
        state
            .container_scroll
            .extend(steered.into_iter().chain(stepped));
        let scrolled = frame.and_then(|frame| {
            let offsets = &state.container_scroll;
            state
                .controller
                .scroll(frame, offsets, input.scroll, devices.seconds)
        });
        state.container_scroll.extend(scrolled);
        let at = state.controller.position();
        if at.is_none() {
            // The mouse has the screen; a button let go late must not end the mouse's own drag.
            input = PadInput {
                tab: input.tab,
                ..PadInput::default()
            };
        }
        // The drawn cells are still the last tab's, so a press beside the shoulder is dropped.
        if let Some(forward) = input.tab
            && step_tab(player, ui, presentation, forward)
        {
            input = input.releases();
        }

        let book = InventoryScreen::of_runtime(player, ui) == InventoryScreen::Book;
        let hit = at.and_then(|gui| presentation.engine_container_hit(gui));
        // X and Y act on stacks only, so they never press a button or tab under the pointer.
        let on_control = book || hit.is_some_and(|hit| !hit.is_item_cell());
        // Y over a cell would delete a held stack on the creative list, or move the cell's own.
        let holding = ui.inventory_ledger(player).cursor_stack().is_some();
        let quick_move =
            input.quick_move && !on_control && !(hit.is_some() && holding) && !input.take_all.held;
        PointerEdges {
            primary_pressed: input.take_all.pressed || quick_move,
            primary_released: input.take_all.released || quick_move,
            secondary_pressed: input.take_half.pressed && !on_control,
            secondary_released: input.take_half.released,
            quick_move,
        }
    }
}

/// Opens the item tab beside the open one, wrapping past either end. Whether there was one.
fn step_tab(
    player: &mut PlayerState,
    ui: &mut UiRuntime,
    presentation: &UiPresentationRuntime,
    forward: bool,
) -> bool {
    let open = ui.creative_tab(player);
    let Some(tab) = tab_beside(presentation.engine_container_tabs(), open, forward) else {
        return false;
    };
    let click = PointerAction::Click(InventoryCellHit::CreativeTab(tab));
    ui.perform_pointer_action(player, click);
    true
}

/// The tab before or after `open` among the `shown` ones, in the order the screen lays them out.
fn tab_beside(shown: impl Iterator<Item = u8>, open: u8, forward: bool) -> Option<u8> {
    let mut tabs: Vec<u8> = shown.filter(|tab| *tab != open).collect();
    if tabs.is_empty() {
        return None;
    }
    tabs.push(open);
    tabs.sort_unstable_by_key(|tab| inventory_tab(*tab).map(|tab| tab.index()));
    tabs.dedup();
    let at = tabs.iter().position(|tab| *tab == open)?;
    let step = if forward { 1 } else { tabs.len() - 1 };
    Some(tabs[(at + step) % tabs.len()])
}
