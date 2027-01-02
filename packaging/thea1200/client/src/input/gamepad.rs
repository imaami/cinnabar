//! What gamepads do: play, and step through menus and screens.
//!
//! A gamepad with two sticks has Bedrock's default controls. One with a direction pad or a single
//! stick walks and turns with it, and its action buttons and shoulder buttons do what the second
//! stick and the triggers would. While its Select button is held, the direction pad chooses and
//! drops items. Select let go without that opens the inventory.

use super::{InputFocus, InputHost, MenuEvent, pad};
use crate::sdl::PadModel;
use semantic_input::{ButtonEdges, ControllerFrame, DEFAULT_GAMEPAD_DEADZONE};
use std::collections::BTreeMap;

const LEFT_TRIGGER: usize = 4;
const RIGHT_TRIGGER: usize = 5;

/// The direction buttons, in the order of [`Gamepad::pushed`].
const DIRECTIONS: [u8; 4] = [pad::UP, pad::DOWN, pad::LEFT, pad::RIGHT];

/// How far a stick is pushed to take a step, and how far it is let go to end it.
const STEP_AT: f32 = 0.5;
const REST_AT: f32 = 0.35;
/// Seconds until a held direction steps again, and between its steps from then on.
const REPEAT_AFTER: f32 = 0.4;
const REPEAT_EVERY: f32 = 0.12;

/// The part of the full speed at which turning by buttons begins, and the seconds until all of it.
const TURN_FROM: f32 = 0.25;
const TURN_FULL_AFTER: f32 = 0.6;

/// What a button does in play until it is let go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Role {
    /// This button of a gamepad with two sticks.
    Button(u8),
    /// The trigger with this axis.
    Trigger(usize),
    LookUp,
    LookDown,
}

/// Single steps in a direction that is held.
#[derive(Default)]
struct Steps {
    /// The direction pushed, by its button.
    toward: Option<u8>,
    /// Seconds until the next step. None for a push that began where nothing steps.
    next: Option<f32>,
}

impl Steps {
    /// Follows the stick or direction pad. Returns the step a new push takes, if it `steps` here.
    fn follow(&mut self, [x, y]: [f32; 2], steps: bool) -> Option<u8> {
        let along = |direction: &u8| match *direction {
            pad::UP => y,
            pad::DOWN => -y,
            pad::LEFT => -x,
            _ => x,
        };
        let kept = self.toward.filter(|direction| along(direction) > REST_AT);
        let furthest = || {
            DIRECTIONS
                .into_iter()
                .filter(|direction| along(direction) > STEP_AT)
                .max_by(|one, other| along(one).total_cmp(&along(other)))
        };
        let toward = kept.or_else(furthest);
        if toward == self.toward {
            return None;
        }
        self.toward = toward;
        let step = toward.filter(|_| steps);
        self.next = step.map(|_| REPEAT_AFTER);
        step
    }

    /// The step a held push repeats after `seconds` more.
    fn hold(&mut self, seconds: f32) -> Option<u8> {
        let next = self.next.as_mut()?;
        *next -= seconds;
        if *next > 0.0 {
            return None;
        }
        *next = REPEAT_EVERY;
        self.toward
    }
}

/// Turning by buttons. It begins slowly, so that a tap aims finely.
#[derive(Default)]
struct Turn {
    toward: f32,
    held: f32,
}

impl Turn {
    /// How far the second stick would be pushed after `seconds` more toward this side.
    fn advance(&mut self, toward: f32, seconds: f32) -> f32 {
        if toward * self.toward <= 0.0 {
            self.held = 0.0;
        }
        self.toward = toward;
        let speed = TURN_FROM + (1.0 - TURN_FROM) * (self.held / TURN_FULL_AFTER).min(1.0);
        self.held += seconds;
        // The router takes its deadzone off again.
        toward * (DEFAULT_GAMEPAD_DEADZONE + (1.0 - DEFAULT_GAMEPAD_DEADZONE) * speed)
    }
}

