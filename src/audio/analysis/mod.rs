//! What a track sounds like, told from its samples alone: how fast it
//! is, how loud and how even, how bright, how much goes on in it, and
//! its key where that is clear. Nothing here knows the library or draws
//! anything: [`analyse`] is a function of samples, and [`analyse_file`]
//! reads it the excerpts it takes from the middle of a file.
//!
//! The values are rough by design (see each part for how rough), and are
//! kept as they were measured, each with how sure it is. What reads them
//! ([`Features::tempo`], [`Features::key`]) leaves out what is not sure
//! enough, so that telling "unknown" stricter later needs no file read
//! again.
//!
//! [`VERSION`] counts what [`analyse`] makes of the same samples: a
//! change to it that changes the values raises it, and every track is
//! analysed again.

mod excerpts;
mod key;
mod spectrum;
mod tempo;

pub(crate) use excerpts::{Failure, analyse_file};
pub(crate) use key::Key;

/// The analysis whose values these are. Raised when the same file would
/// be told differently.
pub(crate) const VERSION: u32 = 1;

/// A tempo this unsure or less is not known: the onsets come round
/// again too weakly to name a pace.
const LEAST_TEMPO_CONFIDENCE: f32 = 0.30;
/// A key this unclear or less is not known.
const LEAST_KEY_CLARITY: f32 = 0.12;

/// The loudness is told block by block of this long.
const BLOCK_SECONDS: f32 = 0.4;
/// Blocks quieter than this are silence, and count for nothing.
const SILENCE_DB: f32 = -70.0;
/// Blocks this far under the level of the rest are a pause in the music
/// rather than a quiet part of it (as EBU R 128's range gates them).
const PAUSE_DB: f32 = -20.0;
/// The spread is between these shares of the blocks, quietest first.
const SPREAD_LOW: f32 = 0.10;
const SPREAD_HIGH: f32 = 0.95;

/// What the energy is made of: the level, from quiet to loud; how much
/// the spectrum rises, from still to busy; and the brightness, from dull
/// to bright. Each between two marks, and what it counts for.
const ENERGY_LEVEL_DB: (f32, f32) = (-34.0, -8.0);
const ENERGY_FLUX: (f32, f32) = (0.02, 0.30);
const ENERGY_BRIGHTNESS_HZ: (f32, f32) = (600.0, 3200.0);
const ENERGY_WEIGHTS: (f32, f32, f32) = (0.45, 0.35, 0.20);

/// What the analysis tells of a track, as it measured it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Features {
    /// Beats a minute, 0 when nothing repeats. Twice or half of what a
    /// listener taps is the same answer ([`Self::tempo_gap`]).
    pub(crate) bpm: f32,
    /// How sure the tempo is, 0 to 1.
    pub(crate) bpm_confidence: f32,
    /// The level, in dB below full scale (RMS of the channels' mean,
    /// unweighted): about -8 for a loud master, -25 for a quiet piece.
    pub(crate) loudness_db: f32,
    /// How far apart its quiet and its loud parts are, in dB.
    pub(crate) loudness_range_db: f32,
    /// Where the weight of its spectrum is, in Hz (the spectral
    /// centroid): low for a dull sound, high for a bright one.
    pub(crate) brightness_hz: f32,
    /// How much goes on, 0 to 1: its level, how busy and how bright it
    /// is, taken together.
    pub(crate) energy: f32,
    /// The key that fits best, if anything was heard.
    pub(crate) key: Option<Key>,
    /// How clearly that key fits, 0 to 1.
    pub(crate) key_clarity: f32,
}

impl Features {
    /// Whether every value is a number: one that is not cannot be kept.
    pub(crate) fn finite(&self) -> bool {
        [
            self.bpm,
            self.bpm_confidence,
            self.loudness_db,
            self.loudness_range_db,
            self.brightness_hz,
            self.energy,
            self.key_clarity,
        ]
        .iter()
        .all(|value| value.is_finite())
    }

    /// The tempo, when it is sure enough to go by.
    pub(crate) fn tempo(&self) -> Option<f32> {
        (self.bpm > 0.0 && self.bpm_confidence >= LEAST_TEMPO_CONFIDENCE).then_some(self.bpm)
    }

    /// The key, when it is clear enough to go by.
    pub(crate) fn key(&self) -> Option<Key> {
        self.key.filter(|_| self.key_clarity >= LEAST_KEY_CLARITY)
    }

    /// How far apart the tempos of two tracks are, as a share of the
    /// slower, twice and half as fast counted as the same pace; none
    /// unless both are known.
    pub(crate) fn tempo_gap(&self, other: &Self) -> Option<f32> {
        Some(tempo::gap(self.tempo()?, other.tempo()?))
    }
}

