//! Translates SDL2 keyboard, mouse and controller events into Cinnabar's `semantic-input` router.

use crate::sdl::SdlEvent;
use semantic_input::{
    Action, ActionSnapshot, ButtonEdges, ControllerFrame, DeviceFrame, InputContext, InputMode,
    KEYBOARD_USAGES, KeyboardKey, KeyboardMouseFrame, ModifierChord, SemanticInputRouter,
};
use std::collections::{BTreeMap, BTreeSet};

const USB_HID_MIN: u16 = 0x04;
const USB_HID_MAX: u16 = 0xe7;
const SCANCODE_E: u16 = 0x08;
const SCANCODE_Q: u16 = 0x14;
const SCANCODE_ENTER: u16 = 0x28;
const SCANCODE_ESCAPE: u16 = 0x29;
const SCANCODE_F3: u16 = 0x3c;
const SCANCODE_RIGHT: u16 = 0x4f;
const SCANCODE_LEFT: u16 = 0x50;
const SCANCODE_DOWN: u16 = 0x51;
const SCANCODE_UP: u16 = 0x52;
const SCANCODE_LCTRL: u16 = 0xe0;
const SCANCODE_LSHIFT: u16 = 0xe1;
const SCANCODE_LALT: u16 = 0xe2;
const SCANCODE_LGUI: u16 = 0xe3;
const SCANCODE_RCTRL: u16 = 0xe4;
const SCANCODE_RSHIFT: u16 = 0xe5;
const SCANCODE_RALT: u16 = 0xe6;
const SCANCODE_RGUI: u16 = 0xe7;

/// Discrete UI navigation events generated from keyboard, mouse, and game controller input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuEvent {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Click([f32; 2]),
}

/// What the keyboard, mouse and controllers drive.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum InputFocus {
    #[default]
    Game,
    /// A menu of this client, which reads [`InputHost::menu_events`].
    Menu,
    /// An inventory or container screen, which reads [`InputHost::screen`]. While `typing`, a
    /// text field of it has the keyboard.
    Screen { typing: bool },
}

/// One button over this frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ButtonState {
    pub pressed: bool,
    pub released: bool,
    pub held: bool,
}

impl ButtonState {
    /// Whether the button was down at any time in this frame.
    pub fn down(self) -> bool {
        self.held || self.pressed
    }

    fn set(&mut self, down: bool) {
        self.pressed |= down;
        self.released |= !down && self.held;
        self.held = down;
    }

    /// Keeps whether the button is down and forgets how it got there.
    fn next_frame(&mut self) {
        *self = Self {
            held: self.held,
            ..Self::default()
        };
    }
}

/// One press of the keyboard over a screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stroke {
    /// A key, and whether Shift and Control were down with it.
    Key {
        key: KeyboardKey,
        shift: bool,
        control: bool,
    },
    /// A character for the focused text field.
    Text(char),
}

/// What the devices did over an open inventory or container screen this frame.
#[derive(Clone, Debug, Default)]
pub struct ScreenInput {
    pub primary: ButtonState,
    pub secondary: ButtonState,
    /// Wheel notches, positive away from the player.
    pub wheel: i32,
    /// Keys pressed, also repeated ones while typing, and the text they type, in order.
    pub strokes: Vec<Stroke>,
    /// Every controller's buttons by their number in [`pad`].
    pub pad: BTreeMap<u8, ButtonState>,
    pub shift: ButtonState,
    control: bool,
}

impl ScreenInput {
    fn next_frame(&mut self) {
        self.primary.next_frame();
        self.secondary.next_frame();
        self.pad.values_mut().for_each(ButtonState::next_frame);
        self.shift.next_frame();
        self.wheel = 0;
        self.strokes.clear();
    }

    pub fn pad(&self, button: u8) -> ButtonState {
        self.pad.get(&button).copied().unwrap_or_default()
    }

    /// Whether a button went down or up, the wheel turned or something was typed.
    pub fn acted(&self) -> bool {
        let moved = |button: &ButtonState| button.pressed || button.released;
        [self.primary, self.secondary, self.shift].iter().any(moved)
            || self.pad.values().any(moved)
            || self.wheel != 0
            || !self.strokes.is_empty()
    }
}