/// One connected gamepad.
#[derive(Default)]
pub(super) struct Gamepad {
    model: PadModel,
    /// Left stick, right stick and triggers, up and right positive.
    axes: [f32; 8],
    /// Which of the [`DIRECTIONS`] are down.
    pushed: [bool; 4],
    steps: Steps,
    /// The buttons pressed in play that are still down.
    held: BTreeMap<u8, Role>,
    pressed: Vec<u8>,
    released: Vec<u8>,
    /// Whether the held Select button has chosen or dropped something.
    select: Option<bool>,
    turn: Turn,
    tilt: Turn,
    pub(super) activity: u64,
}

impl Gamepad {
    /// Where the direction pad or else the left stick is pushed.
    fn direction(&self) -> [f32; 2] {
        let [up, down, left, right] = self.pushed.map(f32::from);
        match [right - left, up - down] {
            [0.0, 0.0] => [self.axes[0], self.axes[1]],
            pushed => pushed,
        }
    }

    /// What its player pushes to step where `focus` is, and whether anything steps there.
    fn stepping(&self, focus: InputFocus) -> ([f32; 2], bool) {
        match focus {
            // The left stick of two moves a pointer there.
            InputFocus::Screen { .. } if self.model.looks => {
                let [up, down, left, right] = self.pushed.map(f32::from);
                ([right - left, up - down], true)
            }
            InputFocus::Screen { .. } | InputFocus::Menu => (self.direction(), true),
            InputFocus::Game => (self.direction(), self.select.is_some()),
        }
    }

    fn role(&self, button: u8) -> Role {
        if self.model.looks {
            return Role::Button(button);
        }
        match button {
            pad::B => Role::Button(pad::A),
            pad::X => Role::Button(pad::B),
            pad::Y => Role::LookUp,
            pad::A => Role::LookDown,
            pad::LEFT_SHOULDER => Role::Trigger(LEFT_TRIGGER),
            pad::RIGHT_SHOULDER => Role::Trigger(RIGHT_TRIGGER),
            _ => Role::Button(button),
        }
    }

    fn press(&mut self, button: u8) {
        let role = self.role(button);
        if self.held.insert(button, role).is_none()
            && let Role::Button(button) = role
        {
            self.pressed.push(button);
        }
    }

    fn release(&mut self, button: u8) {
        if let Some(Role::Button(button)) = self.held.remove(&button) {
            self.released.push(button);
        }
    }

    /// Presses a button and lets it go at once.
    fn tap(&mut self, button: u8) {
        self.pressed.push(button);
        self.released.push(button);
    }

    /// What it did since the last frame, `seconds` ago, as the router takes it.
    pub(super) fn frame(&mut self, device_id: u32, seconds: f32) -> ControllerFrame {
        let down = |role| f32::from(self.held.values().any(|held| *held == role));
        let mut axes = self.axes;
        axes[LEFT_TRIGGER] = axes[LEFT_TRIGGER].max(down(Role::Trigger(LEFT_TRIGGER)));
        axes[RIGHT_TRIGGER] = axes[RIGHT_TRIGGER].max(down(Role::Trigger(RIGHT_TRIGGER)));
        if !self.model.looks {
            let look = down(Role::LookUp) - down(Role::LookDown);
            let [side, ahead] = match self.select {
                Some(_) => [0.0; 2],
                None => self.direction(),
            };
            let turned = self.turn.advance(side, seconds);
            let tilted = self.tilt.advance(look, seconds);
            axes[..4].copy_from_slice(&[0.0, ahead, turned, tilted]);
        }
        let buttons = self.held.values().filter_map(|role| match role {
            Role::Button(button) => Some(*button),
            _ => None,
        });
        ControllerFrame {
            device_id,
            activity_sequence: self.activity,
            axes,
            buttons: buttons.collect(),
            button_edges: ButtonEdges {
                pressed: std::mem::take(&mut self.pressed),
                released: std::mem::take(&mut self.released),
            },
        }
    }
}

