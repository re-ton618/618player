//! The visualizer's ear: what the output played lately
//! ([`crate::audio::tap`]) as a picture to draw ([`Picture`]), a step at a
//! time. A window of the sound goes through an FFT into [`BANDS`] bands
//! spaced evenly in pitch, from [`LOWEST_HZ`] to [`HIGHEST_HZ`]; each band
//! rises fast and falls slowly, under a peak that holds a moment and then
//! drops. Besides, the newest of the sound as a waveform ([`WAVE`]
//! points), a clock that runs faster the louder ([`Picture::drift`]), the
//! spectrum's last couple of seconds ([`Picture::history`]), and the
//! sound's every sudden rise as a gust on a field ([`Picture::gusts`]),
//! heard in the newest frames themselves so that none shows late: what the
//! styles ([`Style`]) draw. UI-free, so its numbers are tested here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use crate::audio::tap;

/// The bands drawn: a multiple of 4, as a shader takes them in `vec4f`s.
pub(crate) const BANDS: usize = 64;
/// The frames each step looks at: about 85 ms at 48 kHz, which resolves
/// the bass into bands of their own.
pub(crate) const WINDOW: usize = tap::CAPACITY;
const LOWEST_HZ: f32 = 30.0;
const HIGHEST_HZ: f32 = 16_000.0;
/// A band's loudness, in dB of full scale, that is drawn empty and full.
const FLOOR_DB: f32 = -70.0;
const CEILING_DB: f32 = -10.0;
/// Music has less in the highs: each octave above 1 kHz is lifted by this
/// much (and below it lowered), so that the bands share the height.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// The whole sound's loudness drawn empty and full.
const LEVEL_FLOOR_DB: f32 = -50.0;
const LEVEL_CEILING_DB: f32 = -6.0;
/// How fast a band follows what it hears, rising and falling.
const ATTACK_SECONDS: f32 = 0.025;
const RELEASE_SECONDS: f32 = 0.16;
/// A peak stays this long, then falls this much of the height a second.
const PEAK_HOLD_SECONDS: f32 = 0.45;
const PEAK_FALL_PER_SECOND: f32 = 0.8;
/// Below this a value is nothing: the picture comes to rest.
const REST: f32 = 0.002;
/// The edges of the bass and of the treble, between them the mids.
const BASS_HZ: f32 = 250.0;
const TREBLE_HZ: f32 = 2_000.0;
/// The waveform's points: a multiple of 4, as a shader takes them in
/// `vec4f`s.
pub(crate) const WAVE: usize = 128;
/// The frames the waveform spans, about 21 ms at 48 kHz: a bass note's
/// cycle or two. Each point is the mean of its share of them.
const WAVE_SPAN: usize = 1024;
/// How far before the newest span the waveform looks for where the sound
/// (smoothed this much) rises through zero, to start there: a steady tone
/// stands still.
const TRIGGER_SEARCH: usize = 1024;
const TRIGGER_SMOOTHING: f32 = 0.05;
/// A quiet waveform is lifted until its loudest reaches this, at most this
/// many times; the lift grows back this slowly after a loud moment.
const WAVE_TARGET: f32 = 0.85;
const MOST_WAVE_GAIN: f32 = 4.0;
const WAVE_GAIN_RISE_SECONDS: f32 = 0.6;
/// How fast the drift runs in silence, and how much faster at full level.
const DRIFT_QUIET: f32 = 0.25;
const DRIFT_LOUD: f32 = 1.5;
/// The spectrum's past: [`COLUMNS`] columns (each the louder of two
/// bands), a row kept every [`ROW_SECONDS`], the newest [`ROWS`] of them.
pub(crate) const COLUMNS: usize = BANDS / 2;
pub(crate) const ROWS: usize = 64;
pub(crate) const HISTORY: usize = COLUMNS * ROWS;
const ROW_SECONDS: f32 = 0.03;
/// In silence the past fades this fast, so that it comes to rest too.
const HISTORY_FADE_SECONDS: f32 = 0.25;
/// The gusts kept at once, each this long: by when what it turned has
/// settled.
pub(crate) const GUSTS: usize = 12;
const GUST_SECONDS: f32 = 1.2;
/// The sound's loudness is taken a block of this long at a time, two ways
/// ([`Ear`]): as it is, over this many blocks (a bass note's cycle), and
/// its edge (frame to frame, which the highs carry: a clap, a hat, a horn's
/// attack that the drums would hide), over this many. Below this many dB
/// of full scale either is as good as silent.
const BLOCK_SECONDS: f32 = 0.005;
const SMOOTHED: [usize; 2] = [4, 2];
const QUIETEST_DB: [f32; 2] = [-50.0, -68.0];
/// A gust lands when either rises this many dB over what it was in the
/// blocks before ([`BEFORE`] of them, but for the last), at its strongest
/// for a rise of this many. It is this long landing, as strong as the rise
/// gets to be by then; the next lands no sooner than this after it began.
const GUST_RISE_DB: [f32; 2] = [5.0, 5.0];
const GUST_FULL_RISE_DB: [f32; 2] = [20.0, 18.0];
const BEFORE: usize = 12;
const GUST_LANDING_SECONDS: f32 = 0.04;
const GUST_APART_SECONDS: f32 = 0.09;
/// The least strength a gust has.
const GUST_LEAST: f32 = 0.2;
/// Which way a gust blows, in radians up from the right, and how far
/// either side of it: most from the right, leftward; this share of them
/// from the bottom left.
const GUST_LEFTWARD: (f32, f32) = (std::f32::consts::PI, 0.35);
const GUST_UPWARD: (f32, f32) = (0.7, 0.3);
const GUST_UPWARD_SHARE: f32 = 0.3;
/// The loudness that is nothing and full to [`Picture::loud`], in dB of
/// full scale, and how fast it falls.
const LOUD_FLOOR_DB: f32 = -40.0;
const LOUD_CEILING_DB: f32 = -6.0;
const LOUD_FALL_SECONDS: f32 = 0.1;
/// Sound without a beat for this long lands a faint gust anyway.
const GUST_LULL_SECONDS: f32 = 1.2;
/// How slowly the air follows how loud it is.
const AIR_SECONDS: f32 = 1.5;

