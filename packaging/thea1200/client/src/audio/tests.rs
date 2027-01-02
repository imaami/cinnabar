use super::*;
use crate::screens::tests::local_assets;
use test_time::eventually;

/// The mixer with the made-up sounds, which need no files.
fn mixer() -> SoundMixer {
    let mut mixer = SoundMixer::load(None);
    eventually("the sounds to load", || mixer.library.loaded().is_some());
    mixer
}

fn at(name: &str, x: f32) -> SoundRequest {
    SoundRequest::new(name).at([x, 0.0, 0.0])
}

/// Starts `request` and waits until it plays.
fn play(mixer: &mut SoundMixer, request: &SoundRequest) {
    mixer.start(request);
    let now = Instant::now();
    eventually("the sound to start", || {
        mixer.start_loaded(now);
        mixer.waiting.is_empty()
    });
}

fn playing(mixer: &SoundMixer) -> Vec<&str> {
    mixer
        .voices
        .iter()
        .map(|voice| &*voice.sound.name)
        .collect()
}

#[test]
fn sounds_play_to_their_end() {
    let mut mixer = mixer();
    assert!(mixer.mix().iter().all(|sample| *sample == 0));
    play(&mut mixer, &SoundRequest::new("break"));
    assert!(mixer.mix().iter().any(|sample| *sample != 0));
    let parts = (0..100).take_while(|_| {
        mixer.mix();
        !mixer.voices.is_empty()
    });
    // 95 ms in parts of 512 frames.
    assert_eq!(parts.count(), 7);
}

#[test]
fn sounds_far_away_or_without_a_definition_do_not_start() {
    let mut mixer = mixer();
    for request in [at("break", 17.0), at("missing", 0.0)] {
        mixer.start(&request);
        assert!(mixer.waiting.is_empty(), "{request:?}");
    }
    // A louder one carries further, and what a menu plays is everywhere.
    for request in [at("break", 17.0).scaled(2.0, 1.0), at(UI_CLICK, 900.0)] {
        play(&mut mixer, &request);
    }
    assert_eq!(playing(&mixer), ["break", UI_CLICK]);
}

#[test]
fn a_sound_that_loads_for_too_long_is_not_played_late() {
    let (library, answer) = (stand_in::library(), channel::<()>());
    let mut mixer = SoundMixer::with(move || (library, SoundFiles::MadeUp));
    eventually("the sounds to load", || mixer.library.loaded().is_some());
    // A reader that never answers.
    let (wanted, _asked) = channel();
    let (_answer, loaded) = channel();
    mixer.clips = Clips::new(wanted, loaded);
    drop(answer);
    mixer.start(&SoundRequest::new("break"));
    let start = Instant::now();
    mixer.start_loaded(start);
    mixer.start_loaded(start + MAX_WAIT);
    assert_eq!(mixer.waiting.len(), 1);
    mixer.start_loaded(start + MAX_WAIT + Duration::from_millis(1));
    assert!(mixer.waiting.is_empty() && mixer.voices.is_empty());
}

#[test]
fn the_least_of_too_many_sounds_gives_way() {
    let mut mixer = mixer();
    play(&mut mixer, &at("step", 8.0));
    for _ in 1..MAX_VOICES {
        play(&mut mixer, &at("break", 2.0));
    }
    // Fainter than all others.
    play(&mut mixer, &at("splash", 12.0));
    assert!(!playing(&mixer).contains(&"splash"));
    play(&mut mixer, &at("splash", 4.0));
    assert!(playing(&mixer).contains(&"splash"));
    assert!(!playing(&mixer).contains(&"step"));
    assert_eq!(mixer.voices.len(), MAX_VOICES);
    // A menu is always heard.
    play(&mut mixer, &SoundRequest::new(UI_CLICK).scaled(0.01, 1.0));
    assert!(playing(&mixer).contains(&UI_CLICK));
}

#[test]
fn orders_stop_sounds_and_a_left_world_falls_silent() {
    let mut mixer = mixer();
    for name in ["break", "step", "splash", UI_CLICK] {
        mixer.follow(&SoundOrder::Start(SoundRequest::new(name)));
    }
    let now = Instant::now();
    eventually("the sounds to start", || {
        mixer.start_loaded(now);
        mixer.waiting.is_empty()
    });
    mixer.follow(&SoundOrder::Stop("step".into()));
    assert_eq!(playing(&mixer).len(), 3);
    assert!(!playing(&mixer).contains(&"step"));
    mixer.start(&SoundRequest::new("gulp"));
    mixer.leave_world();
    assert!(mixer.waiting.is_empty());
    assert_eq!(playing(&mixer), [UI_CLICK]);
    mixer.follow(&SoundOrder::StopAll);
    assert!(mixer.voices.is_empty());
}

#[test]
fn rolls_cover_the_range_without_its_end() {
    let mut mixer = mixer();
    let rolls: Vec<_> = (0..1_000).map(|_| mixer.roll()).collect();
    assert!(rolls.iter().all(|roll| (0.0..1.0).contains(roll)));
    for tenth in 0..10 {
        let tenth = tenth as f32 / 10.0;
        assert!(rolls.iter().any(|roll| (tenth..tenth + 0.1).contains(roll)));
    }
}

/// Minecraft's own files, for what players hear most.
#[test]
fn common_events_have_a_real_sound_to_play() {
    let Some(dir) = local_assets() else { return };
    let (library, mut files) = match library::open(&dir) {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("skipping common_events_have_a_real_sound_to_play: missing {error:#}");
            return;
        }
    };
    let tables = &library.tables;
    let player = assets::facts::VanillaEntity::Player.identifier();
    let material = |block: &str| tables.material_of(&format!("minecraft:{block}"));
    let mut names = vec![UI_CLICK.to_owned()];
    for block in ["stone", "grass_block", "oak_planks", "sand", "glass"] {
        let material = material(block).expect(block);
        for event in ["break", "hit", "place"] {
            names.push(tables.block(material, event).expect(event).sound.into());
        }
        for event in ["step", "land"] {
            let route = tables.interactive(player, event, material);
            names.push(route.expect(event).sound.into());
        }
    }
    for event in ["hurt", "eat", "drink", "splash", "attack.strong"] {
        names.push(
            tables
                .entity(player, event, None)
                .expect(event)
                .sound
                .into(),
        );
    }
    for event in ["chest.open", "burp", "pop", "levelup", "drop.slot"] {
        names.push(tables.individual(event).expect(event).sound.clone().into());
    }
    for name in names {
        let definition = library.definitions.lookup(&name).expect(&name);
        for file in &definition.alternatives {
            let clip = files.read(&file.name).expect(&file.name);
            assert!(clip.frames() > 0, "{}", file.name);
        }
    }
}
