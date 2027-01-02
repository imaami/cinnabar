//! Rain, snow and lightning of the live world: where they fall and what of them shows.

use std::collections::HashSet;

use chunk_pipeline::WorldStream;
use render_model::{
    BoltRecord, ColumnSample, ColumnSampler, OcclusionGrid, PRECIPITATION_SAMPLE_OFFSETS,
    PRECIPITATION_TICKS_PER_SECOND, PrecipitationMix, PrecipitationSim, average_precipitation,
    lightning_bolt_segments, pick_rain_splashes, push_bolt_records,
};
use world::weather::{Precipitation, classify_precipitation, precipitation_eligible};

/// Occlusion columns re-sampled per tick; the whole grid refreshes about every 0.8 s.
const OCCLUSION_REFRESH_PER_TICK: usize = 256;
/// Most simulation ticks replayed after a stall.
const MAX_CATCH_UP_TICKS: u64 = 10;
const PRECIPITATION_SEED: u64 = 0x5241_494e;
/// Ticks a bolt stays drawn after it spawns; needs native measurement.
const BOLT_VISIBLE_TICKS: u32 = 8;

/// The surface of a loaded column and the climate there.
pub fn weather_column(stream: &WorldStream, x: i32, z: i32) -> Option<ColumnSample> {
    let top = stream.top_non_air_block_y(x, z)?;
    let (temperature, downfall) =
        biome_climate(stream, [x as f32 + 0.5, top as f32 + 0.5, z as f32 + 0.5])?;
    Some(ColumnSample {
        surface_y: top.saturating_add(1),
        temperature,
        downfall,
    })
}

/// Biome (temperature, downfall) at a block position, when its chunk and biome are known.
fn biome_climate(stream: &WorldStream, position: [f32; 3]) -> Option<(f32, f32)> {
    let id = stream.camera_biome_id(position)?;
    let rule = stream.authority().resolved_biome_tints().biome(id)?;
    Some((rule.temperature, rule.downfall))
}

struct StreamColumns<'a>(&'a WorldStream);

impl ColumnSampler for StreamColumns<'_> {
    fn sample(&mut self, x: i32, z: i32) -> Option<ColumnSample> {
        weather_column(self.0, x, z)
    }
}

/// The rain and snow around a camera: how they drift, what they land on and where rain splashes.
///
/// It exists only while precipitation shows: dropping it when the rain stops and building a fresh
/// one when it starts again equals resetting it every dry frame, without rebuilding its occlusion
/// grid and noise table each of those frames.
pub struct PrecipitationCadence {
    sim: PrecipitationSim,
    grid: OcclusionGrid,
    cursor: usize,
    last_tick: Option<u64>,
    mix: PrecipitationMix,
    wet_samples: usize,
    splashes: Vec<[f32; 3]>,
}

impl Default for PrecipitationCadence {
    fn default() -> Self {
        Self {
            sim: PrecipitationSim::new(PRECIPITATION_SEED),
            grid: OcclusionGrid::default(),
            cursor: 0,
            last_tick: None,
            mix: PrecipitationMix::default(),
            wet_samples: 0,
            splashes: Vec::new(),
        }
    }
}