const _: () = assert!(WAVE_SPAN + TRIGGER_SEARCH <= WINDOW);
const _: () = assert!(WAVE_SPAN.is_multiple_of(WAVE) && WAVE.is_multiple_of(4));

/// What is drawn: each band's height and its peak's, 0 to 1, low to high;
/// and the energy of the bass, the mids, the treble and the whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Picture {
    pub(crate) bands: [f32; BANDS],
    pub(crate) peaks: [f32; BANDS],
    pub(crate) energy: [f32; 4],
    /// The newest of the sound, -1 to 1, oldest first, from where it rises
    /// through zero.
    pub(crate) wave: [f32; WAVE],
    /// Seconds that run faster the louder: what moves with the music.
    pub(crate) drift: f32,
    /// The spectrum's past, 0 to 1: [`ROWS`] rows of [`COLUMNS`], the
    /// newest first.
    pub(crate) history: [f32; HISTORY],
    /// How far, 0 to 1, toward keeping the next row: drawn, the past
    /// scrolls smoothly between them.
    pub(crate) scroll: f32,
    /// The rows kept so far, wrapping: where a row is among them.
    pub(crate) rows: u32,
    /// The sound's sudden rises lately, for a field they blow on: which way
    /// each blows (radians up from the right), how strong it is (0 to 1; 0
    /// is no gust), a number of its own to tell where it falls, and how
    /// long ago it landed, in seconds.
    pub(crate) gusts: [[f32; 4]; GUSTS],
    /// Seconds of sound, at the one pace: what moves however loud it is.
    pub(crate) clock: f32,
    /// How loud it has been lately, 0 to 1: beats do not show in it.
    pub(crate) air: f32,
    /// How loud it is this moment, 0 to 1: up at once, down fast.
    pub(crate) loud: f32,
}

impl Default for Picture {
    fn default() -> Self {
        Self {
            bands: [0.0; BANDS],
            peaks: [0.0; BANDS],
            energy: [0.0; 4],
            wave: [0.0; WAVE],
            drift: 0.0,
            history: [0.0; HISTORY],
            scroll: 0.0,
            rows: 0,
            gusts: [[0.0; 4]; GUSTS],
            clock: 0.0,
            air: 0.0,
            loud: 0.0,
        }
    }
}

impl Picture {
    /// Nothing moves: drawing it again would draw the same.
    pub(crate) fn at_rest(&self) -> bool {
        self.bands
            .iter()
            .chain(&self.peaks)
            .chain(&self.energy)
            .chain(&self.wave)
            .chain(&self.history)
            .chain(self.gusts.iter().map(|gust| &gust[1]))
            .chain([&self.air, &self.loud])
            .all(|&value| value == 0.0)
    }

    /// Column `column` of the past now: the louder of its two bands.
    pub(crate) fn live(&self, column: usize) -> f32 {
        self.bands[2 * column].max(self.bands[2 * column + 1])
    }

    /// Column `column` of the row kept `row` rows ago.
    pub(crate) fn kept(&self, row: usize, column: usize) -> f32 {
        self.history[row.min(ROWS - 1) * COLUMNS + column.min(COLUMNS - 1)]
    }
}

