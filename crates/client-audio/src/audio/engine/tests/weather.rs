use super::*;
use crate::audio::voice::OUTPUT_RATE;
use sound_routing::{RAIN_SOUND, RainColumn, RainSoundScheduler};

#[test]
fn sustained_rain_overlaps_finite_faded_samples_and_clear_lets_them_expire() {
    let mut engine = engine(&[(RAIN_SOUND, "weather")]);
    engine.rng = 7;
    let frames = OUTPUT_RATE as usize * 2;
    let pcm = Arc::new(Pcm {
        channels: 1,
        rate: OUTPUT_RATE,
        samples: (0..frames)
            .map(|i| {
                let fade = i.min(frames - 1 - i).min(OUTPUT_RATE as usize / 4);
                (16000 * fade / (OUTPUT_RATE as usize / 4)) as i16
            })
            .collect::<Vec<_>>()
            .into(),
    });
    engine
        .bank
        .as_mut()
        .unwrap()
        .insert_test_pcm(&format!("sounds/{RAIN_SOUND}"), pcm);
    let settings = AudioSettings::default();
    let listener = Listener {
        position: [0.5, 1.6, 0.5],
        right: [1.0, 0.0, 0.0],
    };
    let (controller, mut mixer) = rodio::dynamic_mixer::mixer::<f32>(2, OUTPUT_RATE);
    let mut scheduler = RainSoundScheduler::default();
    let samples_per_tick = OUTPUT_RATE as usize * 2 / simulation_clock::TICKS_PER_SECOND as usize;
    let mut levels = Vec::new();
    for tick in 0..180 {
        let rain = if tick < 120 { 1.0 } else { 0.0 };
        let request = scheduler.tick(
            rain,
            listener.position,
            true,
            || engine.unit(),
            |_, _| {
                Some(RainColumn {
                    surface_y: 0,
                    temperature: 0.8,
                    downfall: 0.4,
                })
            },
        );
        if let Some(request) = request {
            engine.enqueue(request);
        }
        for source in engine.pump(
            Some(listener),
            1.0 / simulation_clock::TICKS_PER_SECOND as f32,
            &settings,
        ) {
            controller.add(source);
        }
        let energy = (&mut mixer)
            .take(samples_per_tick)
            .map(|sample| sample * sample)
            .sum::<f32>();
        levels.push((energy / samples_per_tick as f32).sqrt());
    }
    assert!(
        levels[40..120].iter().all(|rms| *rms > 0.1),
        "rain faded to silence: {:?}",
        &levels[40..120]
    );
    assert!(engine.stats.started > 1, "finite samples must overlap");
    assert!(
        levels[165..].iter().all(|rms| *rms == 0.0),
        "clear weather retained a rain loop"
    );
}
