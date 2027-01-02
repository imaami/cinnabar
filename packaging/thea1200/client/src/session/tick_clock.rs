//! When the session's 20 Hz ticks fall due.

use simulation_clock::TICK_DURATION;
use std::time::Instant;

/// The most ticks one frame runs; a longer backlog is dropped.
const MAX_FRAME_TICKS: usize = 4;

/// Paces the world's ticks. A paused world stands still and owes nothing for that time.
pub struct TickClock {
    next: Instant,
    paused: bool,
}

impl TickClock {
    pub fn new(now: Instant) -> Self {
        Self {
            next: now,
            paused: false,
        }
    }

    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        if self.paused && !paused {
            self.next = now;
        }
        self.paused = paused;
    }

    /// Takes the ticks due at `now`.
    pub fn take_due(&mut self, now: Instant) -> usize {
        if self.paused {
            return 0;
        }
        let mut due = 0;
        while now >= self.next && due < MAX_FRAME_TICKS {
            self.next += TICK_DURATION;
            due += 1;
        }
        if now > self.next + TICK_DURATION {
            self.next = now;
        }
        due
    }

    /// How far `now` is from the last tick to the next one, from 0 to 1.
    pub fn partial(&self, now: Instant) -> f32 {
        if self.paused {
            return 1.0;
        }
        let remaining = self.next.saturating_duration_since(now).as_secs_f32();
        (1.0 - remaining / TICK_DURATION.as_secs_f32()).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_resumed_world_owes_no_ticks_for_its_pause() {
        let start = Instant::now();
        let mut clock = TickClock::new(start);
        assert_eq!(clock.take_due(start), 1);

        clock.set_paused(true, start);
        let later = start + Duration::from_secs(600);
        assert_eq!(clock.take_due(later), 0);

        clock.set_paused(false, later);
        assert_eq!(clock.take_due(later), 1);
        assert_eq!(clock.take_due(later), 0);
        assert_eq!(clock.take_due(later + TICK_DURATION), 1);
    }

    #[test]
    fn a_slow_frame_catches_up_by_a_few_ticks_at_most() {
        let start = Instant::now();
        let mut clock = TickClock::new(start);
        let late = start + 2 * TICK_DURATION;
        assert_eq!(clock.take_due(late), 3);
        assert_eq!(clock.take_due(late + 50 * TICK_DURATION), MAX_FRAME_TICKS);
        assert_eq!(clock.take_due(late + 50 * TICK_DURATION), 1);
    }
}