pub(crate) struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    /// The Hann window, and what it adds up to.
    window: Vec<f32>,
    window_sum: f32,
    input: Vec<f32>,
    spectrum: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    picture: Picture,
    /// How long each peak still holds.
    holds: [f32; BANDS],
    /// How much the waveform is lifted.
    wave_gain: f32,
    ear: Ear,
    /// How long since a gust landed.
    lull: f32,
    /// The gusts landed so far, wrapping: each one's own number.
    landed: u16,
    /// What the gusts' ways are drawn from.
    seed: u32,
}

/// What listens for gusts: the sound's loudness a block at a time
/// ([`BLOCK_SECONDS`]), as it is and its edge.
#[derive(Debug, Clone, Copy)]
struct Ear {
    /// The block being heard: the sum of its frames' squares, and of their
    /// steps from the frame before; how many frames so far; the last frame.
    sums: [f32; 2],
    frames: usize,
    last: f32,
    /// The last blocks' sums, a frame's worth each, and the levels they
    /// came to, in dB; both rings, the newest at `blocks - 1`.
    energies: [[f32; 2]; SMOOTHED[0]],
    levels: [[f32; 2]; BEFORE + 1],
    blocks: usize,
    /// What the levels are held against while a gust lands: what they were
    /// before it.
    before: [f32; 2],
    /// The gust landing, and how long since the last began to.
    landing: Option<usize>,
    since: f32,
}

impl Default for Ear {
    /// As after a long silence: whatever sounds first is a rise.
    fn default() -> Self {
        Self {
            sums: [0.0; 2],
            frames: 0,
            last: 0.0,
            energies: [[0.0; 2]; SMOOTHED[0]],
            levels: [QUIETEST_DB; BEFORE + 1],
            blocks: 0,
            before: QUIETEST_DB,
            landing: None,
            since: GUST_APART_SECONDS,
        }
    }
}

