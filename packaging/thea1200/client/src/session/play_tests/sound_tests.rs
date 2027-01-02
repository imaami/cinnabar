//! What a player hears of their own deeds, and of what the server tells.

use super::*;
use assets::SoundEventTables;
use protocol::{
    ActorStatusEvent, ActorStatusKind, AudioEvent, LevelAudioEvent, LevelParticleEvent,
    ParticleEvent, StopAudioEvent,
};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// The block at [`WEST_FLOOR`].
const AIMED: [i32; 3] = [6, 0, 8];

/// Tables in which every sound is called like what makes it.
pub(super) static TABLES: LazyLock<SoundEventTables> = LazyLock::new(|| {
    let sets = |owners: &[&str], events: &[&str]| -> Value {
        let set = |owner: &&str| {
            let named = |event: &&str| (event.to_string(), json!(format!("{owner}.{event}")));
            let events: serde_json::Map<_, _> = events.iter().map(named).collect();
            (owner.to_string(), json!({"events": events}))
        };
        Value::Object(owners.iter().map(set).collect())
    };
    let blocks = ["stone", "sand", "dirt"];
    let player = [
        "attack.nodamage",
        "attack.strong",
        "death",
        "drink",
        "eat",
        "hurt",
        "splash",
        "swim",
    ];
    let sounds = json!({
        "block_sounds": sets(&blocks, &["break", "hit", "place"]),
        "interactive_sounds": {"block_sounds": sets(&blocks, &["step", "jump", "land"])},
        "entity_sounds": {"entities": sets(&["player", "cow"], &player)},
        "individual_event_sounds": {"events": {
            "burp": "burp", "chest.open": "chest.open", "drop.slot": "drop"}}
    });
    let materials = blocks.map(|block| (block.to_owned(), json!({"sound": block})));
    SoundEventTables::from_json(&sounds, &Value::Object(materials.into_iter().collect()))
});

impl Play {
    /// Takes the names of the sounds since the last call.
    fn heard(&mut self) -> Vec<Arc<str>> {
        std::mem::take(&mut self.sounds)
    }

    /// The server plays `event` of the player.
    fn hear_player(&mut self, event: &str) {
        self.hear_level("minecraft:player", PLAYER as i64, event, EYE, -1);
    }

    /// The server plays `event` at `position`.
    fn hear_server(&mut self, event: &str, position: [f32; 3], data: i32) {
        self.hear_level(":", -1, event, position, data);
    }

    fn hear_level(&mut self, actor: &str, id: i64, event: &str, position: [f32; 3], data: i32) {
        self.receive(WorldEvent::Audio(AudioEvent::Level(LevelAudioEvent {
            sound_event: event.into(),
            position,
            data,
            actor_identifier: actor.into(),
            is_baby: false,
            is_global: false,
            actor_unique_id: id,
            fire_at_position: None,
        })));
    }

    /// The server tells that the block called `name` broke at `cell`.
    fn hear_break(&mut self, cell: [i32; 3], name: &str) {
        let block = self.number(name);
        self.receive(WorldEvent::Particle(ParticleEvent::Level(
            LevelParticleEvent {
                event_id: 2001,
                position: middle(cell),
                data: block,
            },
        )));
    }

    fn hurt(&mut self, runtime_id: u64) {
        self.receive(WorldEvent::Actor(ActorEvent::Status(ActorStatusEvent {
            runtime_id,
            kind: ActorStatusKind::Hurt,
            data: 0,
        })));
    }

    /// Runs the part of a frame that follows what the server decides.
    fn follow_server(&mut self) {
        for control in self.world.stream.take_committed_controls() {
            self.world.apply_control(control, &self.net);
        }
    }

    /// What the server calls `name`.
    fn number(&self, name: &str) -> i32 {
        wire_id(&self.world.stream, name).unwrap() as i32
    }
}

fn middle(cell: [i32; 3]) -> [f32; 3] {
    cell.map(|axis| axis as f32 + 0.5)
}

