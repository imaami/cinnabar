//! Pairs a sound the client voices itself with the server's copy of the same action.

use assets::facts::entity::NativeEntityClass;
use protocol::LevelAudioEvent;

/// How far apart the two copies of a block's sound may come.
pub const BLOCK_ECHO_SECONDS: f64 = 0.6;
/// How far apart the two copies of an actor's sound may come.
pub const ACTOR_ECHO_SECONDS: f64 = 0.4;
/// Level sound events the client also voices itself: block events by cell, actor events by actor.
const ECHOED_BLOCK_EVENTS: [&str; 1] = ["break"];
const ECHOED_ACTOR_EVENTS: [&str; 2] = ["hurt", "death"];

/// Which side voiced a sound both may produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoOrigin {
    /// Local prediction or an actor status event the client voices itself.
    Client,
    /// An explicit server sound packet.
    Packet,
}

/// What one voiced action is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoSubject {
    Cell([i32; 3]),
    Actor(i64),
    /// Actor sound with an exact position fallback for packets without an actor ID.
    ActorAt {
        unique_id: i64,
        position: [u32; 3],
    },
}

/// Matches named actors by ID and anonymous actor sounds by exact position.
fn same_subject(left: EchoSubject, right: EchoSubject) -> bool {
    match (left, right) {
        (EchoSubject::Actor(id), EchoSubject::ActorAt { unique_id, .. })
        | (EchoSubject::ActorAt { unique_id, .. }, EchoSubject::Actor(id)) => {
            id != -1 && id == unique_id
        }
        (
            EchoSubject::ActorAt {
                unique_id: left_id,
                position: left_position,
            },
            EchoSubject::ActorAt {
                unique_id: right_id,
                position: right_position,
            },
        ) => {
            if left_id != -1 && right_id != -1 {
                left_id == right_id
            } else {
                left_position == right_position
            }
        }
        _ => left == right,
    }
}

struct Echo {
    event: Box<str>,
    subject: EchoSubject,
    origin: EchoOrigin,
    at: f64,
}

const MAX_ECHOES: usize = 64;

#[derive(Default)]
pub struct EchoLedger {
    echoes: Vec<Echo>,
}

impl EchoLedger {
    /// Whether a sound should play: false, consuming the match, when the other origin voiced the
    /// same event for the same subject within `window` seconds.
    pub fn admit(
        &mut self,
        origin: EchoOrigin,
        event: &str,
        subject: EchoSubject,
        window: f64,
        now: f64,
    ) -> bool {
        self.echoes.retain(|echo| now - echo.at <= window.max(1.0));
        if let Some(index) = self.echoes.iter().position(|echo| {
            echo.origin != origin
                && same_subject(echo.subject, subject)
                && &*echo.event == event
                && now - echo.at <= window
        }) {
            self.echoes.remove(index);
            return false;
        }
        if self.echoes.len() >= MAX_ECHOES {
            self.echoes.remove(0);
        }
        self.echoes.push(Echo {
            event: event.into(),
            subject,
            origin,
            at: now,
        });
        true
    }

    /// [`Self::admit`] for a level sound event, which comes from the server or, for
    /// [`EchoOrigin::Client`], from the actors the client simulates.
    pub fn admit_level(&mut self, origin: EchoOrigin, level: &LevelAudioEvent, now: f64) -> bool {
        let name = level.sound_event.as_ref();
        let (subject, window) = if origin == EchoOrigin::Client || is_rocket_launch(level) {
            (launch_subject(level), ACTOR_ECHO_SECONDS)
        } else if ECHOED_BLOCK_EVENTS.contains(&name) {
            let cell = level.position.map(|axis| axis.floor() as i32);
            (EchoSubject::Cell(cell), BLOCK_ECHO_SECONDS)
        } else if ECHOED_ACTOR_EVENTS.contains(&name) {
            let actor = EchoSubject::Actor(level.actor_unique_id);
            (actor, ACTOR_ECHO_SECONDS)
        } else {
            return true;
        };
        self.admit(origin, name, subject, window, now)
    }

    pub fn clear(&mut self) {
        self.echoes.clear();
    }
}

fn is_rocket_launch(level: &LevelAudioEvent) -> bool {
    level.sound_event.as_ref() == client_world::ROCKET_LAUNCH_EVENT
        && (level.actor_identifier.is_empty()
            || NativeEntityClass::FireworksRocket
                .identifier()
                .is_some_and(|identifier| level.actor_identifier.as_ref() == identifier))
}