impl Ear {
    /// Hears `frame`. At the end of a block: how far the sound has risen,
    /// 0 (just far enough for a gust) to 1 (its strongest) and beyond, less
    /// than 0 when not far enough; and how loud the block was, 0 to 1.
    fn hear(&mut self, frame: f32, block: usize) -> Option<(f32, f32)> {
        let step = frame - self.last;
        self.last = frame;
        self.sums[0] += frame * frame;
        self.sums[1] += step * step;
        self.frames += 1;
        if self.frames < block {
            return None;
        }
        let sums = std::mem::take(&mut self.sums).map(|sum| sum / self.frames as f32);
        self.frames = 0;
        self.energies[self.blocks % SMOOTHED[0]] = sums;
        let level: [f32; 2] = std::array::from_fn(|way| {
            let mean = (0..SMOOTHED[way])
                .map(|back| self.energies[(self.blocks + SMOOTHED[0] - back) % SMOOTHED[0]][way])
                .sum::<f32>()
                / SMOOTHED[way] as f32;
            (10.0 * mean.max(1e-12).log10()).max(QUIETEST_DB[way])
        });
        self.since += BLOCK_SECONDS;
        if self.since > GUST_LANDING_SECONDS {
            self.landing = None;
        }
        if self.landing.is_none() {
            // The blocks before, but for the last: a rise takes a block
            // or two, and is not held against its own start.
            let newest = (self.blocks + BEFORE) % (BEFORE + 1);
            self.before = std::array::from_fn(|way| {
                let sum: f32 = self.levels.iter().map(|level| level[way]).sum();
                (sum - self.levels[newest][way]) / BEFORE as f32
            });
        }
        self.levels[self.blocks % (BEFORE + 1)] = level;
        self.blocks = self.blocks.wrapping_add(1);
        let risen = (0..2)
            .map(|way| {
                (level[way] - self.before[way] - GUST_RISE_DB[way])
                    / (GUST_FULL_RISE_DB[way] - GUST_RISE_DB[way])
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let loud = fraction(level[0], LOUD_FLOOR_DB, LOUD_CEILING_DB);
        Some((risen, loud))
    }
}

impl Analyzer {
    pub(crate) fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(WINDOW);
        let window: Vec<f32> = (0..WINDOW)
            .map(|i| {
                let phase = std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        Self {
            window_sum: window.iter().sum(),
            window,
            input: fft.make_input_vec(),
            spectrum: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            picture: Picture::default(),
            holds: [0.0; BANDS],
            wave_gain: 1.0,
            ear: Ear::default(),
            lull: 0.0,
            landed: 0,
            seed: 0x9e37_79b9,
        }
    }

    /// The picture `dt` seconds on, having heard `samples` ([`WINDOW`]
    /// frames, oldest first, at `rate`), the last `news` of them since the
    /// step before; or silence (`None`) when nothing was played lately.
    pub(crate) fn step(
        &mut self,
        samples: &[f32],
        rate: u32,
        news: Option<usize>,
        dt: f32,
    ) -> &Picture {
        let news = news.filter(|_| samples.len() == WINDOW && rate > 0);
        let heard = news.is_some();
        let (bands, energy) = if heard {
            self.hear(samples, rate)
        } else {
            ([0.0; BANDS], [0.0; 4])
        };
        let dt = dt.max(0.0);
        let picture = &mut self.picture;
        for (current, target) in picture.bands.iter_mut().zip(bands) {
            *current = approach(*current, target, dt);
        }
        for (current, target) in picture.energy.iter_mut().zip(energy) {
            *current = approach(*current, target, dt);
        }
        for ((peak, hold), &band) in picture
            .peaks
            .iter_mut()
            .zip(&mut self.holds)
            .zip(&picture.bands)
        {
            if band >= *peak {
                *peak = band;
                *hold = PEAK_HOLD_SECONDS;
            } else if *hold > 0.0 {
                *hold -= dt;
            } else {
                *peak = (*peak - PEAK_FALL_PER_SECOND * dt).max(band);
            }
            if *peak < REST {
                *peak = 0.0;
            }
        }

        if heard {
            let (wave, loudest) = trace(samples);
            let wanted = if loudest > 0.0 {
                (WAVE_TARGET / loudest).clamp(1.0, MOST_WAVE_GAIN)
            } else {
                MOST_WAVE_GAIN
            };
            self.wave_gain = if wanted < self.wave_gain {
                wanted
            } else {
                self.wave_gain
                    + (wanted - self.wave_gain) * (1.0 - (-dt / WAVE_GAIN_RISE_SECONDS).exp())
            };
            for (point, value) in picture.wave.iter_mut().zip(wave) {
                *point = (value * self.wave_gain).clamp(-1.0, 1.0);
            }
        } else {
            let kept = (-dt / RELEASE_SECONDS).exp();
            for point in &mut picture.wave {
                *point *= kept;
                if point.abs() < REST {
                    *point = 0.0;
                }
            }
        }

        picture.drift += dt * (DRIFT_QUIET + DRIFT_LOUD * picture.energy[3]);

        if !heard {
            let kept = (-dt / HISTORY_FADE_SECONDS).exp();
            for value in &mut picture.history {
                *value *= kept;
                if *value < REST {
                    *value = 0.0;
                }
            }
        }
        picture.scroll += dt / ROW_SECONDS;
        let passed = picture.scroll.floor();
        picture.scroll -= passed;
        for _ in 0..(passed as usize).min(ROWS) {
            picture.history.copy_within(..HISTORY - COLUMNS, COLUMNS);
            for column in 0..COLUMNS {
                picture.history[column] = picture.live(column);
            }
            picture.rows = picture.rows.wrapping_add(1);
        }
        let news = news.map(|news| (&samples[WINDOW - news.min(WINDOW)..], rate, energy[3]));
        self.blow(news, dt);
        &self.picture
    }

    /// The gusts `dt` seconds on, a new one landed for each sudden rise in
    /// `news` (the frames since the last step, their rate and how loud the
    /// whole is; `None` in silence); the clock, the air and how loud it is
    /// with them.
    fn blow(&mut self, news: Option<(&[f32], u32, f32)>, dt: f32) {
        let picture = &mut self.picture;
        for gust in &mut picture.gusts {
            gust[3] += dt;
            if gust[1] == 0.0 || gust[3] >= GUST_SECONDS {
                *gust = [0.0; 4];
            }
        }
        let Some((news, rate, whole)) = news else {
            picture.air *= (-dt / HISTORY_FADE_SECONDS).exp();
            picture.loud *= (-dt / LOUD_FALL_SECONDS).exp();
            for value in [&mut picture.air, &mut picture.loud] {
                if *value < REST {
                    *value = 0.0;
                }
            }
            self.ear = Ear::default();
            self.lull = 0.0;
            return;
        };
        picture.clock += dt;
        picture.air += (whole - picture.air) * (1.0 - (-dt / AIR_SECONDS).exp());
        picture.loud *= (-dt / LOUD_FALL_SECONDS).exp();
        self.lull += dt;

        let block = ((rate as f32 * BLOCK_SECONDS) as usize).max(1);
        for (at, &frame) in news.iter().enumerate() {
            let Some((risen, loud)) = self.ear.hear(frame, block) else {
                continue;
            };
            self.picture.loud = self.picture.loud.max(loud);
            let strength = GUST_LEAST + (1.0 - GUST_LEAST) * risen.min(1.0);
            if let Some(slot) = self.ear.landing {
                // Still landing: as strong as the sound gets to be.
                let gust = &mut self.picture.gusts[slot];
                gust[1] = gust[1].max(strength);
            } else if risen >= 0.0 && self.ear.since >= GUST_APART_SECONDS {
                let ago = (news.len() - 1 - at) as f32 / rate as f32;
                self.ear.landing = Some(self.land(strength, ago));
                self.ear.since = 0.0;
                self.lull = 0.0;
            }
        }
        if self.lull >= GUST_LULL_SECONDS && whole > 0.0 {
            self.lull = 0.0;
            self.land(GUST_LEAST, 0.0);
        }
    }

    /// Lands a gust of `strength`, `ago` seconds ago, blowing one of the
    /// ways gusts do, in a free place or the oldest's: which.
    fn land(&mut self, strength: f32, ago: f32) -> usize {
        let (toward, either) = if self.random() < GUST_UPWARD_SHARE {
            GUST_UPWARD
        } else {
            GUST_LEFTWARD
        };
        let toward = toward + either * (2.0 * self.random() - 1.0);
        self.landed = self.landed.wrapping_add(1) % 4096;
        let gusts = &mut self.picture.gusts;
        let slot = gusts
            .iter()
            .position(|gust| gust[1] == 0.0)
            .or_else(|| (0..GUSTS).max_by(|&a, &b| gusts[a][3].total_cmp(&gusts[b][3])))
            .unwrap_or(0);
        gusts[slot] = [toward, strength, f32::from(self.landed), ago];
        slot
    }

    /// A number from 0 to 1, the next of a fixed run of them.
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / 16_777_216.0
    }

    /// Each band's loudness in `samples`, and the energies they make.
    fn hear(&mut self, samples: &[f32], rate: u32) -> ([f32; BANDS], [f32; 4]) {
        let mut squares = 0.0;
        for ((input, &sample), &weight) in self.input.iter_mut().zip(samples).zip(&self.window) {
            squares += sample * sample;
            *input = sample * weight;
        }
        if self
            .fft
            .process_with_scratch(&mut self.input, &mut self.spectrum, &mut self.scratch)
            .is_err()
        {
            return ([0.0; BANDS], [0.0; 4]);
        }

        // A full-scale sine at a bin's frequency measures 1 (0 dB).
        let scale = 2.0 / self.window_sum;
        let magnitude = |bin: usize| self.spectrum.get(bin).map_or(0.0, |c| c.norm() * scale);
        let bin_hz = rate as f32 / WINDOW as f32;
        let last_bin = self.spectrum.len() - 1;
        let highest = HIGHEST_HZ.min(rate as f32 / 2.0);

        let mut bands = [0.0; BANDS];
        let mut sums = [0.0_f32; 3];
        let mut counts = [0_u32; 3];
        for (band, level) in bands.iter_mut().enumerate() {
            let (low, high) = (edge(band, highest), edge(band + 1, highest));
            let center = (low * high).sqrt();
            let amplitude = if high - low < 2.0 * bin_hz {
                // Narrower than two bins: read the spectrum between them.
                let at = center / bin_hz;
                let below = (at.floor() as usize).min(last_bin);
                let part = at - below as f32;
                magnitude(below) * (1.0 - part) + magnitude((below + 1).min(last_bin)) * part
            } else {
                let first = (low / bin_hz).ceil() as usize;
                let last = ((high / bin_hz).floor() as usize).min(last_bin);
                (first..=last).map(magnitude).fold(0.0, f32::max)
            };
            let db =
                20.0 * amplitude.max(1e-9).log10() + TILT_DB_PER_OCTAVE * (center / 1_000.0).log2();
            *level = fraction(db, FLOOR_DB, CEILING_DB);

            let range = if center < BASS_HZ {
                0
            } else if center < TREBLE_HZ {
                1
            } else {
                2
            };
            sums[range] += *level;
            counts[range] += 1;
        }

        let mean = |range: usize| sums[range] / counts[range].max(1) as f32;
        let rms = (squares / samples.len() as f32).sqrt();
        let whole = fraction(
            20.0 * rms.max(1e-9).log10(),
            LEVEL_FLOOR_DB,
            LEVEL_CEILING_DB,
        );
        (bands, [mean(0), mean(1), mean(2), whole])
    }
}

/// The newest [`WAVE_SPAN`] of `samples` ([`WINDOW`] frames) from where
/// they rise through zero, in [`WAVE`] points, and the loudest of them.
fn trace(samples: &[f32]) -> ([f32; WAVE], f32) {
    let latest = WINDOW - WAVE_SPAN;
    let mut start = latest;
    let mut smooth = samples[latest - TRIGGER_SEARCH];
    let mut before = smooth;
    for (at, &sample) in samples
        .iter()
        .enumerate()
        .take(latest + 1)
        .skip(latest - TRIGGER_SEARCH)
    {
        smooth += (sample - smooth) * TRIGGER_SMOOTHING;
        if before < 0.0 && smooth >= 0.0 {
            start = at;
        }
        before = smooth;
    }
    let share = WAVE_SPAN / WAVE;
    let mut wave = [0.0; WAVE];
    let mut loudest = 0.0_f32;
    for (point, frames) in wave
        .iter_mut()
        .zip(samples[start..start + WAVE_SPAN].chunks_exact(share))
    {
        *point = frames.iter().sum::<f32>() / share as f32;
        loudest = loudest.max(point.abs());
    }
    (wave, loudest)
}

/// The frequency where band `index` starts (the last's end at `BANDS`).
fn edge(index: usize, highest: f32) -> f32 {
    LOWEST_HZ * (highest / LOWEST_HZ).powf(index as f32 / BANDS as f32)
}

/// Where `db` is between `floor` (0) and `ceiling` (1).
fn fraction(db: f32, floor: f32, ceiling: f32) -> f32 {
    ((db - floor) / (ceiling - floor)).clamp(0.0, 1.0)
}

/// `current` moved `dt` seconds toward `target`: fast up, slowly down.
fn approach(current: f32, target: f32, dt: f32) -> f32 {
    let seconds = if target > current {
        ATTACK_SECONDS
    } else {
        RELEASE_SECONDS
    };
    let next = current + (target - current) * (1.0 - (-dt / seconds).exp());
    if next < REST {
        0.0
    } else {
        next
    }
}

/// How the picture is drawn: the user's choice, scrolled through in this
/// order, kept beside the workspace as a line of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Style {
    /// A cloud that drifts and churns with the music.
    #[default]
    Nebula,
    /// The spectrum around a ring that beats with the bass.
    Halo,
    /// The waveform, as an oscilloscope traces it.
    Scope,
    /// The spectrum as segmented bars under falling caps, the waveform
    /// behind: the old players' look.
    Bars,
    /// The spectrum's past as a wireframe landscape rolling away to the
    /// horizon.
    Mesh,
    /// The spectrum's past painted as a studio's spectrogram.
    Studio,
    /// Rings of dots growing with the spectrum, each beat rippling out.
    Dots,
    /// The plane folded by mirrors again and again into stars and
    /// triangles, its lines lit by the spectrum.
    Kaleidoscope,
    /// A field of barley in ASCII, every sudden rise in the sound a gust
    /// that turns its strands, which swing back and settle.
    Meadow,
}

const STYLE_HEADER: &str = "618player-visualizer-v1";

impl Style {
    pub(crate) const ALL: [Self; 9] = [
        Self::Nebula,
        Self::Halo,
        Self::Scope,
        Self::Bars,
        Self::Mesh,
        Self::Studio,
        Self::Dots,
        Self::Kaleidoscope,
        Self::Meadow,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Nebula => "Nebula",
            Self::Halo => "Halo",
            Self::Scope => "Scope",
            Self::Bars => "Bars",
            Self::Mesh => "Mesh",
            Self::Studio => "Studio",
            Self::Dots => "Dots",
            Self::Kaleidoscope => "Kaleidoscope",
            Self::Meadow => "Meadow",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Nebula => "nebula",
            Self::Halo => "halo",
            Self::Scope => "scope",
            Self::Bars => "bars",
            Self::Mesh => "mesh",
            Self::Studio => "studio",
            Self::Dots => "dots",
            Self::Kaleidoscope => "kaleidoscope",
            Self::Meadow => "meadow",
        }
    }

