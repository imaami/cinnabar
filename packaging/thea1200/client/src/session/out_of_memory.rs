//! Linux ends a program when memory runs out. Here the game decides which one, and tells the
//! player what happened.

use crate::session::local_server::OwnedLocalServer;
use anyhow::Error;
use std::fmt;
use std::process::Child;

/// Which program Linux ends first. By size alone, that is the largest child of the largest
/// program: the world's server, with all that was built since the last save.
#[derive(Clone, Copy, Debug)]
pub enum Rank {
    /// Has nothing that another program doesn't have too.
    First,
    /// Goes after all others, and never if the game may ask for that, which takes root.
    Last,
}

/// Tells Linux when it may end `child`.
pub fn rank(child: &Child, rank: Rank) {
    let score = match rank {
        Rank::First => "1000",
        Rank::Last => "-1000",
    };
    // Without this, the game runs as well, as long as there is memory.
    let _ = std::fs::write(format!("/proc/{}/oom_score_adj", child.id()), score);
}

/// Whether `child` was killed, which on a console only Linux does when memory runs out.
pub fn took(child: &mut Child) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        let ended = child.try_wait().ok().flatten();
        ended.is_some_and(|status| status.signal() == Some(libc::SIGKILL))
    }
    #[cfg(not(unix))]
    {
        let _ = child;
        false
    }
}

/// Why a world closed that nobody left.
#[derive(Debug)]
struct OutOfMemory {
    /// Whether the world still has all that the player did in it.
    saved: bool,
}

impl fmt::Display for OutOfMemory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("The game ran out of memory and closed your world. ")?;
        formatter.write_str(if self.saved {
            "Everything is saved."
        } else {
            "The last few minutes may be lost."
        })
    }
}

/// Closes a world whose session ended with `error`, which gets its cause if the system killed the
/// relay to the world's `server` or the server itself.
pub fn explain(error: Error, relay_killed: bool, server: &mut OwnedLocalServer) -> Error {
    let lost = [
        (relay_killed, "the relay to the world's server"),
        (server.was_killed(), "the world's server"),
    ];
    let mut lost = lost.iter().filter(|(killed, _)| *killed).peekable();
    if lost.peek().is_none() {
        return error;
    }
    for (_, program) in lost {
        eprintln!("the system ended {program}");
    }
    error.context(OutOfMemory {
        saved: server.close(),
    })
}

/// What the title screen says about a world that ended with `error`.
pub fn notice(error: &Error) -> String {
    match error.downcast_ref::<OutOfMemory>() {
        Some(reason) => reason.to_string(),
        None => format!("WORLD FAILED: {error:#}"),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::session::local_server::tests::stand_in;
    use anyhow::anyhow;
    use std::process::{Command, Stdio};
    use test_time::eventually;

    /// A program that waits for the end of its input.
    fn waiting() -> Child {
        let mut program = Command::new("cat");
        program.stdin(Stdio::piped()).stdout(Stdio::null());
        program.spawn().unwrap()
    }

    fn score(child: &Child) -> i32 {
        let score = std::fs::read_to_string(format!("/proc/{}/oom_score_adj", child.id()));
        score.unwrap().trim().parse().unwrap()
    }

    #[test]
    fn linux_ends_the_first_before_the_last() {
        let [mut first, mut last] = [Rank::First, Rank::Last].map(|place| {
            let child = waiting();
            rank(&child, place);
            child
        });
        assert_eq!(score(&first), 1000);
        assert!(score(&last) <= 0);
        for child in [&mut first, &mut last] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    #[test]
    fn only_a_killed_program_was_taken() {
        let mut leaves = waiting();
        drop(leaves.stdin.take());
        leaves.wait().unwrap();
        assert!(!took(&mut leaves));
        let mut killed = waiting();
        assert!(!took(&mut killed));
        killed.kill().unwrap();
        eventually("the system to end it", || took(&mut killed));
    }

    #[test]
    fn a_world_without_its_relay_is_saved() {
        let (_dir, mut server) = stand_in("read line; [ \"$line\" = stop ]");
        let error = explain(anyhow!("connection closed"), true, &mut server);
        assert_eq!(
            notice(&error),
            "The game ran out of memory and closed your world. Everything is saved."
        );
        assert!(format!("{error:#}").ends_with("connection closed"));
    }

    #[test]
    fn a_world_without_its_server_is_not() {
        let (_dir, mut server) = stand_in("kill -9 $$");
        eventually("the system to end it", || server.was_killed());
        let error = explain(anyhow!("connection closed"), false, &mut server);
        assert_eq!(
            notice(&error),
            "The game ran out of memory and closed your world. The last few minutes may be lost."
        );
    }

    #[test]
    fn other_errors_stay_what_they_are() {
        let (_dir, mut server) = stand_in("read line");
        let error = explain(anyhow!("kicked"), false, &mut server);
        assert_eq!(notice(&error), "WORLD FAILED: kicked");
    }
}
