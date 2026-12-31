//! Translates SDL2 keyboard, mouse and controller events into Cinnabar's `semantic-input` router.

use crate::sdl::SdlEvent;
use semantic_input::{
    Action, ActionSnapshot, ButtonEdges, ControllerFrame, DeviceFrame, InputContext, InputMode,
    KeyboardMouseFrame, ModifierChord, SemanticInputRouter,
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
    pub toggle_palette_requested: bool,
    pub drop_item_requested: Option<bool>,
    pub toggle_debug_requested: bool,
    pub menu_events: Vec<MenuEvent>,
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
            toggle_palette_requested: false,
            drop_item_requested: None,
            toggle_debug_requested: false,
            menu_events: Vec::new(),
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
        self.ingest_with_menu(events, mouse_captured, false, false);
    }

    /// Applies raw SDL2 events for a live playable session with optional Pause/Palette overlays.
    pub fn ingest_live(&mut self, events: &[SdlEvent], mouse_captured: bool, menu_open: bool) {
        self.ingest_with_menu(events, mouse_captured, menu_open, true);
    }

    /// Applies raw SDL2 events for a full-screen launcher menu (Title Screen / World Picker).
    pub fn ingest_launcher(&mut self, events: &[SdlEvent]) {
        self.ingest_with_menu(events, false, true, false);
    }

    fn ingest_with_menu(
        &mut self,
        events: &[SdlEvent],
        mouse_captured: bool,
        menu_open: bool,
        live_menus: bool,
    ) {
        self.toggle_capture_requested = false;
        self.toggle_pause_requested = false;
        self.toggle_palette_requested = false;
        self.drop_item_requested = None;
        self.toggle_debug_requested = false;
        self.scroll_steps = 0;
        self.menu_events.clear();
        for &event in events {
            match event {
                SdlEvent::Quit => self.quit_requested = true,
                SdlEvent::FocusLost => {
                    self.focus_lost = true;
                    self.keys.clear();
                    self.mouse_buttons.clear();
                }
                SdlEvent::Key {
                    scancode,
                    pressed,
                    repeat,
                } => {
                    if pressed && !repeat {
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
                            self.toggle_palette_requested = true;
                        } else if live_menus && !menu_open && scancode == SCANCODE_Q {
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
                        if !menu_open && self.keys.insert(scancode) {
                            self.key_pressed.push(scancode);
                        }
                    } else if self.keys.remove(&scancode) {
                        self.key_released.push(scancode);
                    }
                }
                SdlEvent::MouseMotion { x, y, dx, dy } => {
                    self.mouse_pos = [x, y];
                    if menu_open {
                        self.mouse_pointer_visible = true;
                    }
                    if mouse_captured && !menu_open {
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
                    if menu_open {
                        self.mouse_pointer_visible = true;
                        if pressed && button == 1 {
                            self.menu_events.push(MenuEvent::Click([x, y]));
                        }
                        continue;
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
                    if !menu_open {
                        self.scroll_steps = self.scroll_steps.saturating_add(dy);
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
                    if pressed {
                        self.mouse_pointer_visible = false;
                        if live_menus && button == 6 {
                            // Start (SDL 6) opens Pause in live sessions.
                            self.toggle_pause_requested = true;
                        } else if live_menus && (button == 4 || (!menu_open && button == 3)) {
                            // Back/Select (SDL 4) or Y (SDL 3) opens Block Palette.
                            self.toggle_palette_requested = true;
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
                            if !menu_open && state.buttons.insert(mapped) {
                                state.pressed.push(mapped);
                            }
                        } else if state.buttons.remove(&mapped) {
                            state.released.push(mapped);
                        }
                    }
                }
            }
        }
        if menu_open {
            self.keys.clear();
            self.mouse_buttons.clear();
        }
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