    /// Where it stands in [`Self::ALL`].
    pub(crate) fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&style| style == self)
            .unwrap_or_default()
    }

    /// The style `by` places on (back when negative), round the end.
    pub(crate) fn step(self, by: isize) -> Self {
        let count = Self::ALL.len() as isize;
        Self::ALL[(self.index() as isize + by).rem_euclid(count) as usize]
    }

    /// The style the user chose last, or the default.
    pub(crate) fn saved() -> Self {
        match load_style(&style_path()) {
            Ok(style) => style.unwrap_or_default(),
            Err(error) => {
                eprintln!("Visualizer style restore failed: {error}");
                Self::default()
            }
        }
    }

    /// Keeps this style for the next launch.
    pub(crate) fn save(self) {
        if let Err(error) = save_style(&style_path(), self) {
            eprintln!("Visualizer style save failed: {error}");
        }
    }
}

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn style_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/visualizer-v1.txt")
}

fn load_style(path: &Path) -> StoreResult<Option<Style>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut lines = contents.lines();
    if lines.next() != Some(STYLE_HEADER) {
        return Err("unknown visualizer header".into());
    }
    let slug = lines
        .next()
        .and_then(|line| line.strip_prefix("style="))
        .ok_or("missing style line")?;
    Ok(Style::ALL.into_iter().find(|style| style.slug() == slug))
}

