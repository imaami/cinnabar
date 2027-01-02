//! Bell swings, started once per observed ring cue and forgotten once settled.

use hashbrown::HashMap;

/// The `BlockEventPacket` type a bell ring arrives as.
pub const BELL_RING_EVENT_TYPE: i32 = 1;

/// The latest ring of each bell: its cue's sequence and when it started.
pub type BellRings = HashMap<[i32; 3], (u64, f64)>;

/// Seconds after a ring when the swing has visibly settled and its state can go.
const BELL_RING_RETAIN_SECONDS: f64 = 10.0;

/// Starts each newly observed ring once and reports its elapsed animation time.
pub fn bell_elapsed(
    rings: &mut BellRings,
    position: [i32; 3],
    sequence: Option<u64>,
    now: f64,
) -> f32 {
    if let Some(sequence) = sequence {
        let entry = rings.entry(position).or_insert((sequence, now));
        if entry.0 != sequence {
            *entry = (sequence, now);
        }
    }
    rings
        .get(&position)
        .map_or(f32::INFINITY, |(_, start)| (now - start) as f32)
}

/// Keeps a latched cue's sequence so an expired swing cannot restart; evicted cues age out.
pub fn prune_bell_rings(
    rings: &mut BellRings,
    now_seconds: f64,
    mut cue: impl FnMut(&[i32; 3]) -> Option<u64>,
) {
    rings.retain(|position, (sequence, start)| {
        cue(position) == Some(*sequence) || now_seconds - *start < BELL_RING_RETAIN_SECONDS
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_first_bell_cue_starts_once() {
        let mut rings = HashMap::new();
        assert_eq!(bell_elapsed(&mut rings, [0; 3], Some(7), 100.0), 0.0);
        prune_bell_rings(&mut rings, 120.0, |_| Some(7));
        assert_eq!(bell_elapsed(&mut rings, [0; 3], Some(7), 120.0), 20.0);
        assert_eq!(bell_elapsed(&mut rings, [0; 3], Some(8), 121.0), 0.0);
    }

    /// Bell state must not accumulate for every bell ever seen.
    #[test]
    fn bell_ring_state_expires_once_the_swing_settles() {
        let mut rings = HashMap::from([
            ([0, 0, 0], (1, 100.0)),
            ([1, 0, 0], (2, f64::NEG_INFINITY)),
            ([2, 0, 0], (3, 80.0)),
        ]);
        prune_bell_rings(&mut rings, 101.0, |_| None);
        assert_eq!(rings.keys().copied().collect::<Vec<_>>(), vec![[0, 0, 0]]);
    }
}