/// Controller buttons, as [`map_sdl_controller_button`] numbers them.
pub mod pad {
    pub const A: u8 = 0;
    pub const B: u8 = 1;
    pub const X: u8 = 2;
    pub const Y: u8 = 3;
    pub const LEFT_SHOULDER: u8 = 4;
    pub const RIGHT_SHOULDER: u8 = 5;
    pub const BACK: u8 = 6;
    pub const START: u8 = 7;
    pub const UP: u8 = 11;
    pub const DOWN: u8 = 12;
    pub const LEFT: u8 = 13;
    pub const RIGHT: u8 = 14;
}

/// Mouse look sensitivity in degrees per mouse pixel at default settings.
const MOUSE_DEGREES_PER_PIXEL: f32 = 0.15;
/// Controller right-stick look speed in degrees per second at full deflection.
const GAMEPAD_LOOK_DEGREES_PER_SECOND: f32 = 160.0;

#[derive(Default)]
struct ControllerState {
    axes: [f32; 8],
    buttons: BTreeSet<u8>,
    pressed: Vec<u8>,
    released: Vec<u8>,
    activity: u64,
}

/// Bridges SDL2 raw device state into Cinnabar's device-independent `SemanticInputRouter`.
pub struct InputHost {
    router: SemanticInputRouter,
    keys: BTreeSet<u16>,
    key_pressed: Vec<u16>,
    key_released: Vec<u16>,
    mouse_buttons: BTreeSet<u8>,
    mouse_pressed: Vec<u8>,
    mouse_released: Vec<u8>,
    mouse_motion: [f32; 2],
    pub mouse_pos: [f32; 2],
    pub mouse_pointer_visible: bool,
    pub scroll_steps: i32,
    pub toggle_pause_requested: bool,
    /// Opens the inventory, or closes the open screen.
    pub toggle_inventory_requested: bool,
    pub drop_item_requested: Option<bool>,
    pub toggle_debug_requested: bool,
    pub menu_events: Vec<MenuEvent>,
    pub screen: ScreenInput,
    /// Whether SDL has turned a key press into text.
    receives_text: bool,
    km_activity: u64,
    activity_counter: u64,
    controllers: BTreeMap<i32, ControllerState>,
    disconnected: Vec<u32>,
    focus_lost: bool,
    pub quit_requested: bool,
    pub toggle_capture_requested: bool,
}

impl Default for InputHost {
    fn default() -> Self {
        let mut router = SemanticInputRouter::default();
        router.set_context(InputContext::Gameplay);
        Self {
            router,
            keys: BTreeSet::new(),
            key_pressed: Vec::new(),
            key_released: Vec::new(),
            mouse_buttons: BTreeSet::new(),
            mouse_pressed: Vec::new(),
            mouse_released: Vec::new(),
            mouse_motion: [0.0; 2],
            mouse_pos: [640.0, 360.0],
            mouse_pointer_visible: false,
            scroll_steps: 0,
            toggle_pause_requested: false,
            toggle_inventory_requested: false,
            drop_item_requested: None,
            toggle_debug_requested: false,
            menu_events: Vec::new(),
            screen: ScreenInput::default(),
            receives_text: false,
            // Start keyboard/mouse at stamp 1 so frame 1 always exceeds router watermark 0,
            // while any subsequent controller event receives stamp >= 2 and wins mode selection.
            km_activity: 1,
            activity_counter: 1,
            controllers: BTreeMap::new(),
            disconnected: Vec::new(),
            focus_lost: false,
            quit_requested: false,
            toggle_capture_requested: false,
        }
    }
}

impl InputHost {
    /// Applies raw SDL2 events accumulated since the previous frame (offline demo behavior).
    pub fn ingest(&mut self, events: &[SdlEvent], mouse_captured: bool) {
        self.ingest_focused(events, mouse_captured, InputFocus::Game, false);
    }