/// Keeps launch echoes tied to a named actor, or exact coordinates for anonymous packets.
fn launch_subject(level: &LevelAudioEvent) -> EchoSubject {
    EchoSubject::ActorAt {
        unique_id: level.actor_unique_id,
        position: level
            .position
            .map(|axis| if axis == 0.0 { 0 } else { axis.to_bits() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A 3-block class-wide window swallowed nearby placements, breaks and other actors' hurts.
    #[test]
    fn only_the_other_origins_copy_of_one_action_is_suppressed() {
        let mut ledger = EchoLedger::default();
        let (client, packet) = (EchoOrigin::Client, EchoOrigin::Packet);
        let cell = |x| EchoSubject::Cell([x, 64, 0]);
        assert!(ledger.admit(packet, "break", cell(0), 0.6, 0.0));
        assert!(
            ledger.admit(packet, "break", cell(1), 0.6, 0.1),
            "adjacent cell"
        );
        assert!(
            ledger.admit(packet, "break", cell(0), 0.6, 0.2),
            "server repeat"
        );
        assert!(ledger.admit(client, "place", cell(5), 0.6, 0.3));
        assert!(!ledger.admit(packet, "place", cell(5), 0.6, 0.4), "echo");
        assert!(
            ledger.admit(packet, "place", cell(5), 0.6, 0.5),
            "echo consumed"
        );
        assert!(ledger.admit(client, "hurt", EchoSubject::Actor(1), 0.4, 0.5));
        assert!(ledger.admit(packet, "hurt", EchoSubject::Actor(2), 0.4, 0.6));
        assert!(ledger.admit(client, "hurt", EchoSubject::Actor(3), 0.4, 1.0));
        assert!(
            ledger.admit(packet, "hurt", EchoSubject::Actor(3), 0.4, 1.5),
            "expired"
        );
    }

    fn launch(actor_identifier: &str, actor_unique_id: i64) -> LevelAudioEvent {
        LevelAudioEvent {
            sound_event: client_world::ROCKET_LAUNCH_EVENT.into(),
            position: [1.0, 2.0, 3.0],
            data: -1,
            actor_identifier: actor_identifier.into(),
            is_baby: false,
            is_global: false,
            actor_unique_id,
            fire_at_position: None,
        }
    }

    #[test]
    fn rocket_launch_audio_pairs_client_and_packet_without_suppressing_packet_repeats() {
        let mut ledger = EchoLedger::default();
        let (client, packet) = (EchoOrigin::Client, EchoOrigin::Packet);
        let mut rocket = launch("minecraft:fireworks_rocket", 17);
        let actor = EchoSubject::Actor(17);
        assert!(ledger.admit(client, "launch", actor, ACTOR_ECHO_SECONDS, 0.0));
        assert!(
            !ledger.admit_level(packet, &rocket, 0.0),
            "the packet copy must not replay the actor cue"
        );
        assert!(
            ledger.admit_level(packet, &rocket, 0.0),
            "the consumed echo must preserve packet repeats"
        );
        assert!(
            !ledger.admit(client, "launch", actor, ACTOR_ECHO_SECONDS, 0.0),
            "packet-first delivery also pairs"
        );
        rocket.actor_unique_id = 18;
        assert!(ledger.admit_level(packet, &rocket, 0.0));
        assert!(ledger.admit_level(packet, &rocket, 0.0));
    }

    #[test]
    fn rocket_launch_audio_pairs_anonymous_packets_at_exact_positions_in_either_order() {
        for packet_first in [false, true] {
            let mut ledger = EchoLedger::default();
            let own = (EchoOrigin::Client, launch("", 17));
            let sent = (EchoOrigin::Packet, launch("", -1));
            let mut nearby = sent.1.clone();
            nearby.position[0] += 0.125;
            assert!(ledger.admit_level(EchoOrigin::Packet, &nearby, 0.0));
            let (first, second) = if packet_first {
                (&sent, &own)
            } else {
                (&own, &sent)
            };
            assert!(ledger.admit_level(first.0, &first.1, 0.0));
            assert!(!ledger.admit_level(second.0, &second.1, 0.0));
            assert!(ledger.admit_level(sent.0, &sent.1, 0.0));
            assert!(ledger.admit_level(sent.0, &sent.1, 0.0));
        }
    }

    #[test]
    fn server_copies_of_breaks_and_wounds_stay_silent_and_other_events_play() {
        let level = |event: &str| LevelAudioEvent {
            sound_event: event.into(),
            position: [1.5, 64.5, -0.5],
            ..launch("", 9)
        };
        let mut ledger = EchoLedger::default();
        let cell = EchoSubject::Cell([1, 64, -1]);
        for (event, subject) in [("break", cell), ("hurt", EchoSubject::Actor(9))] {
            assert!(ledger.admit(EchoOrigin::Client, event, subject, 0.4, 0.0));
            assert!(!ledger.admit_level(EchoOrigin::Packet, &level(event), 0.1));
            assert!(ledger.admit_level(EchoOrigin::Packet, &level(event), 0.1));
        }
        for _ in 0..2 {
            assert!(ledger.admit_level(EchoOrigin::Packet, &level("place"), 0.1));
        }
    }
}
