//! Tells the log when the game pauses, what it was doing, and how the memory fares.

use std::time::{Duration, Instant};

/// A frame that takes longer than this feels like a pause.
const PAUSE: Duration = Duration::from_millis(400);

/// How long the log stays quiet after a line about a pause.
const AFTER_PAUSE: Duration = Duration::from_secs(10);

/// How long it stays quiet while all goes well.
const ALL_WELL: Duration = Duration::from_secs(5 * 60);

/// Times every frame and the work in it.
pub struct FrameLog {
    started: Instant,
    frame: Instant,
    work: Instant,
    /// What took longest in this frame.
    longest: (&'static str, Duration),
    /// The pages that were read from disk until this frame.
    disk_reads: u64,
    told: Instant,
    /// The frames since then.
    frames: u32,
    /// The most quads that one of them drew. The graphics driver takes memory for each.
    most_quads: usize,
    /// Pauses that the log has not heard about.
    untold: u32,
}

impl FrameLog {
    pub fn new(now: Instant, disk_reads: u64) -> Self {
        Self {
            started: now,
            frame: now,
            work: now,
            longest: ("", Duration::ZERO),
            disk_reads,
            told: now,
            frames: 0,
            most_quads: 0,
            untold: 0,
        }
    }

    /// Ends one kind of `work` of this frame.
    pub fn did(&mut self, work: &'static str, now: Instant) {
        let took = now.duration_since(self.work);
        if took > self.longest.1 {
            self.longest = (work, took);
        }
        self.work = now;
    }

    /// Notes that this frame drew `quads` of land.
    pub fn drew(&mut self, quads: usize) {
        self.most_quads = self.most_quads.max(quads);
    }

    /// Ends the frame, until which the program read `disk_reads` pages from disk. Returns what the
    /// log should say now.
    pub fn next_frame(&mut self, now: Instant, disk_reads: u64) -> Option<String> {
        let took = now.duration_since(self.frame);
        let (work, longest) = std::mem::take(&mut self.longest);
        let read = disk_reads.saturating_sub(self.disk_reads);
        (self.frame, self.work, self.disk_reads) = (now, now, disk_reads);
        self.frames += 1;

        let quiet = now.duration_since(self.told);
        let minutes = now.duration_since(self.started).as_secs() / 60;
        let paused = took > PAUSE;
        let line = if paused && (quiet >= AFTER_PAUSE || self.told == self.started) {
            let more = match std::mem::take(&mut self.untold) {
                0 => String::new(),
                count => format!(", after {count} untold pauses"),
            };
            format!(
                "minute {minutes}: a frame took {:.2} s{more}, {:.2} s of it {work}, \
                 with {read} pages from disk",
                took.as_secs_f32(),
                longest.as_secs_f32(),
            )
        } else {
            self.untold += u32::from(paused);
            if quiet < ALL_WELL {
                return None;
            }
            format!("minute {minutes}")
        };
        self.told = now;
        let frames = std::mem::take(&mut self.frames);
        let rate = f64::from(frames) / quiet.as_secs_f64().max(1.0);
        let quads = std::mem::take(&mut self.most_quads);
        Some(format!(
            "{line}, {rate:.0} frames a second, {quads} quads at most"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a log on a clock of its own.
    struct Run(FrameLog, Instant, u64);

    impl Run {
        fn new() -> Self {
            let now = Instant::now();
            Self(FrameLog::new(now, 0), now, 0)
        }

        /// A frame that draws for some time, and reads some pages meanwhile.
        fn frame(&mut self, millis: u64, reads: u64) -> Option<String> {
            let Self(log, now, disk_reads) = self;
            *now += Duration::from_millis(5);
            log.did("for input", *now);
            *now += Duration::from_millis(millis);
            *disk_reads += reads;
            log.drew(millis as usize);
            log.did("to draw", *now);
            log.next_frame(*now, *disk_reads)
        }

        fn smooth(&mut self, seconds: u64) -> Vec<String> {
            (0..seconds * 10)
                .filter_map(|_| self.frame(95, 1))
                .collect()
        }
    }

    #[test]
    fn a_pause_is_told_with_its_cause() {
        let mut run = Run::new();
        assert_eq!(run.smooth(70), [""; 0]);
        assert_eq!(
            run.frame(2_000, 300).unwrap(),
            "minute 1: a frame took 2.01 s, 2.00 s of it to draw, with 300 pages from disk, \
             10 frames a second, 2000 quads at most"
        );
        assert_eq!(run.smooth(60), [""; 0]);
    }

    #[test]
    fn many_pauses_fill_no_log() {
        let mut run = Run::new();
        let told: Vec<_> = (0..100).filter_map(|_| run.frame(995, 0)).collect();
        assert_eq!(told.len(), 10);
        assert!(told[1].contains("after 9 untold pauses"), "{}", told[1]);
    }

    #[test]
    fn a_smooth_game_says_so_now_and_then() {
        let mut run = Run::new();
        run.frame(300, 0);
        assert_eq!(
            run.smooth(11 * 60),
            [
                "minute 5, 10 frames a second, 300 quads at most",
                "minute 10, 10 frames a second, 95 quads at most"
            ]
        );
    }
}
