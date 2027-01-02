use super::*;
use assets::FloatRange;

/// An exposed warm surface near the listener.
fn rain_column(surface_y: i32) -> RainColumn {
    RainColumn {
        surface_y,
        temperature: 0.8,
        downfall: 0.4,
    }
}

/// Repeatable random numbers in `0.0..1.0`.
fn random() -> impl FnMut() -> f32 {
    let mut state = 7_u64;
    move || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) >> 40) as f32 / (1_u64 << 24) as f32
    }
}

#[test]
fn rain_emits_finite_positional_sounds_every_two_to_four_eligible_ticks() {
    let mut unit = random();
    let mut scheduler = RainSoundScheduler::default();
    let mut last = 0;
    let mut emitted = 0;
    for tick in 1..=200 {
        let request = scheduler.tick(1.0, [0.5, 1.6, 0.5], true, &mut unit, |_, _| {
            Some(rain_column(0))
        });
        if let Some(request) = request {
            assert!((2..=4).contains(&(tick - last)));
            assert_eq!(&*request.name, RAIN_SOUND);
            assert!(!request.looping);
            assert_eq!(request.volume, FloatRange::ONE);
            assert_eq!(request.pitch, FloatRange::ONE);
            let [x, y, z] = request.position.expect("positional rain");
            assert!((-9.0..10.0).contains(&x));
            assert!((-9.0..10.0).contains(&z));
            assert_eq!(y, 0.2);
            last = tick;
            emitted += 1;
        }
    }
    assert!(emitted >= 50);
}

#[test]
fn clear_unloaded_dry_snowy_and_distant_surfaces_emit_no_rain() {
    let mut unit = random();
    let samples = [
        None,
        Some(RainColumn {
            downfall: 0.0,
            ..rain_column(0)
        }),
        Some(RainColumn {
            temperature: 0.0,
            ..rain_column(0)
        }),
        Some(rain_column(12)),
        Some(rain_column(-10)),
    ];
    for sample in samples {
        let mut scheduler = RainSoundScheduler::default();
        for _ in 0..20 {
            let request = scheduler.tick(1.0, [0.0, 1.6, 0.0], true, &mut unit, |_, _| sample);
            assert!(request.is_none(), "{sample:?}");
        }
    }
    for level in [0.0, -1.0, 0.09, f32::NAN] {
        let mut scheduler = RainSoundScheduler::default();
        let mut lookups = 0;
        for _ in 0..20 {
            let request = scheduler.tick(level, [0.0; 3], true, &mut unit, |_, _| {
                lookups += 1;
                Some(rain_column(0))
            });
            assert!(request.is_none(), "{level}");
        }
        assert_eq!(lookups, 0);
    }
}

#[test]
fn graphics_density_does_not_reduce_the_request_volume() {
    for fancy in [false, true] {
        let mut unit = random();
        let mut scheduler = RainSoundScheduler::default();
        let mut lookups = 0;
        let first = scheduler.tick(0.5, [0.0; 3], fancy, &mut unit, |_, _| {
            lookups += 1;
            Some(rain_column(0))
        });
        assert!(first.is_none());
        assert_eq!(lookups, if fancy { 25 } else { 6 });
        let request = (0..3)
            .find_map(|_| {
                scheduler.tick(0.5, [0.0; 3], fancy, &mut unit, |_, _| Some(rain_column(0)))
            })
            .expect("rain by fourth eligible tick");
        assert_eq!(request.volume.min, 0.5);
        assert_eq!(request.volume.max, 0.5);
    }
}

#[test]
fn sampled_rain_coverage_and_shelter_scale_volume_and_pitch() {
    for (height, gain, pitch) in [(0, 1.0, 1.0), (4, 0.62, 0.5), (10, 0.05, 0.5)] {
        let mut unit = random();
        let mut scheduler = RainSoundScheduler::default();
        let request = (0..4)
            .find_map(|_| {
                let mut trial = 0;
                scheduler.tick(1.0, [0.0; 3], true, &mut unit, |_, _| {
                    trial += 1;
                    (trial % 2 == 1).then(|| rain_column(height))
                })
            })
            .expect("rain by fourth eligible tick");
        assert!((request.volume.min - gain * 0.5).abs() < 1e-6);
        assert_eq!(request.volume.min, request.volume.max);
        assert_eq!(request.pitch.min, pitch);
        assert_eq!(request.pitch.min, request.pitch.max);
    }
}

#[test]
fn ineligible_ticks_preserve_the_pending_emission() {
    let mut unit = random();
    let mut scheduler = RainSoundScheduler::default();
    let mut heard = false;
    for _ in 0..4 {
        heard |= scheduler
            .tick(1.0, [0.0; 3], true, &mut unit, |_, _| Some(rain_column(0)))
            .is_some();
        for _ in 0..100 {
            let dry = scheduler.tick(0.0, [0.0; 3], true, &mut unit, |_, _| None);
            assert!(dry.is_none());
        }
    }
    assert!(heard);
}
