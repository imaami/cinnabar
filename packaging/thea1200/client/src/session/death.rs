//! What the screen of a dead player offers, and when the server is asked to bring them back.

use crate::input::MenuEvent;
use launcher::menu::death::{DeathPresentation, RESPAWN_RETRY_SECONDS, STAGE_SECONDS};
use launcher::menu::{MenuAction, MenuScreen, MenuView};

/// The buttons, from top to bottom.
const BUTTONS: [MenuAction; 2] = [MenuAction::Respawn, MenuAction::OpenDeathGameMenu];

/// One death, until the player is back in the world.
#[derive(Clone, Copy, Debug)]
pub struct Death {
    stages: DeathPresentation,
    /// The focused one of [`BUTTONS`].
    focus: usize,
    /// Where the pointer last moved the focus from.
    pointer: Option<[f32; 2]>,
    /// Seconds until the server is asked, once the player wants to come back.
    next_request: Option<f64>,
}

impl Death {
    /// `immediate` is the world's rule to bring the dead back unasked.
    pub fn new(immediate: bool) -> Self {
        let mut death = Self {
            stages: DeathPresentation::new(true, immediate),
            focus: 0,
            pointer: None,
            next_request: None,
        };
        if immediate {
            death.respawn();
        }
        death
    }

    /// Ends the wait for the player's choice.
    pub fn respawn(&mut self) {
        if self.next_request.is_none() {
            self.next_request = Some(0.0);
            self.stages.respawn_seconds = Some(0.0);
        }
    }

    pub fn advance(&mut self, seconds: f64) {
        self.stages.advance(seconds);
        if let Some(left) = &mut self.next_request {
            *left -= seconds;
        }
    }

    /// Whether to ask the server now.
    pub fn request_due(&self) -> bool {
        self.next_request.is_some_and(|left| left <= 0.0)
    }

    /// The server was asked, and will be again unless the player comes back.
    pub fn request_sent(&mut self) {
        self.next_request = Some(STAGE_SECONDS + RESPAWN_RETRY_SECONDS);
    }

    /// Applies the menu keys, and the pointer to the buttons that `button_at` finds in the window.
    /// Returns the chosen button. None can be chosen before the buttons show.
    pub fn drive(
        &mut self,
        events: &[MenuEvent],
        pointer: Option<[f32; 2]>,
        button_at: impl Fn([f32; 2]) -> Option<MenuAction>,
    ) -> Option<MenuAction> {
        if !self.stages.controls_ready() {
            return None;
        }
        let place_of = |point| {
            let button = button_at(point)?;
            BUTTONS.iter().position(|shown| *shown == button)
        };
        if pointer != self.pointer {
            self.pointer = pointer;
            self.focus = pointer.and_then(place_of).unwrap_or(self.focus);
        }
        for &event in events {
            match event {
                MenuEvent::Up | MenuEvent::Down => {
                    self.focus = (self.focus + 1) % BUTTONS.len();
                    continue;
                }
                MenuEvent::Left | MenuEvent::Right | MenuEvent::Back => continue,
                MenuEvent::Click(point) => match place_of(point) {
                    Some(place) => self.focus = place,
                    None => continue,
                },
                MenuEvent::Confirm => {}
            }
            let chosen = BUTTONS[self.focus];
            if chosen == MenuAction::Respawn {
                self.respawn();
            }
            return Some(chosen);
        }
        None
    }

    /// The screen as the shared UI draws it.
    pub fn view(&self) -> MenuView {
        let mut view = MenuView::new(true, String::new());
        view.over_world = true;
        view.screen = MenuScreen::Death;
        view.death_presentation = self.stages;
        view.death_loading = self.next_request.is_some();
        view.focused_action = Some(BUTTONS[self.focus]);
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Above the middle of the window is the first button, below it the second.
    fn halves([_, y]: [f32; 2]) -> Option<MenuAction> {
        Some(BUTTONS[usize::from(y > 360.0)])
    }

    /// A death whose buttons show.
    fn shown() -> Death {
        let mut death = Death::new(false);
        death.advance(5.0);
        death
    }

    #[test]
    fn keys_from_the_last_fight_choose_nothing() {
        let mut death = Death::new(false);
        for _ in 0..4 {
            let keys = [MenuEvent::Confirm, MenuEvent::Click([0.0; 2])];
            assert_eq!(death.drive(&keys, None, halves), None);
            assert!(!death.request_due());
            death.advance(0.2);
        }
        death.advance(0.3);
        let chosen = death.drive(&[MenuEvent::Confirm], None, halves);
        assert_eq!(chosen, Some(MenuAction::Respawn));
        assert!(death.request_due());
    }

    #[test]
    fn keys_and_the_pointer_choose_a_button() {
        use MenuEvent::{Back, Click, Confirm, Down, Up};
        let [respawn, menu] = BUTTONS.map(Some);
        let [high, low] = [[640.0, 100.0], [640.0, 700.0]];
        for (events, pointer, chosen) in [
            (&[Confirm][..], None, respawn),
            (&[Down, Confirm], None, menu),
            (&[Up, Confirm], None, menu),
            (&[Down, Up, Confirm], None, respawn),
            (&[Confirm], Some(low), menu),
            (&[Up, Confirm], Some(low), respawn),
            (&[Click(low)], None, menu),
            (&[Click(high)], Some(low), respawn),
            (&[Back], None, None),
        ] {
            let mut death = shown();
            assert_eq!(death.drive(events, pointer, halves), chosen, "{events:?}");
            assert_eq!(death.request_due(), chosen == respawn);
        }
        let beside = shown().drive(&[Click(high)], None, |_| None);
        assert_eq!(beside, None);
    }

    #[test]
    fn the_choice_to_come_back_stands() {
        let mut death = shown();
        death.drive(&[MenuEvent::Confirm], None, halves);
        death.request_sent();
        let chosen = death.drive(&[MenuEvent::Down, MenuEvent::Confirm], None, halves);
        assert_eq!(chosen, None);
        assert!(!death.request_due());
        assert!(death.view().death_loading);
    }
}
