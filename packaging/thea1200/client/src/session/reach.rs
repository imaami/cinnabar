//! How far the player sees, which is less while memory runs out: the graphics driver takes memory
//! for all the land in a picture.

use std::time::{Duration, Instant};

/// With less than this to spare, the console forgets code that it needs again right away. The
/// game then stands still while it comes from the USB stick, and at 25 MiB a program is ended.
const TIGHT_BYTES: u64 = 40 << 20;

/// With this much, there is room for the whole view. What a shorter one frees does not get here by
/// itself, or the view would go back and forth.
const AMPLE_BYTES: u64 = 80 << 20;

/// The shorter view in blocks. It has about a third of the land.
const SHORT: f32 = 48.0;

const CHECK_EVERY: Duration = Duration::from_secs(1);

/// How fast the end of the view moves.
const BLOCKS_PER_SECOND: f32 = 16.0;

/// Where the view ends.
pub struct Reach {
    whole: f32,
    blocks: f32,
    short: bool,
    moved: Option<Instant>,
    checked: Option<Instant>,
}

impl Reach {
    /// A view of `whole` blocks while there is enough memory.
    pub fn new(whole: f32) -> Self {
        Self {
            whole,
            blocks: whole,
            short: false,
            moved: None,
            checked: None,
        }
    }

    /// Moves the end of the view for a frame at `now`, and returns what the log should say.
    /// Asks now and then how many bytes are to `spare`.
    pub fn follow(&mut self, now: Instant, spare: impl FnOnce() -> Option<u64>) -> Option<String> {
        let mut news = None;
        let due = self
            .checked
            .is_none_or(|checked| now.duration_since(checked) >= CHECK_EVERY);
        if due {
            self.checked = Some(now);
            if let Some(spare) = spare() {
                let short = spare < TIGHT_BYTES || (self.short && spare <= AMPLE_BYTES);
                if short != self.short {
                    let length = if short { "short" } else { "whole" };
                    news = Some(format!("{} MiB to spare: {length} view", spare >> 20));
                }
                self.short = short;
            }
        }
        let goal = if self.short {
            SHORT.min(self.whole)
        } else {
            self.whole
        };
        let last = self.moved.replace(now).unwrap_or(now);
        let step = BLOCKS_PER_SECOND * now.duration_since(last).as_secs_f32();
        self.blocks += (goal - self.blocks).clamp(-step, step);
        news
    }

    /// The distance at which fog hides everything.
    pub fn blocks(&self) -> f32 {
        self.blocks
    }

    /// The distance from which on no land is drawn at all. The whole view has none: where the sky
    /// is not the color of the fog, land that is missing shows.
    pub fn cut(&self) -> f32 {
        if self.blocks < self.whole {
            self.blocks
        } else {
            f32::INFINITY
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lets a tenth of a second pass `times` times with `spare` MiB.
    fn pass(reach: &mut Reach, now: &mut Instant, times: u32, spare: Option<u64>) -> Vec<String> {
        let frames = (0..times).filter_map(|_| {
            *now += Duration::from_millis(100);
            reach.follow(*now, || spare.map(|mib| mib << 20))
        });
        frames.collect()
    }

    #[test]
    fn the_view_gets_shorter_until_memory_is_ample() {
        let (mut reach, mut now) = (Reach::new(80.0), Instant::now());
        assert!(pass(&mut reach, &mut now, 50, Some(41)).is_empty());
        assert_eq!((reach.blocks(), reach.cut()), (80.0, f32::INFINITY));

        let news = pass(&mut reach, &mut now, 15, Some(39));
        assert_eq!(news, ["39 MiB to spare: short view"]);
        assert!(reach.blocks() > 48.0 && reach.blocks() < 80.0);
        assert!(pass(&mut reach, &mut now, 25, Some(39)).is_empty());
        assert_eq!((reach.blocks(), reach.cut()), (48.0, 48.0));

        assert!(pass(&mut reach, &mut now, 50, Some(80)).is_empty());
        assert_eq!(reach.blocks(), 48.0);
        let news = pass(&mut reach, &mut now, 50, Some(81));
        assert_eq!(news, ["81 MiB to spare: whole view"]);
        assert_eq!((reach.blocks(), reach.cut()), (80.0, f32::INFINITY));
    }

    /// The frames around a pause take seconds themselves.
    #[test]
    fn a_game_that_stands_still_has_the_short_view_two_frames_later() {
        let (mut reach, start) = (Reach::new(80.0), Instant::now());
        for frame in 0..3 {
            reach.follow(start + Duration::from_secs(3) * frame, || Some(20 << 20));
        }
        assert_eq!(reach.blocks(), 48.0);
    }

    #[test]
    fn a_view_that_is_short_anyway_stays() {
        let (mut reach, mut now) = (Reach::new(32.0), Instant::now());
        pass(&mut reach, &mut now, 50, Some(1));
        assert_eq!((reach.blocks(), reach.cut()), (32.0, f32::INFINITY));
    }

    #[test]
    fn nothing_changes_where_memory_is_unknown() {
        let (mut reach, mut now) = (Reach::new(80.0), Instant::now());
        assert!(pass(&mut reach, &mut now, 50, None).is_empty());
        assert_eq!(reach.blocks(), 80.0);
    }

    #[test]
    fn memory_is_asked_for_once_a_second() {
        let (mut reach, start) = (Reach::new(80.0), Instant::now());
        let asked = (0..40)
            .filter(|frame| {
                let mut asked = false;
                let now = start + Duration::from_millis(100) * *frame;
                let _ = reach.follow(now, || {
                    asked = true;
                    None
                });
                asked
            })
            .count();
        assert_eq!(asked, 4);
    }
}