/// What `excerpts` of one track sound like: each the mean of its
/// channels, `rate` samples a second. None of silence, or of too little
/// to tell.
pub(crate) fn analyse(excerpts: &[&[f32]], rate: u32) -> Option<Features> {
    let (loudness_db, loudness_range_db) = loudness(excerpts, rate)?;

    // What the excerpts are heard through is set up once for all of them.
    let factor = spectrum::thinning(rate);
    let rate = rate as f32 / factor as f32;
    let mut chroma = key::Chroma::new(rate);
    let mut spectra = tempo::spectra();
    let mut centroid = Centroid::default();
    let mut envelopes = Vec::with_capacity(excerpts.len());
    let (mut flux, mut heard, mut envelope_rate) = (0.0, 0usize, 0.0);
    for excerpt in excerpts {
        let samples = spectrum::thinned(excerpt, factor);
        chroma.hear(&samples);
        let onsets = tempo::onsets(&mut spectra, &samples, rate, |magnitudes| {
            centroid.hear(magnitudes, rate);
        });
        flux += onsets.flux * onsets.envelope.len() as f32;
        heard += onsets.envelope.len();
        envelope_rate = onsets.rate;
        envelopes.push(onsets.envelope);
    }
    if heard == 0 {
        return None;
    }
    let flux = flux / heard as f32;
    let brightness_hz = centroid.mean();
    let envelopes: Vec<&[f32]> = envelopes.iter().map(Vec::as_slice).collect();
    let tempo = tempo::estimate(&envelopes, envelope_rate, flux);
    let key = chroma.key();

    let share = |value: f32, (low, high): (f32, f32)| ((value - low) / (high - low)).clamp(0.0, 1.0);
    let (level, busy, bright) = ENERGY_WEIGHTS;
    let energy = level * share(loudness_db, ENERGY_LEVEL_DB)
        + busy * share(flux, ENERGY_FLUX)
        + bright * share(brightness_hz, ENERGY_BRIGHTNESS_HZ);

    Some(Features {
        bpm: tempo.map_or(0.0, |tempo| tempo.bpm),
        bpm_confidence: tempo.map_or(0.0, |tempo| tempo.confidence),
        loudness_db,
        loudness_range_db,
        brightness_hz,
        energy: energy.clamp(0.0, 1.0),
        key: key.map(|(key, _)| key),
        key_clarity: key.map_or(0.0, |(_, clarity)| clarity),
    })
}

/// The level of `excerpts`, and how far apart their quiet and loud
/// blocks are; none of silence.
fn loudness(excerpts: &[&[f32]], rate: u32) -> Option<(f32, f32)> {
    let block = ((BLOCK_SECONDS * rate as f32) as usize).max(1);
    let mut powers: Vec<f64> = excerpts
        .iter()
        .flat_map(|excerpt| excerpt.chunks_exact(block))
        .map(|block| {
            block
                .iter()
                .map(|sample| f64::from(*sample) * f64::from(*sample))
                .sum::<f64>()
                / block.len() as f64
        })
        .filter(|power| power.is_finite() && decibels(*power) > SILENCE_DB)
        .collect();
    if powers.is_empty() {
        return None;
    }
    let mean = |powers: &[f64]| powers.iter().sum::<f64>() / powers.len() as f64;
    let floor = decibels(mean(&powers)) + PAUSE_DB;
    powers.retain(|power| decibels(*power) > floor);
    powers.sort_by(f64::total_cmp);
    let at = |share: f32| decibels(powers[((powers.len() - 1) as f32 * share).round() as usize]);
    Some((decibels(mean(&powers)), at(SPREAD_HIGH) - at(SPREAD_LOW)))
}

fn decibels(power: f64) -> f32 {
    (10.0 * power.max(1e-12).log10()) as f32
}

/// Where the weight of the spectra heard is, the louder frames counting
/// for more.
#[derive(Default)]
struct Centroid {
    weighted: f64,
    weight: f64,
}

impl Centroid {
    fn hear(&mut self, magnitudes: &[f32], rate: f32) {
        let width = rate / ((magnitudes.len() - 1) * 2) as f32;
        let (mut weighted, mut total) = (0.0f32, 0.0f32);
        for (bin, magnitude) in magnitudes.iter().enumerate() {
            weighted += bin as f32 * width * magnitude;
            total += magnitude;
        }
        if total > 1e-6 {
            self.weighted += f64::from(weighted);
            self.weight += f64::from(total);
        }
    }

    fn mean(&self) -> f32 {
        if self.weight <= 0.0 {
            0.0
        } else {
            (self.weighted / self.weight) as f32
        }
    }
}

#[cfg(test)]
mod tests;
