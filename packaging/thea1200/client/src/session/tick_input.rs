//! Hands the player's presses to the world's ticks.

use semantic_input::{Action, ActionPhase, ActionSnapshot};

/// Presses and releases that no tick has seen yet.
///
/// Frames and ticks do not line up: a short tap can fall between two ticks, and a slow frame can
/// run several. Each press waits for the next tick and reaches only that one.
pub struct TickInput {
    waiting: [ActionPhase; Action::COUNT],
    /// A dropped item, and whether the whole stack goes.
    drop_item: Option<bool>,
}

impl Default for TickInput {
    fn default() -> Self {
        Self {
            waiting: [ActionPhase::default(); Action::COUNT],
            drop_item: None,
        }
    }
}

impl TickInput {
    /// Adds what the player did in one frame.
    pub fn add(&mut self, frame: &ActionSnapshot, drop_item: Option<bool>) {
        for (waiting, phase) in self.waiting.iter_mut().zip(&frame.phases) {
            waiting.pressed |= phase.pressed;
            waiting.released |= phase.released;
        }
        self.drop_item = drop_item.or(self.drop_item);
    }

    /// The input of the next tick: what `frame` holds down, and the presses that waited.
    pub fn take(&mut self, frame: &ActionSnapshot) -> (ActionSnapshot, Option<bool>) {
        let Self { waiting, drop_item } = std::mem::take(self);
        let mut tick = frame.clone();
        for (phase, waiting) in tick.phases.iter_mut().zip(waiting) {
            phase.pressed = waiting.pressed;
            phase.released = waiting.released;
        }
        (tick, drop_item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::InputHost;

    const JUMP: usize = Action::Jump as usize;

    /// One frame in which the jump button is `held`, and went down or up as told.
    fn frame(pressed: bool, held: bool, released: bool) -> ActionSnapshot {
        let (mut frame, _) = InputHost::default().sample(0.016);
        frame.phases[JUMP] = ActionPhase {
            pressed,
            held,
            released,
        };
        frame
    }

    #[test]
    fn a_tap_between_two_ticks_reaches_the_next_one() {
        let mut input = TickInput::default();
        input.add(&frame(true, true, false), Some(true));
        input.add(&frame(false, false, true), None);
        let later = frame(false, false, false);
        input.add(&later, None);

        let (tick, drop_item) = input.take(&later);
        let jump = tick.phases[JUMP];
        assert!(jump.pressed && jump.released && !jump.held);
        assert_eq!(drop_item, Some(true));
    }

    #[test]
    fn a_slow_frame_gives_a_press_to_one_tick_only() {
        let mut input = TickInput::default();
        let slow = frame(true, true, false);
        input.add(&slow, Some(false));

        let (first, dropped) = input.take(&slow);
        assert!(first.phases[JUMP].pressed && first.phases[JUMP].held);
        assert_eq!(dropped, Some(false));
        let (second, dropped_again) = input.take(&slow);
        assert!(!second.phases[JUMP].pressed && second.phases[JUMP].held);
        assert_eq!(dropped_again, None);
    }
}