impl PrecipitationCadence {
    /// Catches up with `tick` of the caller's clock in rain of `level` around `camera`. Returns
    /// whether a tick passed, after which the other observations are new.
    pub fn advance(
        &mut self,
        stream: &WorldStream,
        camera: [f32; 3],
        level: f32,
        tick: u64,
    ) -> bool {
        let pending = self
            .last_tick
            .map_or(1, |last| tick.saturating_sub(last).min(MAX_CATCH_UP_TICKS));
        if pending == 0 {
            return false;
        }
        self.last_tick = Some(tick);
        let feet = camera.map(f32::floor);
        let samples = PRECIPITATION_SAMPLE_OFFSETS.map(|offset| {
            let position = [
                feet[0] + offset[0] as f32,
                feet[1] + offset[1] as f32,
                feet[2] + offset[2] as f32,
            ];
            biome_climate(stream, position)
                .map(|(temperature, downfall)| (temperature, downfall, position[1] as i32))
        });
        let climates = samples.iter().flatten();
        let wet = climates.filter(|&&(_, downfall, _)| precipitation_eligible(downfall));
        self.wet_samples = wet.count();
        let averaged = average_precipitation(&samples);
        self.mix = PrecipitationMix {
            rain: averaged.rain * level,
            snow: averaged.snow * level,
        };
        let weights = averaged.lattice_weights(level);
        for step in 0..pending {
            let seconds = (tick - (pending - 1 - step)) as f64 / PRECIPITATION_TICKS_PER_SECOND;
            self.sim.tick(weights, seconds as f32);
        }
        self.grid.update(
            OcclusionGrid::origin_for(camera),
            &mut StreamColumns(stream),
            &mut self.cursor,
            OCCLUSION_REFRESH_PER_TICK * pending as usize,
        );
        pick_rain_splashes(&self.grid, level, tick, &mut self.splashes);
        true
    }

    /// The drifting layers, for the frames between two ticks.
    #[must_use]
    pub fn sim(&self) -> &PrecipitationSim {
        &self.sim
    }

    /// What rain and snow land on.
    #[must_use]
    pub fn grid(&self) -> &OcclusionGrid {
        &self.grid
    }

    /// How much of it rains and snows around the camera.
    #[must_use]
    pub fn mix(&self) -> PrecipitationMix {
        self.mix
    }

    /// How many of the samples around the camera let it rain or snow, as
    /// [`render_model::WeatherFog`] counts them.
    #[must_use]
    pub fn wet_samples(&self) -> usize {
        self.wet_samples
    }

    /// Where rain splashed in the latest tick.
    #[must_use]
    pub fn splashes(&self) -> &[[f32; 3]] {
        &self.splashes
    }
}

/// The lightning bolts that a client already noticed.
#[derive(Default)]
pub struct LightningBolts {
    seen: HashSet<i64>,
}

impl LightningBolts {
    /// Replaces `ribbons` with what shows of the bolts in `stream`. Returns whether another one
    /// struck since the last call, which lights up the sky.
    pub fn show(&mut self, stream: &WorldStream, ribbons: &mut Vec<BoltRecord>) -> bool {
        ribbons.clear();
        let bolts = stream.authority().lightning_bolts();
        self.seen
            .retain(|id| bolts.iter().any(|bolt| bolt.unique_id == *id));
        let mut struck = false;
        for bolt in bolts {
            struck |= self.seen.insert(bolt.unique_id);
            if bolt.age_ticks >= BOLT_VISIBLE_TICKS {
                continue;
            }
            let intensity = if bolt.age_ticks % 2 == 0 { 1.0 } else { 0.6 };
            push_bolt_records(
                &lightning_bolt_segments(bolt.unique_id as u64, bolt.position),
                intensity,
                ribbons,
            );
        }
        struck
    }
}

/// The cell whose exposure to rain launches a riptide: the network position raised by the
/// whole body height, so a roof directly above the head does not cover the player.
fn exposed_cell(position: [f32; 3], body_height: f32) -> [f32; 3] {
    let [x, y, z] = position;
    [x, y + body_height, z].map(f32::floor)
}

/// Whether rain reaches the player for a riptide launch, using the loaded weather column.
/// `position` is the network position.
#[must_use]
pub fn in_rain(stream: &WorldStream, position: [f32; 3], body_height: f32, rain: f32) -> bool {
    if rain <= 0.2 || !rain.is_finite() || stream.current_dimension() != 0 {
        return false;
    }
    let point = exposed_cell(position, body_height);
    let Some(top) = stream.top_non_air_block_y(point[0] as i32, point[2] as i32) else {
        return false;
    };
    point[1] >= top.saturating_add(1) as f32
        && biome_climate(stream, point).is_some_and(|(temperature, downfall)| {
            classify_precipitation(temperature, downfall, point[1] as i32) == Precipitation::Rain
        })
}

#[cfg(test)]
mod tests;