    /// Applies raw SDL2 events for a live session to what has the `focus`.
    pub fn ingest_live(&mut self, events: &[SdlEvent], mouse_captured: bool, focus: InputFocus) {
        self.ingest_focused(events, mouse_captured, focus, true);
    }

    /// Applies raw SDL2 events for a full-screen launcher menu (Title Screen / World Picker).
    pub fn ingest_launcher(&mut self, events: &[SdlEvent]) {
        self.ingest_focused(events, false, InputFocus::Menu, false);
    }

    fn ingest_focused(
        &mut self,
        events: &[SdlEvent],
        mouse_captured: bool,
        focus: InputFocus,
        live_menus: bool,
    ) {
        let menu_open = focus == InputFocus::Menu;
        let playing = focus == InputFocus::Game;
        if matches!(focus, InputFocus::Screen { .. }) {
            self.screen.next_frame();
        } else {
            self.screen = ScreenInput {
                shift: self.screen.shift,
                control: self.screen.control,
                ..ScreenInput::default()
            };
        }
        self.toggle_capture_requested = false;
        self.toggle_pause_requested = false;
        self.toggle_inventory_requested = false;
        self.drop_item_requested = None;
        self.toggle_debug_requested = false;
        self.scroll_steps = 0;
        self.menu_events.clear();
        self.receives_text |= events
            .iter()
            .any(|event| matches!(event, SdlEvent::Text(_)));
        for &event in events {
            match event {
                SdlEvent::Quit => self.quit_requested = true,
                SdlEvent::FocusLost => {
                    self.focus_lost = true;
                    self.keys.clear();
                    self.mouse_buttons.clear();
                    self.screen = ScreenInput::default();
                }
                SdlEvent::Key {
                    scancode,
                    pressed,
                    repeat,
                } => {
                    match scancode {
                        SCANCODE_LSHIFT | SCANCODE_RSHIFT => self.screen.shift.set(pressed),
                        SCANCODE_LCTRL | SCANCODE_RCTRL => self.screen.control = pressed,
                        _ => {}
                    }
                    if let InputFocus::Screen { typing } = focus {
                        self.screen_key(scancode, pressed, repeat, typing);
                        // The game still learns which of its keys were let go.
                    } else if pressed && !repeat {
                        if scancode == SCANCODE_ESCAPE {
                            if live_menus {
                                self.toggle_pause_requested = true;
                            } else if menu_open {
                                self.menu_events.push(MenuEvent::Back);
                            } else if mouse_captured {
                                self.toggle_capture_requested = true;
                            } else {
                                self.quit_requested = true;
                            }
                        } else if live_menus && scancode == SCANCODE_E {
                            self.toggle_inventory_requested = true;
                        } else if live_menus && playing && scancode == SCANCODE_Q {
                            let ctrl = self.keys.contains(&SCANCODE_LCTRL)
                                || self.keys.contains(&SCANCODE_RCTRL);
                            self.drop_item_requested = Some(ctrl);
                        } else if scancode == SCANCODE_F3 {
                            self.toggle_debug_requested = true;
                        }
                    }
                    if menu_open && pressed {
                        match scancode {
                            SCANCODE_UP | 0x1a => self.menu_events.push(MenuEvent::Up),
                            SCANCODE_DOWN | 0x16 => self.menu_events.push(MenuEvent::Down),
                            SCANCODE_LEFT | 0x04 => self.menu_events.push(MenuEvent::Left),
                            SCANCODE_RIGHT | 0x07 => self.menu_events.push(MenuEvent::Right),
                            SCANCODE_ENTER | 0x2c if !repeat => {
                                self.menu_events.push(MenuEvent::Confirm)
                            }
                            _ => {}
                        }
                        if !(USB_HID_MIN..=USB_HID_MAX).contains(&scancode) {
                            continue;
                        }
                    }
                    if !(USB_HID_MIN..=USB_HID_MAX).contains(&scancode) {
                        continue;
                    }
                    self.km_activity = self.next_activity();
                    if pressed {
                        if playing && self.keys.insert(scancode) {
                            self.key_pressed.push(scancode);
                        }
                    } else if self.keys.remove(&scancode) {
                        self.key_released.push(scancode);
                    }
                }
                SdlEvent::Text(text) => {
                    if focus == (InputFocus::Screen { typing: true }) {
                        let typed = text.as_str().chars().map(Stroke::Text);
                        self.screen.strokes.extend(typed);
                    }
                }
                SdlEvent::MouseMotion { x, y, dx, dy } => {
                    // Centring the pointer reports the place it was sent to.
                    let moved = self.mouse_pos != [x, y];
                    self.mouse_pos = [x, y];
                    if !playing && moved {
                        self.mouse_pointer_visible = true;
                        self.km_activity = self.next_activity();
                    }
                    if mouse_captured && playing {
                        self.km_activity = self.next_activity();
                        self.mouse_motion[0] += dx;
                        self.mouse_motion[1] += dy;
                    }
                }
                SdlEvent::MouseButton {
                    button,
                    pressed,
                    x,
                    y,
                } => {
                    self.mouse_pos = [x, y];
                    if !playing {
                        self.mouse_pointer_visible = true;
                        self.km_activity = self.next_activity();
                    }
                    if menu_open {
                        if pressed && button == 1 {
                            self.menu_events.push(MenuEvent::Click([x, y]));
                        }
                        continue;
                    }
                    if let InputFocus::Screen { .. } = focus {
                        match button {
                            1 => self.screen.primary.set(pressed),
                            3 => self.screen.secondary.set(pressed),
                            _ => {}
                        }
                        // The game still learns which of its buttons were let go.
                        if pressed {
                            continue;
                        }
                    }
                    if !mouse_captured && pressed {
                        self.toggle_capture_requested = true;
                        continue;
                    }
                    if let Some(mapped) = map_sdl_mouse_button(button) {
                        self.km_activity = self.next_activity();
                        if pressed {
                            if self.mouse_buttons.insert(mapped) {
                                self.mouse_pressed.push(mapped);
                            }
                        } else if self.mouse_buttons.remove(&mapped) {
                            self.mouse_released.push(mapped);
                        }
                    }
                }
                SdlEvent::MouseWheel { dy } => {
                    if playing {
                        self.scroll_steps = self.scroll_steps.saturating_add(dy);
                    } else if !menu_open {
                        self.screen.wheel = self.screen.wheel.saturating_add(dy);
                    } else if dy > 0 {
                        self.menu_events.push(MenuEvent::Up);
                    } else if dy < 0 {
                        self.menu_events.push(MenuEvent::Down);
                    }
                }
                SdlEvent::ControllerAdded { instance_id } => {
                    let activity = self.next_activity();
                    let state = self.controllers.entry(instance_id).or_default();
                    if state.activity == 0 {
                        state.activity = activity;
                    }
                }
                SdlEvent::ControllerRemoved { instance_id } => {
                    self.controllers.remove(&instance_id);
                    self.screen.pad.clear();
                    if let Ok(id) = u32::try_from(instance_id) {
                        self.disconnected.push(id);
                    }
                }
                SdlEvent::ControllerAxis {
                    instance_id,
                    axis,
                    value,
                } => {
                    if let Some((slot, sign)) = map_sdl_controller_axis(axis) {
                        let activity = self.next_activity();
                        let state = self.controllers.entry(instance_id).or_default();
                        state.axes[slot] = (value * sign).clamp(-1.0, 1.0);
                        state.activity = activity;
                    }
                }
                SdlEvent::ControllerButton {
                    instance_id,
                    button,
                    pressed,
                } => {
                    if let InputFocus::Screen { .. } = focus {
                        if let Some(mapped) = map_sdl_controller_button(button) {
                            if pressed && matches!(mapped, pad::B | pad::START | pad::BACK) {
                                self.toggle_inventory_requested = true;
                            }
                            self.screen.pad.entry(mapped).or_default().set(pressed);
                        }
                    } else if pressed {
                        self.mouse_pointer_visible = false;
                        if live_menus && button == 6 {
                            // Start (SDL 6) opens Pause in live sessions.
                            self.toggle_pause_requested = true;
                        } else if live_menus && (button == 4 || (playing && button == 3)) {
                            // Back/Select (SDL 4) or Y (SDL 3) opens the inventory.
                            self.toggle_inventory_requested = true;
                        } else if menu_open {
                            match button {
                                0 | 6 => self.menu_events.push(MenuEvent::Confirm), // A / Start
                                1 => self.menu_events.push(MenuEvent::Back),        // B
                                11 => self.menu_events.push(MenuEvent::Up),
                                12 => self.menu_events.push(MenuEvent::Down),
                                13 => self.menu_events.push(MenuEvent::Left),
                                14 => self.menu_events.push(MenuEvent::Right),
                                _ => {}
                            }
                        }
                    }
                    if let Some(mapped) = map_sdl_controller_button(button) {
                        let activity = self.next_activity();
                        let state = self.controllers.entry(instance_id).or_default();
                        state.activity = activity;
                        if pressed {
                            if playing && state.buttons.insert(mapped) {
                                state.pressed.push(mapped);
                            }
                        } else if state.buttons.remove(&mapped) {
                            state.released.push(mapped);
                        }
                    }
                }
            }
        }
        if !playing {
            self.keys.clear();
            self.mouse_buttons.clear();
        }
    }