impl InputHost {
    /// The input of a window to which these gamepads are connected already.
    pub fn with_gamepads(gamepads: Vec<(i32, PadModel)>) -> Self {
        let mut host = Self::default();
        for (id, model) in gamepads {
            let gamepad = Gamepad {
                model,
                activity: host.km_activity,
                ..Gamepad::default()
            };
            host.gamepads.insert(id, gamepad);
        }
        host
    }

    /// The gamepad the player uses, unless the keyboard or the mouse was used after it.
    pub fn gamepad_in_use(&self) -> Option<PadModel> {
        let last = self.gamepads.values().max_by_key(|pad| pad.activity)?;
        (last.activity > self.km_activity).then_some(last.model)
    }

    /// The furthest pushed left and right sticks of the gamepads with two, up positive.
    pub fn sticks(&self) -> [[f32; 2]; 2] {
        let length = |stick: [f32; 2]| stick[0].hypot(stick[1]);
        [0, 2].map(|axis| {
            self.gamepads
                .values()
                .filter(|gamepad| gamepad.model.looks)
                .map(|gamepad| [gamepad.axes[axis], gamepad.axes[axis + 1]])
                .max_by(|a, b| length(*a).total_cmp(&length(*b)))
                .unwrap_or_default()
        })
    }

    /// Takes the steps of directions that stay pushed. Call it once a frame, after the events.
    pub fn repeat_steps(&mut self, seconds: f32) {
        let ids: Vec<i32> = self.gamepads.keys().copied().collect();
        for id in ids {
            let held = self.gamepads.get_mut(&id);
            let step = held.and_then(|gamepad| gamepad.steps.hold(seconds));
            // Items drop one at a time.
            let drops = self.focus == InputFocus::Game && step == Some(pad::DOWN);
            if let Some(direction) = step.filter(|_| !drops) {
                self.step(id, direction);
            }
        }
    }

    pub(super) fn connect_gamepad(&mut self, id: i32, model: PadModel) {
        let activity = self.next_activity();
        let gamepad = self.gamepads.entry(id).or_default();
        gamepad.model = model;
        if gamepad.activity == 0 {
            gamepad.activity = activity;
        }
    }

    /// Ends the steps of pushes that began in another focus.
    pub(super) fn rest_gamepads(&mut self) {
        for gamepad in self.gamepads.values_mut() {
            gamepad.steps.next = None;
            gamepad.select = None;
        }
    }

    pub(super) fn gamepad_axis(&mut self, id: i32, axis: u8, value: f32) {
        let Some((slot, sign)) = map_sdl_controller_axis(axis) else {
            return;
        };
        let activity = self.next_activity();
        let gamepad = self.gamepads.entry(id).or_default();
        gamepad.axes[slot] = (value * sign).clamp(-1.0, 1.0);
        gamepad.activity = activity;
        self.follow_direction(id);
    }