fn count(heard: &[Arc<str>], name: &str) -> usize {
    heard.iter().filter(|heard| &***heard == name).count()
}

#[test]
fn a_block_breaks_with_its_own_sound_and_once() {
    let mut play = Play::new(PlayerGameMode::Creative);
    play.face(WEST_FLOOR);
    for (block, sound) in [("sand", "sand.break"), ("dirt", "dirt.break")] {
        let name = format!("minecraft:{block}");
        play.set_block(AIMED, &name);
        play.tick(10);
        play.heard();
        play.tap(Action::Attack);
        // The server tells everyone about it.
        play.hear_break(AIMED, &name);
        play.tick(1);
        assert_eq!(play.heard(), [sound.into()]);
    }
    // Someone else breaks another one.
    play.hear_break([9, 0, 11], "minecraft:sand");
    play.tick(1);
    assert_eq!(play.heard(), ["sand.break".into()]);
}

#[test]
fn digging_sounds_like_the_block_until_it_breaks() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.set_block(AIMED, "minecraft:dirt");
    play.face(WEST_FLOOR);
    play.heard();
    play.press(Action::Attack);
    let mut ticks: Vec<(u32, Arc<str>)> = Vec::new();
    for tick in 0..30 {
        play.tick(1);
        if tick % 5 == 0 && ticks.iter().all(|(_, sound)| &**sound != "dirt.break") {
            // The bundled server repeats the blows to the one who deals them.
            play.hear_server("hit", middle(AIMED), play.number("minecraft:dirt"));
        }
        ticks.extend(play.heard().into_iter().map(|sound| (tick, sound)));
    }
    let hits = ticks.iter().filter(|(_, sound)| &**sound == "dirt.hit");
    let hits: Vec<_> = hits.map(|(tick, _)| *tick).collect();
    assert!(hits.len() >= 4, "{ticks:?}");
    assert!(
        hits.windows(2).all(|pair| pair[1] - pair[0] == 4),
        "{ticks:?}"
    );
    let breaks = ticks.iter().filter(|(_, sound)| &**sound == "dirt.break");
    assert_eq!(breaks.count(), 1, "{ticks:?}");
    assert_eq!(ticks.len(), hits.len() + 1, "{ticks:?}");

    // Someone else digs elsewhere.
    play.release(Action::Attack);
    play.tick(1);
    play.heard();
    play.hear_server("hit", middle([9, 0, 11]), play.number("minecraft:sand"));
    play.tick(1);
    assert_eq!(play.heard(), ["sand.hit".into()]);
}

#[test]
fn steps_sound_like_the_ground() {
    for (block, step) in [("stone", "stone.step"), ("sand", "sand.step")] {
        let mut play = Play::new(PlayerGameMode::Survival);
        for z in 6..=12 {
            play.set_block([8, 0, z], &format!("minecraft:{block}"));
        }
        play.tick(20);
        play.heard();
        play.walk(true);
        play.tick(18);
        let heard = play.heard();
        assert!((1..=4).contains(&count(&heard, step)), "{heard:?}");
        assert_eq!(heard.len(), count(&heard, step), "{heard:?}");
        play.walk(false);
        play.tick(10);
        play.heard();
        play.tick(20);
        assert!(play.heard().is_empty());
    }
}

/// On the console several ticks may pass between two frames.
#[test]
fn slow_frames_lose_no_steps() {
    let steps = |ticks_per_frame: u32| {
        let mut play = Play::new(PlayerGameMode::Survival);
        play.walk(true);
        play.ticks_per_frame = ticks_per_frame;
        play.tick(18);
        play.hear();
        count(&play.heard(), "stone.step")
    };
    assert!(steps(1) > 0);
    assert_eq!(steps(1), steps(3));
}

#[test]
fn a_jump_sounds_like_the_ground_it_leaves_and_reaches() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.set_block([8, 0, 8], "minecraft:sand");
    play.heard();
    play.tap(Action::Jump);
    play.tick(20);
    assert_eq!(play.heard(), ["sand.jump".into(), "sand.land".into()]);
}