    /// Gives an open screen one key, or closes it.
    fn screen_key(&mut self, scancode: u16, pressed: bool, repeat: bool, typing: bool) {
        if !pressed || (repeat && !typing) {
            return;
        }
        if !repeat && (scancode == SCANCODE_ESCAPE || (scancode == SCANCODE_E && !typing)) {
            self.toggle_inventory_requested = true;
            return;
        }
        let (shift, control) = (self.screen.shift.held, self.screen.control);
        let usage = |(_, usage): &&(KeyboardKey, u16)| *usage == scancode;
        if let Some(&(key, _)) = KEYBOARD_USAGES.iter().find(usage) {
            self.screen.strokes.push(Stroke::Key {
                key,
                shift,
                control,
            });
        }
        // Some consoles deliver keys but no text.
        if typing && !self.receives_text && !control {
            let typed = us_character(scancode, shift).map(Stroke::Text);
            self.screen.strokes.extend(typed);
        }
    }

    /// The furthest pushed left and right sticks of the connected controllers, up positive.
    pub fn sticks(&self) -> [[f32; 2]; 2] {
        let length = |stick: [f32; 2]| stick[0].hypot(stick[1]);
        [0, 2].map(|axis| {
            self.controllers
                .values()
                .map(|state| [state.axes[axis], state.axes[axis + 1]])
                .max_by(|a, b| length(*a).total_cmp(&length(*b)))
                .unwrap_or_default()
        })
    }

