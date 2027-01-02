//! The weather around the player: how hard it rains, what of it shows and how it sounds.

use crate::gles::sky::Storm;
use chunk_pipeline::WorldStream;
use particle_routing::{LightningBolts, PrecipitationCadence, weather_column};
use protocol::{
    OVERWORLD_DIMENSION_ID, WeatherChannel, WeatherUpdateEvent, WorldEnvironmentBootstrap,
};
use render_model::{
    BoltRecord, PRECIPITATION_LEVEL_PER_TICK, WeatherFog, approach_level, celestial,
    lightning_flash_level,
};
use simulation_clock::TICKS_PER_SECOND;
use sound_routing::{RainColumn, RainSoundScheduler, SoundRequest};

/// The real game listens to fewer drops too where its graphics are plain.
const FANCY_RAIN: bool = false;

/// How hard it rains and thunders, from 0 to 1.
#[derive(Clone, Copy)]
struct Levels {
    rain: f32,
    thunder: f32,
}

impl Levels {
    /// One tick closer to `target`.
    fn toward(self, target: Self) -> Self {
        let step = |level, target| approach_level(level, target, PRECIPITATION_LEVEL_PER_TICK);
        Self {
            rain: step(self.rain, target.rain),
            thunder: step(self.thunder, target.thunder),
        }
    }
}

/// What the server makes of the weather, tick by tick. Only the Overworld has any.
pub struct Weather {
    target: Levels,
    /// At the tick before the last one and at the last one.
    levels: [Levels; 2],
    /// Where the levels belong. Who comes from elsewhere finds the weather as it is.
    dimension: Option<i32>,
    haze: WeatherFog,
    ticks: u64,
    falling: Option<PrecipitationCadence>,
    splashes: Vec<[f32; 3]>,
    bolts: LightningBolts,
    ribbons: Vec<BoltRecord>,
    /// The tick in which lightning struck last.
    struck: Option<u64>,
    patter: RainSoundScheduler,
    /// The ticks that the player heard no rain of yet.
    unheard: u32,
}

impl Weather {
    pub fn new(environment: &WorldEnvironmentBootstrap) -> Self {
        let target = Levels {
            rain: environment.rain_level,
            thunder: environment.lightning_level,
        };
        Self {
            target,
            levels: [target; 2],
            dimension: None,
            haze: WeatherFog::default(),
            ticks: 0,
            falling: None,
            splashes: Vec::new(),
            bolts: LightningBolts::default(),
            ribbons: Vec::new(),
            struck: None,
            patter: RainSoundScheduler::default(),
            unheard: 0,
        }
    }

    /// Takes note of what the server says. The weather changes over the next seconds.
    pub fn change(&mut self, update: &WeatherUpdateEvent) {
        match update.channel {
            WeatherChannel::Rain => self.target.rain = update.level,
            WeatherChannel::Lightning => self.target.thunder = update.level,
        }
    }

    /// Lets one tick pass for a player in `stream` whose eye is at `eye`.
    pub fn tick(&mut self, stream: &WorldStream, eye: [f32; 3]) {
        self.ticks += 1;
        self.unheard += 1;
        let dimension = stream.current_dimension();
        if self.dimension.replace(dimension) != Some(dimension) {
            self.levels = [self.target; 2];
        }
        let last = self.levels[1];
        self.levels = [last, last.toward(self.target)];
        let rain = self.rain();
        if rain > 0.0 {
            let falling = self.falling.get_or_insert_default();
            falling.advance(stream, eye, rain, self.ticks);
            self.splashes.extend_from_slice(falling.splashes());
            self.haze
                .set_precipitation_count(Some(falling.wet_samples()));
        } else {
            self.falling = None;
        }
        self.haze.tick(last.rain, dimension);
        if self.bolts.show(stream, &mut self.ribbons) {
            self.struck = Some(self.ticks);
        }
    }

    /// How hard it rains or snows on the player's world.
    pub fn rain(&self) -> f32 {
        match self.dimension {
            Some(OVERWORLD_DIMENSION_ID) => self.levels[1].rain,
            _ => 0.0,
        }
    }

    /// How the world looks `partial` of the way from the last tick to the next one.
    pub fn storm(&self, partial: f32) -> Storm {
        if self.dimension != Some(OVERWORLD_DIMENSION_ID) {
            return Storm::default();
        }
        let [before, now] = self.levels;
        Storm {
            rain: celestial::lerp(before.rain, now.rain, partial),
            thunder: celestial::lerp(before.thunder, now.thunder, partial),
            haze: self.haze.level(OVERWORLD_DIMENSION_ID),
            flash: self.struck.map_or(0.0, |struck| {
                let ticks = (self.ticks - struck) as f32 + partial;
                lightning_flash_level(ticks / TICKS_PER_SECOND as f32)
            }),
        }
    }

    /// The rain and the snow around the player.
    pub fn falling(&self) -> Option<&PrecipitationCadence> {
        self.falling.as_ref()
    }

    /// What shows of lightning.
    pub fn bolts(&self) -> &[BoltRecord] {
        &self.ribbons
    }

    /// Takes the places where rain splashed on the ground since the last call.
    pub fn take_splashes(&mut self) -> Vec<[f32; 3]> {
        std::mem::take(&mut self.splashes)
    }

    /// Takes what the rain since the last call sounds like at `ear`. `roll` draws numbers from 0
    /// to 1.
    pub fn take_sounds(
        &mut self,
        stream: &WorldStream,
        ear: [f32; 3],
        mut roll: impl FnMut() -> f32,
    ) -> Vec<SoundRequest> {
        let (rain, ticks) = (self.rain(), std::mem::take(&mut self.unheard));
        let column = |x, z| {
            weather_column(stream, x, z).map(|column| RainColumn {
                surface_y: column.surface_y,
                temperature: column.temperature,
                downfall: column.downfall,
            })
        };
        let sounds = (0..ticks).filter_map(|_| {
            let patter = &mut self.patter;
            patter.tick(rain, ear, FANCY_RAIN, &mut roll, column)
        });
        sounds.collect()
    }
}
