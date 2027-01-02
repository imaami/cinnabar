use super::*;
use crate::input::ButtonState;
use crate::sdl::{PadModel, SdlEvent};
use semantic_input::{Action, ActionSnapshot};

/// SDL's numbers of the buttons.
mod sdl {
    pub const A: u8 = 0;
    pub const B: u8 = 1;
    pub const X: u8 = 2;
    pub const Y: u8 = 3;
    pub const BACK: u8 = 4;
    pub const L: u8 = 9;
    pub const R: u8 = 10;
    pub const UP: u8 = 11;
    pub const DOWN: u8 = 12;
    pub const RIGHT: u8 = 14;
}

const PAD: i32 = 3;
const FRAME: f32 = 0.02;
const SCREEN: InputFocus = InputFocus::Screen { typing: false };

/// A game with one gamepad: a direction pad and no second stick, or two sticks.
struct Player {
    host: InputHost,
    focus: InputFocus,
}

impl Player {
    fn with(looks: bool) -> Self {
        let model = PadModel {
            looks,
            menu_and_home: !looks,
        };
        Self {
            host: InputHost::with_gamepads(vec![(PAD, model)]),
            focus: InputFocus::Game,
        }
    }

    fn with_one_stick() -> Self {
        Self::with(false)
    }

    fn does(&mut self, events: &[SdlEvent]) {
        self.host.ingest_live(events, true, self.focus);
    }

    /// Presses or lets go of a button, in a frame of its own.
    fn button(&mut self, button: u8, pressed: bool) {
        self.does(&[SdlEvent::ControllerButton {
            instance_id: PAD,
            button,
            pressed,
        }]);
    }

    /// Pushes the left stick, or the direction pad that SDL takes for one. Down is positive.
    fn push(&mut self, [x, y]: [f32; 2]) {
        let axis = |axis, value| SdlEvent::ControllerAxis {
            instance_id: PAD,
            axis,
            value,
        };
        self.does(&[axis(0, x), axis(1, y)]);
    }

    fn sample(&mut self) -> (ActionSnapshot, [f32; 2]) {
        self.host.sample(FRAME)
    }

    fn holds(&mut self, action: Action) -> bool {
        self.sample().0.phases[action as usize].held
    }

    fn pressed(&mut self, action: Action) -> bool {
        self.sample().0.phases[action as usize].pressed
    }

    /// The menu events of `seconds` in which nothing new happens.
    fn waits(&mut self, seconds: f32) -> Vec<MenuEvent> {
        self.does(&[]);
        self.host.repeat_steps(seconds);
        self.host.menu_events.clone()
    }
}

#[test]
fn one_stick_walks_and_turns() {
    let mut player = Player::with_one_stick();
    player.push([0.0, -1.0]);
    let (ahead, look) = player.sample();
    assert_eq!((ahead.movement, look), ([0.0, 1.0], [0.0; 2]));

    player.push([1.0, -1.0]);
    let (curve, look) = player.sample();
    assert_eq!(curve.movement, [0.0, 1.0]);
    assert!(look[0] > 0.0 && look[1] == 0.0, "{look:?}");

    player.push([0.0, 1.0]);
    let (back, look) = player.sample();
    assert_eq!((back.movement, look), ([0.0, -1.0], [0.0; 2]));
}

/// Some gamepads report their direction pad as buttons.
#[test]
fn direction_buttons_walk_and_turn_as_well() {
    let mut player = Player::with_one_stick();
    player.button(sdl::UP, true);
    assert_eq!(player.sample().0.movement, [0.0, 1.0]);
    player.button(sdl::UP, false);
    player.button(sdl::RIGHT, true);
    let (turning, look) = player.sample();
    assert_eq!(turning.movement, [0.0; 2]);
    assert!(look[0] > 0.0, "{look:?}");
}

#[test]
fn a_tap_aims_finely_and_a_held_push_turns_quickly() {
    let mut player = Player::with_one_stick();
    player.push([-1.0, 0.0]);
    let tap = player.sample().1[0];
    assert!((-1.0..0.0).contains(&tap), "{tap}");
    let held: f32 = (1..50).map(|_| player.sample().1[0]).sum();
    assert!((-140.0..-100.0).contains(&held), "{held}");
    let fastest = player.sample().1[0];
    assert!((fastest + 160.0 * FRAME).abs() < 1e-3, "{fastest}");

    player.push([1.0, 0.0]);
    let other_way = player.sample().1[0];
    assert!((tap + other_way).abs() < 1e-5, "{tap} {other_way}");
}