    /// Produces the finalized semantic action snapshot and `[delta_yaw, delta_pitch]` in degrees.
    pub fn sample(&mut self, dt_seconds: f32) -> (ActionSnapshot, [f32; 2]) {
        let mouse_motion = std::mem::take(&mut self.mouse_motion);
        let frame = DeviceFrame {
            detected_mode: None,
            desktop_events: None,
            keyboard_mouse: Some(KeyboardMouseFrame {
                activity_sequence: self.km_activity,
                keys: self.keys.iter().copied().collect(),
                mouse_buttons: self.mouse_buttons.iter().copied().collect(),
                key_edges: ButtonEdges {
                    pressed: std::mem::take(&mut self.key_pressed),
                    released: std::mem::take(&mut self.key_released),
                },
                mouse_edges: ButtonEdges {
                    pressed: std::mem::take(&mut self.mouse_pressed),
                    released: std::mem::take(&mut self.mouse_released),
                },
                mouse_motion,
                modifiers: self.modifiers(),
            }),
            controllers: self
                .controllers
                .iter_mut()
                .filter_map(|(&id, state)| {
                    let device_id = u32::try_from(id).ok()?;
                    Some(ControllerFrame {
                        device_id,
                        activity_sequence: state.activity,
                        axes: state.axes,
                        buttons: state.buttons.iter().copied().collect(),
                        button_edges: ButtonEdges {
                            pressed: std::mem::take(&mut state.pressed),
                            released: std::mem::take(&mut state.released),
                        },
                    })
                })
                .collect(),
            touches: Vec::new(),
            touch_presses: Vec::new(),
            disconnected_controllers: std::mem::take(&mut self.disconnected),
            window_focus_lost: std::mem::take(&mut self.focus_lost),
        };
        let snapshot = match self
            .router
            .route(frame)
            .and_then(|()| self.router.finalize())
        {
            Ok(snapshot) => snapshot,
            Err(_) => {
                self.router.route(DeviceFrame::default()).ok();
                self.router
                    .finalize()
                    .expect("empty DeviceFrame always finalizes")
            }
        };
        // The router already merged sticks, applied deadzones and gated inactive
        // controls. Mouse counts are per frame, stick deflection is a rate.
        let scale = match snapshot.input_mode {
            InputMode::GamePad => GAMEPAD_LOOK_DEGREES_PER_SECOND * dt_seconds,
            InputMode::KeyboardMouse => MOUSE_DEGREES_PER_PIXEL,
            InputMode::Touch => 1.0,
        };
        let look = snapshot.look_delta.map(|v| v * scale);
        (snapshot, look)
    }