fn save_style(path: &Path, style: Style) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{STYLE_HEADER}\nstyle={}\n", style.slug()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const FRAME: f32 = 1.0 / 60.0;
    /// The frames a step hears for the first time.
    const NEWS: usize = RATE as usize / 60;

    fn sine(hz: f32, amplitude: f32) -> Vec<f32> {
        (0..WINDOW)
            .map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin())
            .collect()
    }

    fn band_of(hz: f32) -> usize {
        (0..BANDS)
            .find(|&band| edge(band + 1, HIGHEST_HZ) > hz)
            .unwrap()
    }

    #[test]
    fn a_tone_lights_its_own_band_most() {
        let mut analyzer = Analyzer::new();
        for hz in [80.0, 1_000.0, 6_000.0] {
            let tone = sine(hz, 0.25);
            let mut picture = Picture::default();
            for _ in 0..30 {
                picture = *analyzer.step(&tone, RATE, Some(NEWS), FRAME);
            }
            let loudest = (0..BANDS)
                .max_by(|&a, &b| picture.bands[a].total_cmp(&picture.bands[b]))
                .unwrap();
            assert!(
                loudest.abs_diff(band_of(hz)) <= 1,
                "{hz} Hz lit band {loudest}"
            );
            assert!(
                picture.bands[loudest] > 0.5,
                "{hz} Hz: {}",
                picture.bands[loudest]
            );
            // Far from it, nothing.
            let far = (band_of(hz) + BANDS / 2) % BANDS;
            assert!(picture.bands[far] < 0.2, "{hz} Hz lit band {far}");
            assert!(picture.energy[3] > 0.5);
        }
    }

    #[test]
    fn peaks_hold_then_fall_and_silence_comes_to_rest() {
        let mut analyzer = Analyzer::new();
        let tone = sine(1_000.0, 0.5);
        for _ in 0..30 {
            analyzer.step(&tone, RATE, Some(NEWS), FRAME);
        }
        let band = band_of(1_000.0);
        let lit = analyzer.picture.peaks[band];

        // A moment after the sound stops, the band fell but its peak holds.
        for _ in 0..6 {
            analyzer.step(&tone, RATE, None, FRAME);
        }
        assert!(analyzer.picture.bands[band] < lit * 0.8);
        assert_eq!(analyzer.picture.peaks[band], lit);

        for _ in 0..120 {
            analyzer.step(&tone, RATE, None, FRAME);
        }
        assert!(analyzer.picture.at_rest(), "{:?}", analyzer.picture);
    }

    /// A kick twice a second, a clap between the kicks and a horn's note
    /// held from 2.1 s, over a steady hiss: the `WINDOW` frames up to `end`.
    fn beat(end: f32) -> Vec<f32> {
        let tau = std::f32::consts::TAU;
        (0..WINDOW)
            .map(|i| {
                let at = end - (WINDOW - 1 - i) as f32 / RATE as f32;
                let kick = 0.6 * (-at.rem_euclid(0.5) / 0.08).exp() * (60.0 * tau * at).sin();
                let since = (at - 0.25).rem_euclid(0.5);
                let clap = 0.08 * (-since / 0.03).exp() * (2_300.0 * tau * at).sin();
                let horn = if at >= 2.1 {
                    0.25 * (880.0 * tau * at).sin()
                } else {
                    0.0
                };
                kick + clap + horn + 0.03 * (3_000.0 * tau * at).sin()
            })
            .collect()
    }

    #[test]
    fn every_hit_lands_a_gust_the_frame_it_is_heard() {
        // Each gust as it lands (when), and once it has landed (when, how
        // strong, which way).
        let mut analyzer = Analyzer::new();
        let mut landed = Vec::new();
        let mut gusts = Vec::new();
        for frame in 36..1236 {
            let now = frame as f32 * FRAME;
            let picture = analyzer.step(&beat(now), RATE, Some(NEWS), FRAME);
            for gust in picture.gusts.iter().filter(|gust| gust[1] != 0.0) {
                assert!((0.0..=1.0).contains(&gust[1]), "{gust:?}");
                if gust[3] < FRAME {
                    landed.push(now - gust[3]);
                } else if (3.0 * FRAME..4.0 * FRAME).contains(&gust[3]) {
                    gusts.push((now - gust[3], gust[1], gust[0]));
                }
            }
        }
        // The kicks, the claps between them and the horn coming in, each
        // within a hundredth of a second or so of when it sounded; the
        // claps under the horn are not heard. (Before them, the sound
        // starting and a clap.)
        let near = |when: f32, hit: f32| (-0.001..0.015).contains(&(when - hit));
        for hit in [1.0, 1.25, 1.5, 1.75, 2.0, 2.1, 2.5, 3.0, 3.5] {
            assert!(
                landed.iter().any(|&when| near(when, hit)),
                "{hit}: {landed:?}"
            );
        }
        let early = landed.iter().filter(|&&when| when < 3.99).count();
        assert!((10..=12).contains(&early), "{landed:?}");

        // A kick is stronger than a clap; most blow leftward, some up.
        let strength = |hit: f32| {
            let found = gusts.iter().find(|gust| near(gust.0, hit));
            found.map_or(0.0, |gust| gust.1)
        };
        assert!(strength(1.0) > 0.8 && strength(1.5) > 0.8, "{gusts:?}");
        assert!((0.2..0.6).contains(&strength(1.25)), "{gusts:?}");
        let leftward = gusts.iter().filter(|gust| gust.2.cos() < -0.5).count();
        assert!(gusts.len() >= 40, "{}", gusts.len());
        assert!(
            leftward * 2 > gusts.len() && leftward < gusts.len(),
            "{leftward}"
        );
        let picture = analyzer.picture;
        assert!(picture.air > 0.2 && picture.loud > 0.2, "{picture:?}");
        assert!((picture.clock - 20.0).abs() < 0.01, "{}", picture.clock);

        // The sound over, it comes to rest.
        for _ in 0..126 {
            analyzer.step(&beat(0.0), RATE, None, FRAME);
        }
        assert!(analyzer.picture.at_rest(), "{:?}", analyzer.picture.gusts);
    }

    #[test]
    fn the_past_keeps_a_tone_and_scrolls_it_back() {
        let mut analyzer = Analyzer::new();
        let tone = sine(1_000.0, 0.5);
        let column = band_of(1_000.0) / 2;
        for _ in 0..30 {
            analyzer.step(&tone, RATE, Some(NEWS), FRAME);
        }
        let picture = analyzer.picture;
        assert!(picture.kept(0, column) > 0.5, "{}", picture.kept(0, column));
        assert!(picture.kept(0, (column + COLUMNS / 2) % COLUMNS) < 0.2);
        assert!(picture.rows >= 15, "{}", picture.rows);
        assert!((0.0..1.0).contains(&picture.scroll));

        // Silence after it: kept rows move back, the newest go quiet.
        for _ in 0..8 {
            analyzer.step(&tone, RATE, None, FRAME);
        }
        let picture = analyzer.picture;
        assert!(picture.kept(0, column) < picture.kept(4, column));
    }

    #[test]
    fn a_steady_tone_traces_the_same_wave_lifted_to_the_height() {
        let mut analyzer = Analyzer::new();
        let long: Vec<f32> = (0..WINDOW + 400)
            .map(|i| 0.25 * (std::f32::consts::TAU * 200.0 * i as f32 / RATE as f32).sin())
            .collect();
        let mut waves = Vec::new();
        for (step, shift) in [0, 37, 151, 290, 399]
            .into_iter()
            .cycle()
            .take(200)
            .enumerate()
        {
            let wave = analyzer
                .step(&long[shift..shift + WINDOW], RATE, Some(NEWS), FRAME)
                .wave;
            if step >= 195 {
                waves.push(wave);
            }
        }
        let loudest = waves[0].iter().fold(0.0_f32, |most, v| most.max(v.abs()));
        assert!((0.7..=0.9).contains(&loudest), "{loudest}");
        for wave in &waves[1..] {
            let apart = wave
                .iter()
                .zip(&waves[0])
                .fold(0.0_f32, |most, (a, b)| most.max((a - b).abs()));
            assert!(apart < 0.1, "the trace moved {apart}");
        }
    }

    #[test]
    fn scrolling_goes_round_the_styles() {
        assert_eq!(Style::default(), Style::Nebula);
        assert_eq!(Style::Nebula.step(1), Style::Halo);
        assert_eq!(Style::Scope.step(1), Style::Bars);
        assert_eq!(Style::Kaleidoscope.step(1), Style::Meadow);
        assert_eq!(Style::Meadow.step(1), Style::Nebula);
        assert_eq!(Style::Nebula.step(-1), Style::Meadow);
        assert_eq!(Style::Halo.step(-10), Style::Nebula);
    }

    #[test]
    fn the_style_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/visualizer.txt");
        assert_eq!(load_style(&path).unwrap(), None);
        for style in Style::ALL {
            save_style(&path, style).unwrap();
            assert_eq!(load_style(&path).unwrap(), Some(style));
        }
        fs::write(&path, format!("{STYLE_HEADER}\nstyle=lasers\n")).unwrap();
        assert_eq!(load_style(&path).unwrap(), None);
        // A style no longer offered is the default.
        fs::write(&path, format!("{STYLE_HEADER}\nstyle=ridges\n")).unwrap();
        assert_eq!(load_style(&path).unwrap(), None);
        fs::write(&path, "618player-visualizer-v9\nstyle=halo\n").unwrap();
        assert!(load_style(&path).is_err());
    }
}