#[test]
fn action_buttons_look_jump_and_sneak() {
    let mut player = Player::with_one_stick();
    player.button(sdl::Y, true);
    assert!(!player.host.toggle_inventory_requested);
    assert!(player.sample().1[1] < 0.0, "up");
    player.button(sdl::A, true);
    assert_eq!(player.sample().1, [0.0; 2], "both");
    player.button(sdl::Y, false);
    assert!(player.sample().1[1] > 0.0, "down");
    player.button(sdl::A, false);
    assert_eq!(player.sample().1, [0.0; 2]);

    player.button(sdl::B, true);
    assert!(player.holds(Action::Jump));
    player.button(sdl::B, false);
    assert!(!player.holds(Action::Jump));
    player.button(sdl::X, true);
    assert!(player.holds(Action::Sneak) && !player.holds(Action::Jump));
}

#[test]
fn shoulder_buttons_are_the_missing_triggers() {
    for (button, action) in [(sdl::L, Action::Use), (sdl::R, Action::Attack)] {
        let mut player = Player::with_one_stick();
        player.button(button, true);
        let (snapshot, _) = player.sample();
        let phase = |action| snapshot.phases[action as usize];
        assert!(phase(action).pressed && phase(action).held);
        assert!(!phase(Action::HotbarNext).pressed && !phase(Action::HotbarPrevious).pressed);
        player.button(button, false);
        assert!(!player.holds(action));
    }
}

#[test]
fn a_button_held_into_a_screen_is_let_go_there() {
    let mut player = Player::with_one_stick();
    player.button(sdl::R, true);
    assert!(player.holds(Action::Attack));
    player.focus = SCREEN;
    player.button(sdl::R, false);
    player.focus = InputFocus::Game;
    player.does(&[]);
    assert!(!player.holds(Action::Attack));
}

#[test]
fn select_let_go_opens_the_inventory() {
    let mut player = Player::with_one_stick();
    player.button(sdl::BACK, true);
    assert!(!player.host.toggle_inventory_requested);
    player.button(sdl::BACK, false);
    assert!(player.host.toggle_inventory_requested);

    // The press that closes it does not open it again.
    player.focus = SCREEN;
    player.button(sdl::BACK, true);
    assert!(player.host.toggle_inventory_requested);
    player.focus = InputFocus::Game;
    player.button(sdl::BACK, false);
    assert!(!player.host.toggle_inventory_requested);
}

#[test]
fn select_and_a_direction_choose_items() {
    let mut player = Player::with_one_stick();
    player.button(sdl::BACK, true);
    player.push([1.0, 0.0]);
    let (snapshot, look) = player.sample();
    assert!(snapshot.phases[Action::HotbarNext as usize].pressed);
    assert_eq!((snapshot.movement, look), ([0.0; 2], [0.0; 2]));
    assert!(!player.pressed(Action::HotbarNext), "once a push");

    // Staying there goes on to the next item.
    player.waits(0.5);
    assert!(player.pressed(Action::HotbarNext));
    player.push([0.0; 2]);
    player.push([-1.0, 0.0]);
    assert!(player.pressed(Action::HotbarPrevious));

    player.button(sdl::BACK, false);
    assert!(!player.host.toggle_inventory_requested);
    player.waits(0.5);
    let (snapshot, look) = player.sample();
    assert!(!snapshot.phases[Action::HotbarPrevious as usize].pressed);
    assert!(look[0] < 0.0, "turns again: {look:?}");
}

#[test]
fn down_drops_one_item() {
    let mut player = Player::with_one_stick();
    player.push([0.0, 1.0]);
    assert_eq!(player.host.drop_item_requested, None, "walks back");
    player.push([0.0; 2]);
    player.button(sdl::BACK, true);
    player.push([0.0, 1.0]);
    assert_eq!(player.host.drop_item_requested, Some(false));
    player.waits(2.0);
    assert_eq!(player.host.drop_item_requested, None);

    // With two sticks the direction pad has nothing else to do.
    let mut player = Player::with(true);
    player.button(sdl::DOWN, true);
    assert_eq!(player.host.drop_item_requested, Some(false));
}