    /// Returns whether the player pressed the Back or Menu controller button to quit offline mode.
    pub fn controller_quit_pressed(snapshot: &ActionSnapshot) -> bool {
        snapshot.phases[Action::Menu as usize].pressed && snapshot.input_mode == InputMode::GamePad
    }

    fn next_activity(&mut self) -> u64 {
        self.activity_counter = self.activity_counter.saturating_add(1);
        self.activity_counter
    }

    fn modifiers(&self) -> ModifierChord {
        ModifierChord {
            shift: self.keys.contains(&SCANCODE_LSHIFT) || self.keys.contains(&SCANCODE_RSHIFT),
            control: self.keys.contains(&SCANCODE_LCTRL) || self.keys.contains(&SCANCODE_RCTRL),
            alt: self.keys.contains(&SCANCODE_LALT) || self.keys.contains(&SCANCODE_RALT),
            super_key: self.keys.contains(&SCANCODE_LGUI) || self.keys.contains(&SCANCODE_RGUI),
        }
    }
}

/// The character a US keyboard types with a key, for the names a search or an anvil needs.
fn us_character(scancode: u16, shift: bool) -> Option<char> {
    let letter = |offset: u16| char::from(b'a' + offset as u8);
    let typed = match scancode {
        0x04..=0x1d => letter(scancode - 0x04),
        0x1e..=0x26 => char::from(b'1' + (scancode - 0x1e) as u8),
        0x27 => '0',
        0x2c => ' ',
        0x2d => '-',
        0x34 => '\'',
        0x36 => ',',
        0x37 => '.',
        _ => return None,
    };
    Some(if shift {
        typed.to_ascii_uppercase()
    } else {
        typed
    })
}

/// Maps SDL2 mouse button numbers (1=left, 2=middle, 3=right) to Cinnabar's 1=primary, 2=secondary, 3=middle.
pub fn map_sdl_mouse_button(button: u8) -> Option<u8> {
    match button {
        1 => Some(1),
        3 => Some(2),
        2 => Some(3),
        4..=8 => Some(button),
        _ => None,
    }
}

/// Maps SDL2 GameController axes to Cinnabar's portable controller axes (`+Y` up/forward).
pub fn map_sdl_controller_axis(axis: u8) -> Option<(usize, f32)> {
    match axis {
        0 => Some((0, 1.0)),  // Left X
        1 => Some((1, -1.0)), // Left Y (+forward)
        2 => Some((2, 1.0)),  // Right X
        3 => Some((3, -1.0)), // Right Y (+up)
        4 => Some((4, 1.0)),  // Left trigger
        5 => Some((5, 1.0)),  // Right trigger
        _ => None,
    }
}