#[test]
fn only_a_blow_that_strikes_someone_sounds_at_once() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.spawn_someone();
    play.face(UP);
    play.heard();
    play.tap(Action::Attack);
    assert!(play.heard().is_empty());
    // That it struck nothing is up to the server.
    play.hear_player("attack.nodamage");
    play.tick(20);
    assert_eq!(play.heard(), ["player.attack.nodamage".into()]);

    play.face(SOMEONE_IN_VIEW);
    play.tap(Action::Attack);
    play.hear_player("attack.strong");
    play.tick(1);
    assert_eq!(play.heard(), ["player.attack.strong".into()]);
    play.hurt(SOMEONE);
    play.tick(1);
    assert_eq!(play.heard(), ["cow.hurt".into()]);
}

#[test]
fn a_hurt_or_dying_player_cries_out_once() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.heard();
    play.hurt(PLAYER);
    play.follow_server();
    play.hear_player("hurt");
    play.tick(1);
    assert_eq!(play.heard(), ["player.hurt".into()]);
    play.die();
    play.tick(1);
    assert_eq!(play.heard(), ["player.death".into()]);
}

#[test]
fn the_servers_sounds_are_heard() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.heard();
    play.hear_server("chest.open", middle([7, 1, 7]), -1);
    play.hear_server("place", middle([9, 1, 9]), play.number("minecraft:sand"));
    play.tick(1);
    assert_eq!(play.heard(), ["chest.open".into(), "sand.place".into()]);
    play.receive(WorldEvent::Audio(AudioEvent::Stop(StopAudioEvent {
        name: "chest.open".into(),
        stop_all_sounds: false,
        stop_music_legacy: false,
    })));
    let orders = play.world.hear(&TABLES, 0.0);
    assert!(
        matches!(&orders[..], [SoundOrder::Stop(name)] if &**name == "chest.open"),
        "{orders:?}"
    );
}

#[test]
fn a_meal_is_chewed_and_the_server_burps() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.set_hunger(10.0);
    play.face(UP);
    play.heard();
    play.press(Action::Use);
    play.tick(MEAL + 2);
    let heard = play.heard();
    assert!((5..=8).contains(&heard.len()), "{heard:?}");
    assert_eq!(count(&heard, "player.eat"), heard.len(), "{heard:?}");
    play.release(Action::Use);
    play.hear_server("burp", EYE, -1);
    play.tick(1);
    assert_eq!(play.heard(), ["burp".into()]);
}

#[test]
fn a_dropped_item_is_heard() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.give(&[(BREAD, 3)]);
    play.heard();
    play.drop_item = Some(false);
    play.tick(1);
    assert_eq!(play.heard(), ["drop".into()]);
}

#[test]
fn water_closes_over_a_diver_and_opens_again() {
    let Some(dir) = local_assets() else { return };
    let blocks = std::fs::read(dir.join(carriers::WORLD.output)).unwrap();
    let blocks = RuntimeAssets::decode(&blocks).unwrap();
    let mut play = Play::with(PlayerGameMode::Survival, blocks);
    play.heard();
    for (block, sound) in [
        ("minecraft:water", "ambient.underwater.enter"),
        ("minecraft:air", "ambient.underwater.exit"),
    ] {
        for y in 1..=4 {
            play.set_block([8, y, 8], block);
        }
        play.tick(4);
        let heard = play.heard();
        assert_eq!(count(&heard, sound), 1, "{heard:?}");
    }
}

#[test]
fn sounds_of_a_left_dimension_stay_behind() {
    let mut play = Play::new(PlayerGameMode::Survival);
    play.heard();
    play.hear_server("chest.open", middle([7, 1, 7]), -1);
    play.hear_break([9, 0, 11], "minecraft:sand");
    play.receive(WorldEvent::ChangeDimension(ChangeDimensionEvent {
        dimension: NETHER_DIMENSION_ID,
        position: EYE,
        respawn: false,
        loading_screen_id: None,
    }));
    play.hear();
    assert!(play.heard().is_empty());
}