    /// Takes a button that went down or up. In a `live` session some open or close things.
    pub(super) fn gamepad_button(&mut self, id: i32, button: u8, pressed: bool, live: bool) {
        let Some(button) = map_sdl_controller_button(button) else {
            return;
        };
        let activity = self.next_activity();
        let gamepad = self.gamepads.entry(id).or_default();
        gamepad.activity = activity;
        let two_sticks = gamepad.model.looks;
        let direction = DIRECTIONS.iter().position(|known| *known == button);
        if let Some(direction) = direction {
            gamepad.pushed[direction] = pressed;
        }
        if !pressed {
            gamepad.release(button);
            if button == pad::BACK
                && let Some(used) = gamepad.select.take()
            {
                gamepad.steps.next = None;
                self.toggle_inventory_requested |= !used;
            }
        } else if self.focus == InputFocus::Game && (two_sticks || direction.is_none()) {
            gamepad.press(button);
        }
        match self.focus {
            InputFocus::Screen { .. } => {
                if pressed && matches!(button, pad::B | pad::START | pad::BACK) {
                    self.toggle_inventory_requested = true;
                }
                if direction.is_none() {
                    self.screen.pad.entry(button).or_default().set(pressed);
                }
            }
            _ if !pressed => {}
            InputFocus::Menu => {
                self.mouse_pointer_visible = false;
                match button {
                    pad::START if live => self.toggle_pause_requested = true,
                    pad::BACK if live => self.toggle_inventory_requested = true,
                    pad::A | pad::START => self.menu_events.push(MenuEvent::Confirm),
                    pad::B => self.menu_events.push(MenuEvent::Back),
                    _ => {}
                }
            }
            InputFocus::Game => {
                self.mouse_pointer_visible = false;
                match button {
                    _ if !live => {}
                    pad::START => self.toggle_pause_requested = true,
                    pad::BACK | pad::Y if two_sticks => self.toggle_inventory_requested = true,
                    pad::DOWN if two_sticks => self.drop_item_requested = Some(false),
                    pad::BACK => gamepad.select = Some(false),
                    _ => {}
                }
            }
        }
        self.follow_direction(id);
    }

    /// Steps with a direction that was pushed or let go.
    fn follow_direction(&mut self, id: i32) {
        let focus = self.focus;
        let Some(gamepad) = self.gamepads.get_mut(&id) else {
            return;
        };
        let (pushed, steps) = gamepad.stepping(focus);
        if let Some(direction) = gamepad.steps.follow(pushed, steps) {
            self.step(id, direction);
        }
    }

    fn step(&mut self, id: i32, direction: u8) {
        match self.focus {
            InputFocus::Menu => {
                self.mouse_pointer_visible = false;
                self.menu_events.push(match direction {
                    pad::UP => MenuEvent::Up,
                    pad::DOWN => MenuEvent::Down,
                    pad::LEFT => MenuEvent::Left,
                    _ => MenuEvent::Right,
                });
            }
            InputFocus::Screen { .. } => {
                self.screen.pad.entry(direction).or_default().pressed = true;
            }
            InputFocus::Game => {
                let gamepad = self.gamepads.entry(id).or_default();
                gamepad.select = Some(true);
                match direction {
                    pad::LEFT => gamepad.tap(pad::LEFT_SHOULDER),
                    pad::RIGHT => gamepad.tap(pad::RIGHT_SHOULDER),
                    pad::DOWN => self.drop_item_requested = Some(false),
                    _ => {}
                }
            }
        }
    }
}

/// Maps SDL2 GameController axes to Cinnabar's portable controller axes (`+Y` up/forward).
fn map_sdl_controller_axis(axis: u8) -> Option<(usize, f32)> {
    match axis {
        0 => Some((0, 1.0)),             // Left X
        1 => Some((1, -1.0)),            // Left Y (+forward)
        2 => Some((2, 1.0)),             // Right X
        3 => Some((3, -1.0)),            // Right Y (+up)
        4 => Some((LEFT_TRIGGER, 1.0)),  // Left trigger
        5 => Some((RIGHT_TRIGGER, 1.0)), // Right trigger
        _ => None,
    }
}

/// Maps SDL2 `SDL_GameControllerButton` enum values to Cinnabar's controller button indices.
fn map_sdl_controller_button(button: u8) -> Option<u8> {
    match button {
        0 => Some(pad::A),
        1 => Some(pad::B),
        2 => Some(pad::X),
        3 => Some(pad::Y),
        4 => Some(pad::BACK),
        6 => Some(pad::START),
        7 => Some(8), // Left stick
        8 => Some(9), // Right stick
        9 => Some(pad::LEFT_SHOULDER),
        10 => Some(pad::RIGHT_SHOULDER),
        11 => Some(pad::UP),
        12 => Some(pad::DOWN),
        13 => Some(pad::LEFT),
        14 => Some(pad::RIGHT),
        _ => None,
    }
}

#[cfg(test)]
#[path = "gamepad_tests.rs"]
mod tests;