/// Maps SDL2 `SDL_GameControllerButton` enum values to Cinnabar's controller button indices.
pub fn map_sdl_controller_button(button: u8) -> Option<u8> {
    match button {
        0 => Some(0),   // A
        1 => Some(1),   // B
        2 => Some(2),   // X
        3 => Some(3),   // Y
        4 => Some(6),   // Back
        6 => Some(7),   // Start
        7 => Some(8),   // Left stick
        8 => Some(9),   // Right stick
        9 => Some(4),   // Left shoulder
        10 => Some(5),  // Right shoulder
        11 => Some(11), // D-pad up
        12 => Some(12), // D-pad down
        13 => Some(13), // D-pad left
        14 => Some(14), // D-pad right
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdl::TypedText;

    #[test]
    fn wasd_and_mouse_motion_route_through_semantic_input() {
        let mut host = InputHost::default();
        host.ingest(
            &[
                SdlEvent::Key {
                    scancode: 0x1a, // W
                    pressed: true,
                    repeat: false,
                },
                SdlEvent::Key {
                    scancode: 0x2c, // Space
                    pressed: true,
                    repeat: false,
                },
                SdlEvent::MouseMotion {
                    x: 10.0,
                    y: -4.0,
                    dx: 10.0,
                    dy: -4.0,
                },
            ],
            true,
        );
        let (snapshot, look) = host.sample(0.02);
        assert!(snapshot.movement[1] > 0.5);
        assert!(snapshot.phases[Action::Jump as usize].pressed);
        assert!((look[0] - 1.5).abs() < 1e-5);
        assert!((look[1] + 0.6).abs() < 1e-5);
    }

    #[test]
    fn sdl_controller_sticks_and_buttons_map_to_cinnabar_actions() {
        let mut host = InputHost::default();
        host.ingest(
            &[
                SdlEvent::ControllerAdded { instance_id: 0 },
                SdlEvent::ControllerAxis {
                    instance_id: 0,
                    axis: 1, // SDL Left Y: -1 is push forward
                    value: -1.0,
                },
                SdlEvent::ControllerButton {
                    instance_id: 0,
                    button: 0, // A -> Jump
                    pressed: true,
                },
            ],
            false,
        );
        let (snapshot, _) = host.sample(0.02);
        assert!(snapshot.movement[1] > 0.5);
        assert!(snapshot.phases[Action::Jump as usize].pressed);
    }

    #[test]
    fn merged_sticks_turn_once_and_yield_to_mouse_motion() {
        let mut host = InputHost::default();
        for instance_id in [1, 2] {
            host.ingest(&[SdlEvent::ControllerAdded { instance_id }], true);
        }
        let _ = host.sample(0.02);
        for instance_id in [1, 2] {
            host.ingest(
                &[SdlEvent::ControllerAxis {
                    instance_id,
                    axis: 2,
                    value: 1.0,
                }],
                true,
            );
        }
        let (snapshot, look) = host.sample(0.02);
        assert_eq!(snapshot.input_mode, InputMode::GamePad);
        assert!((look[0] - 3.2).abs() < 1e-5, "{look:?}");
        host.ingest(
            &[SdlEvent::MouseMotion {
                dx: -10.0,
                dy: 0.0,
                x: 0.0,
                y: 0.0,
            }],
            true,
        );
        let (snapshot, look) = host.sample(0.02);
        assert_eq!(snapshot.input_mode, InputMode::KeyboardMouse);
        assert!((look[0] + 1.5).abs() < 1e-5, "{look:?}");
    }

    #[test]
    fn stick_up_looks_up_and_focus_loss_stops_rotation() {
        let mut host = InputHost::default();
        host.ingest(
            &[SdlEvent::ControllerAxis {
                instance_id: 1,
                axis: 3,
                value: -1.0,
            }],
            true,
        );
        let (_, look) = host.sample(0.02);
        assert!((look[1] + 3.2).abs() < 1e-5, "{look:?}");
        host.ingest(&[SdlEvent::FocusLost], true);
        assert_eq!(host.sample(0.02).1, [0.0, 0.0]);
    }

    fn key(scancode: u16) -> SdlEvent {
        SdlEvent::Key {
            scancode,
            pressed: true,
            repeat: false,
        }
    }

    fn typed(host: &InputHost) -> String {
        let text = |stroke: &Stroke| match stroke {
            Stroke::Text(character) => Some(*character),
            Stroke::Key { .. } => None,
        };
        host.screen.strokes.iter().filter_map(text).collect()
    }

    #[test]
    fn e_closes_a_screen_unless_it_types_into_it() {
        let mut host = InputHost::default();
        let e = [key(SCANCODE_E), SdlEvent::Text(TypedText::of("e"))];
        host.ingest_live(&e, false, InputFocus::Screen { typing: false });
        assert!(host.toggle_inventory_requested);
        assert_eq!(typed(&host), "");
        host.ingest_live(&e, false, InputFocus::Screen { typing: true });
        assert!(!host.toggle_inventory_requested);
        assert_eq!(typed(&host), "e");
    }

    #[test]
    fn escape_closes_a_screen_without_pausing() {
        for typing in [false, true] {
            let mut host = InputHost::default();
            let focus = InputFocus::Screen { typing };
            host.ingest_live(&[key(SCANCODE_ESCAPE)], false, focus);
            assert!(host.toggle_inventory_requested);
            assert!(!host.toggle_pause_requested);
        }
    }

    #[test]
    fn keys_type_where_the_system_sends_no_text() {
        let typing = InputFocus::Screen { typing: true };
        let mut host = InputHost::default();
        let (h, two) = (0x0b, 0x1f);
        host.ingest_live(&[key(h), key(two)], false, typing);
        assert_eq!(typed(&host), "h2");
        // Once it sends text, the keys no longer type themselves.
        let text = SdlEvent::Text(TypedText::of("ä"));
        host.ingest_live(&[key(0x34), text], false, typing);
        assert_eq!(typed(&host), "ä");
        host.ingest_live(&[key(h)], false, typing);
        assert_eq!(typed(&host), "");
    }

    #[test]
    fn a_screen_takes_held_keys_from_the_game() {
        let w = 0x1a;
        let mut host = InputHost::default();
        host.ingest_live(&[key(w)], true, InputFocus::Game);
        assert!(host.sample(0.02).0.movement[1] > 0.5);
        host.ingest_live(&[], false, InputFocus::Screen { typing: false });
        assert_eq!(host.sample(0.02).0.movement, [0.0; 2]);
    }

    #[test]
    fn controller_buttons_that_mean_back_close_a_screen() {
        for button in [1, 4, 6] {
            let mut host = InputHost::default();
            let press = SdlEvent::ControllerButton {
                instance_id: 1,
                button,
                pressed: true,
            };
            host.ingest_live(&[press], false, InputFocus::Screen { typing: false });
            assert!(host.toggle_inventory_requested, "button {button}");
            assert!(!host.toggle_pause_requested, "button {button}");
        }
    }

    #[test]
    fn hotplugged_controller_after_keyboard_activity_keeps_monotonic_stamps() {
        let mut host = InputHost::default();
        host.ingest(
            &[SdlEvent::Key {
                scancode: 0x1a,
                pressed: true,
                repeat: false,
            }],
            true,
        );
        let (first, _) = host.sample(0.02);
        assert!(first.movement[1] > 0.5);

        host.ingest(
            &[
                SdlEvent::Key {
                    scancode: 0x1a,
                    pressed: false,
                    repeat: false,
                },
                SdlEvent::ControllerAdded { instance_id: 2 },
            ],
            true,
        );
        let _ = host.sample(0.02);

        // Once neutral after hotplug, stick motion takes over cleanly.
        host.ingest(
            &[SdlEvent::ControllerAxis {
                instance_id: 2,
                axis: 1,
                value: -1.0,
            }],
            true,
        );
        let (third, _) = host.sample(0.02);
        assert_eq!(third.input_mode, InputMode::GamePad);
        assert!(third.movement[1] > 0.5);
    }
}