#[test]
fn sticks_and_direction_pads_step_through_menus() {
    for looks in [false, true] {
        let mut player = Player::with(looks);
        player.focus = InputFocus::Menu;
        player.push([0.1, 0.9]);
        assert_eq!(player.host.menu_events, [MenuEvent::Down]);
        // A stick is never quite still.
        for wobble in [0.6, 0.4, 0.7] {
            player.push([0.1, wobble]);
            assert_eq!(player.host.menu_events, [], "{wobble}");
        }
        player.push([0.0, 0.1]);
        player.push([-1.0, 0.0]);
        assert_eq!(player.host.menu_events, [MenuEvent::Left]);
        player.push([0.0; 2]);

        player.button(sdl::UP, true);
        assert_eq!(player.host.menu_events, [MenuEvent::Up]);
        player.button(sdl::UP, false);
        assert_eq!(player.host.menu_events, []);
        assert!(!player.host.mouse_pointer_visible);
    }
}

#[test]
fn a_held_direction_goes_on_through_a_menu() {
    let mut player = Player::with_one_stick();
    player.focus = InputFocus::Menu;
    player.push([0.0, 1.0]);
    assert_eq!(player.waits(0.3), []);
    assert_eq!(player.waits(0.2), [MenuEvent::Down]);
    assert_eq!(player.waits(0.1), []);
    assert_eq!(player.waits(0.1), [MenuEvent::Down]);
    player.push([0.0; 2]);
    assert_eq!(player.waits(5.0), []);
}

#[test]
fn walking_into_a_menu_moves_nothing_in_it() {
    let mut player = Player::with_one_stick();
    player.push([0.0, -1.0]);
    player.focus = InputFocus::Menu;
    player.push([0.0, -0.95]);
    assert_eq!(player.host.menu_events, []);
    assert_eq!(player.waits(5.0), []);
    player.push([0.0; 2]);
    player.push([0.0, -1.0]);
    assert_eq!(player.host.menu_events, [MenuEvent::Up]);
}

#[test]
fn a_direction_held_out_of_a_menu_chooses_no_item() {
    let mut player = Player::with_one_stick();
    player.focus = InputFocus::Menu;
    player.push([1.0, 0.0]);
    player.focus = InputFocus::Game;
    player.waits(0.5);
    let (snapshot, look) = player.sample();
    assert!(!snapshot.phases[Action::HotbarNext as usize].pressed);
    assert!(look[0] > 0.0, "turns: {look:?}");
}

#[test]
fn a_gamepad_plugged_in_later_plays_the_same() {
    let mut player = Player::with_one_stick();
    player.host = InputHost::default();
    player.does(&[SdlEvent::ControllerAdded {
        instance_id: PAD,
        model: PadModel {
            looks: false,
            menu_and_home: false,
        },
    }]);
    player.push([0.0, -1.0]);
    assert_eq!(player.sample().0.movement, [0.0, 1.0]);
    player.button(sdl::R, true);
    assert!(player.holds(Action::Attack));
}

#[test]
fn the_only_stick_steps_through_a_screen() {
    let pressed = |player: &Player, button| player.host.screen.pad(button).pressed;
    let mut player = Player::with_one_stick();
    player.focus = SCREEN;
    player.push([1.0, 0.0]);
    assert!(pressed(&player, pad::RIGHT));
    assert_eq!(player.host.sticks(), [[0.0; 2]; 2]);
    player.waits(0.1);
    assert!(!pressed(&player, pad::RIGHT));
    player.waits(0.5);
    assert!(pressed(&player, pad::RIGHT), "goes on");

    // The left one of two moves a pointer there.
    let mut player = Player::with(true);
    player.focus = SCREEN;
    player.push([1.0, 0.0]);
    assert_eq!(player.host.screen.pad(pad::RIGHT), ButtonState::default());
    assert_eq!(player.host.sticks()[0], [1.0, 0.0]);
    player.button(sdl::DOWN, true);
    assert!(pressed(&player, pad::DOWN));
}

#[test]
fn the_gamepad_in_use_is_the_one_used_last() {
    let mut player = Player::with_one_stick();
    assert_eq!(player.host.gamepad_in_use(), None);
    player.sample();
    player.button(sdl::B, true);
    let used = player.host.gamepad_in_use().unwrap();
    assert!(!used.looks && used.menu_and_home);
    assert!(player.holds(Action::Jump), "from its first press");
    let key = SdlEvent::Key {
        scancode: 0x1a,
        pressed: true,
        repeat: false,
    };
    player.does(&[key]);
    assert_eq!(player.host.gamepad_in_use(), None);
}
