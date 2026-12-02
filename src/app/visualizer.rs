//! The visualizer's ear: what the output played lately
//! ([`crate::audio::tap`]) as a picture to draw ([`Picture`]), a step at a
//! time. A window of the sound goes through an FFT into [`BANDS`] bands
//! spaced evenly in pitch, from [`LOWEST_HZ`] to [`HIGHEST_HZ`]; each band
//! rises fast and falls slowly, under a peak that holds a moment and then
//! drops. Besides, the newest of the sound as a waveform ([`WAVE`]
//! points), a clock that runs faster the louder ([`Picture::drift`]), and
//! the spectrum's last couple of seconds ([`Picture::history`]): what the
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
        }
    }

    /// The picture `dt` seconds on, having heard `samples` ([`WINDOW`]
    /// frames, oldest first, at `rate`), or silence when nothing `fresh`
    /// was played since the last step.
    pub(crate) fn step(&mut self, samples: &[f32], rate: u32, fresh: bool, dt: f32) -> &Picture {
        let heard = fresh && samples.len() == WINDOW && rate > 0;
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
        picture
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
}

const STYLE_HEADER: &str = "618player-visualizer-v1";

impl Style {
    pub(crate) const ALL: [Self; 8] = [
        Self::Nebula,
        Self::Halo,
        Self::Scope,
        Self::Bars,
        Self::Mesh,
        Self::Studio,
        Self::Dots,
        Self::Kaleidoscope,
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
                picture = *analyzer.step(&tone, RATE, true, FRAME);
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
            analyzer.step(&tone, RATE, true, FRAME);
        }
        let band = band_of(1_000.0);
        let lit = analyzer.picture.peaks[band];

        // A moment after the sound stops, the band fell but its peak holds.
        for _ in 0..6 {
            analyzer.step(&tone, RATE, false, FRAME);
        }
        assert!(analyzer.picture.bands[band] < lit * 0.8);
        assert_eq!(analyzer.picture.peaks[band], lit);

        for _ in 0..120 {
            analyzer.step(&tone, RATE, false, FRAME);
        }
        assert!(analyzer.picture.at_rest(), "{:?}", analyzer.picture);
    }

    #[test]
    fn the_past_keeps_a_tone_and_scrolls_it_back() {
        let mut analyzer = Analyzer::new();
        let tone = sine(1_000.0, 0.5);
        let column = band_of(1_000.0) / 2;
        for _ in 0..30 {
            analyzer.step(&tone, RATE, true, FRAME);
        }
        let picture = analyzer.picture;
        assert!(picture.kept(0, column) > 0.5, "{}", picture.kept(0, column));
        assert!(picture.kept(0, (column + COLUMNS / 2) % COLUMNS) < 0.2);
        assert!(picture.rows >= 15, "{}", picture.rows);
        assert!((0.0..1.0).contains(&picture.scroll));

        // Silence after it: kept rows move back, the newest go quiet.
        for _ in 0..8 {
            analyzer.step(&tone, RATE, false, FRAME);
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
                .step(&long[shift..shift + WINDOW], RATE, true, FRAME)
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
        assert_eq!(Style::Kaleidoscope.step(1), Style::Nebula);
        assert_eq!(Style::Nebula.step(-1), Style::Kaleidoscope);
        assert_eq!(Style::Halo.step(-9), Style::Nebula);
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
