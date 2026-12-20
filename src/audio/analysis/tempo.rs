//! The tempo of an excerpt: how often its onsets come round again.
//!
//! The onsets are told from how much louder each stretch of the spectrum
//! got since a moment before (the spectral flux). Their autocorrelation
//! is high at the lags they repeat at, and a beat is a lag whose
//! multiples are high too. But the onsets of a track come round at
//! half its tempo, at twice and at two thirds of it nearly as surely, so
//! which of those is told is settled deliberately:
//!
//! 1. of the tempos that fit, the one nearest the pace most music has
//!    wins ([`PREFERRED_BPM`]): hi-hats at 240 over a beat at 120 are
//!    told as 120, a beat counted at 64 under a dance track as 128.
//!    This folds what is faster than about 160 to half of it: drum and
//!    bass at 174 is told as 87;
//! 2. a tempo's own lag has to come round ([`LEAST_OWN`]): a click every
//!    second is 60, not the 120 nothing sounds at;
//! 3. a lag that splits in three that come round as surely is three
//!    beats, or a beat and a half, and is not told ([`THIRDS_COST`]);
//! 4. whoever compares two tempos allows for the octave
//!    ([`super::Features::tempo_gap`]): 87 and 174 are the same pace.
//!
//! Against a reference tracker on 168 real tracks this tells the same
//! tempo, or its octave, for about nine in ten of those it is sure of;
//! what is left is mostly a tempo told at two thirds or three halves in
//! music with triplets, and orchestral pieces with no steady beat.

use super::spectrum::Spectra;

/// The frame the flux is told from, and how far the next is from it.
const FRAME: usize = 1024;
const HOP: usize = 128;
/// How many hops back the frame is that a frame is louder than.
const SINCE: usize = 4;
/// How much the magnitudes are compressed before they are compared: a
/// quiet onset counts beside a loud one.
const COMPRESSION: f32 = 100.0;
/// The mean the envelope is told above is of this long around it.
const LOCAL_SECONDS: f32 = 1.0;

/// The tempos looked for.
const SLOWEST_BPM: f32 = 40.0;
const FASTEST_BPM: f32 = 240.0;
/// The pace most music is near, and how many octaves off it a tempo
/// counts for 0.6 of what it would there (a bell curve's width).
const PREFERRED_BPM: f32 = 115.0;
const PREFERENCE_OCTAVES: f32 = 0.6;
/// How many multiples of a lag are asked, and what each counts for.
const TEETH: [f32; 4] = [1.0, 0.8, 0.6, 0.5];
/// How surely a tempo's own lag has to come round for it to be one.
const LEAST_OWN: f32 = 0.08;
/// What a lag loses for each of its thirds coming round.
const THIRDS_COST: f32 = 1.0;
/// Onsets that rise less than this, on average, are not onsets but the
/// wobble of a steady sound: no tempo is told from them.
const LEAST_FLUX: f32 = 0.002;
/// How far apart the lags tried are, in envelope samples.
const LAG_STEP: f32 = 0.125;
/// Two excerpts tell one tempo when theirs are within this of each other.
const AGREEMENT: f32 = 0.04;
/// What a tempo the excerpts disagree on keeps of its confidence.
const DISAGREEMENT: f32 = 0.6;
/// The least of an excerpt a tempo is told from, in seconds.
const LEAST_SECONDS: f32 = 6.0;

/// A tempo, and how sure of it the excerpt makes one: from 0, nothing
/// repeats, to 1, every onset comes round again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Estimate {
    pub(super) bpm: f32,
    pub(super) confidence: f32,
}

/// The onsets of `samples`: how much louder the spectrum got, frame by
/// frame, above what it did around then. With it, how many of its values
/// a second there are, and the mean flux before that was taken off (how
/// busy the excerpt is).
pub(super) struct Onsets {
    pub(super) envelope: Vec<f32>,
    pub(super) rate: f32,
    pub(super) flux: f32,
}

/// Follows the spectra of an excerpt, one frame a hop, for the onsets;
/// `each` is shown every frame's magnitudes too.
pub(super) fn onsets(samples: &[f32], rate: f32, mut each: impl FnMut(&[f32])) -> Onsets {
    let mut spectra = Spectra::new(FRAME);
    let frames = samples.len().saturating_sub(FRAME) / HOP + 1;
    let bins = FRAME / 2 + 1;
    // The compressed spectra of the last frames, the oldest overwritten.
    let mut history = vec![0.0f32; bins * SINCE];
    let mut raw = Vec::with_capacity(frames);
    if samples.len() >= FRAME {
        for frame in 0..frames {
            let magnitudes = spectra.of(&samples[frame * HOP..frame * HOP + FRAME]);
            each(magnitudes);
            let before = &mut history[(frame % SINCE) * bins..][..bins];
            let mut rise = 0.0;
            for (magnitude, before) in magnitudes.iter().zip(before) {
                let now = (1.0 + COMPRESSION * magnitude).ln();
                if frame >= SINCE {
                    rise += (now - *before).max(0.0);
                }
                *before = now;
            }
            raw.push(rise / bins as f32);
        }
    }
    let rate = rate / HOP as f32;
    let flux = mean(&raw);
    Onsets {
        envelope: above_local_mean(&smoothed(&raw), (LOCAL_SECONDS * rate) as usize),
        rate,
        flux,
    }
}

fn mean(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f32>() / values.len() as f32
}

/// `values` with each spread over its neighbours: an onset a frame early
/// or late still meets the others.
fn smoothed(values: &[f32]) -> Vec<f32> {
    const TAPS: [f32; 5] = [0.1, 0.25, 0.3, 0.25, 0.1];
    (0..values.len())
        .map(|at| {
            TAPS.iter()
                .enumerate()
                .filter_map(|(tap, weight)| {
                    let index = (at + tap).checked_sub(TAPS.len() / 2)?;
                    values.get(index).map(|value| value * weight)
                })
                .sum()
        })
        .collect()
}

/// What of `values` is above the mean of the `span` around each, less
/// the mean of that: only onsets stand out, and no onset reads as none.
fn above_local_mean(values: &[f32], span: usize) -> Vec<f32> {
    let half = (span / 2).max(1);
    let mut sums = Vec::with_capacity(values.len() + 1);
    sums.push(0.0f64);
    for value in values {
        sums.push(sums[sums.len() - 1] + f64::from(*value));
    }
    let mut above: Vec<f32> = (0..values.len())
        .map(|at| {
            let (from, to) = (at.saturating_sub(half), (at + half + 1).min(values.len()));
            let local = (sums[to] - sums[from]) / (to - from) as f64;
            (values[at] - local as f32).max(0.0)
        })
        .collect();
    let level = mean(&above);
    for value in &mut above {
        *value -= level;
    }
    above
}

/// The tempo of excerpts of one track, whose onsets are `excerpts` at
/// `rate` values a second and rise by `flux` on average; none when they
/// are too short to tell, silent, or as good as still.
pub(super) fn estimate(excerpts: &[&[f32]], rate: f32, flux: f32) -> Option<Estimate> {
    if flux < LEAST_FLUX {
        return None;
    }
    let whole = of(excerpts, rate)?;
    if excerpts.len() < 2 {
        return Some(whole);
    }
    // Each on its own: a tempo they do not share is less sure.
    let agreed = excerpts
        .iter()
        .filter_map(|excerpt| of(&[excerpt], rate))
        .all(|alone| gap(alone.bpm, whole.bpm) <= AGREEMENT);
    Some(Estimate {
        confidence: if agreed {
            whole.confidence
        } else {
            whole.confidence * DISAGREEMENT
        },
        ..whole
    })
}

/// How far apart two tempos are, as a share of the slower, the octave
/// allowed for: twice or half as fast is as near as the same.
pub(super) fn gap(a: f32, b: f32) -> f32 {
    if a <= 0.0 || b <= 0.0 {
        return f32::INFINITY;
    }
    let octaves = (a / b).log2();
    let off = (octaves - octaves.round()).abs();
    2f32.powf(off) - 1.0
}

fn of(excerpts: &[&[f32]], rate: f32) -> Option<Estimate> {
    let (shortest, longest) = (rate * 60.0 / FASTEST_BPM, rate * 60.0 / SLOWEST_BPM);
    let most = (longest * TEETH.len() as f32).ceil() as usize + 2;
    let correlation = autocorrelation(excerpts, most, (LEAST_SECONDS * rate) as usize)?;
    let at = |lag: f32| -> f32 {
        let below = lag.floor() as usize;
        let share = lag - below as f32;
        match (correlation.get(below), correlation.get(below + 1)) {
            (Some(a), Some(b)) => a + (b - a) * share,
            _ => 0.0,
        }
    };
    let weight: f32 = TEETH.iter().sum();
    let teeth = |lag: f32| -> f32 {
        TEETH
            .iter()
            .enumerate()
            .map(|(tooth, weight)| weight * at(lag * (tooth + 1) as f32))
            .sum::<f32>()
            / weight
    };
    // How surely both thirds of the lag come round.
    let thirds = |lag: f32| at(lag / 3.0).min(at(lag * 2.0 / 3.0)).max(0.0);

    let mut best: Option<(f32, f32)> = None;
    let mut lag = shortest;
    while lag <= longest {
        let bpm = 60.0 * rate / lag;
        let octaves = (bpm / PREFERRED_BPM).log2() / PREFERENCE_OCTAVES;
        let preference = (-0.5 * octaves * octaves).exp();
        let score = if at(lag) < LEAST_OWN {
            0.0
        } else {
            (teeth(lag) - THIRDS_COST * thirds(lag)) * preference
        };
        if best.is_none_or(|(_, most)| score > most) {
            best = Some((lag, score));
        }
        lag += LAG_STEP;
    }
    let (lag, score) = best?;
    if score <= 0.0 {
        return None;
    }
    let lag = refined(&correlation, lag);
    Some(Estimate {
        bpm: 60.0 * rate / lag,
        confidence: teeth(lag).clamp(0.0, 1.0),
    })
}

/// How alike the onsets are to themselves `lag` values on, for every lag
/// up to `most`: 1 at none, 0 where they have nothing to do with each
/// other. Of all the excerpts together; none when none is `least` long.
fn autocorrelation(excerpts: &[&[f32]], most: usize, least: usize) -> Option<Vec<f32>> {
    let mut sums = vec![0.0f64; most + 1];
    let mut told = false;
    for excerpt in excerpts {
        if excerpt.len() < least.max(2) {
            continue;
        }
        told = true;
        for (lag, sum) in sums.iter_mut().enumerate() {
            if lag >= excerpt.len() {
                break;
            }
            let pairs = excerpt.len() - lag;
            let product: f64 = excerpt[..pairs]
                .iter()
                .zip(&excerpt[lag..])
                .map(|(a, b)| f64::from(*a) * f64::from(*b))
                .sum();
            // As many pairs as lag 0 has: a long lag is not told lower
            // for having fewer.
            *sum += product * excerpt.len() as f64 / pairs as f64;
        }
    }
    let power = sums[0];
    if !told || power <= f64::EPSILON {
        return None;
    }
    Some(sums.iter().map(|sum| (sum / power) as f32).collect())
}

/// `lag` moved onto the peaks its multiples are nearest: the further
/// ones tell it the finer.
fn refined(correlation: &[f32], lag: f32) -> f32 {
    let mut lag = lag;
    let (mut total, mut weights) = (0.0f32, 0.0f32);
    for tooth in 1..=TEETH.len() * 2 {
        let around = lag * tooth as f32;
        // The peak is looked for within a share of the lag of where the
        // lag so far puts it.
        let reach = (lag * 0.08).max(1.5);
        let (from, to) = (
            (around - reach).ceil().max(1.0) as usize,
            ((around + reach).floor() as usize).min(correlation.len().saturating_sub(2)),
        );
        if from >= to {
            break;
        }
        let peak = (from..=to)
            .max_by(|a, b| correlation[*a].total_cmp(&correlation[*b]))
            .unwrap_or(from);
        let height = correlation[peak];
        if height <= 0.0 || peak == 0 {
            continue;
        }
        // Where the parabola through the peak and its neighbours tops.
        let (left, right) = (correlation[peak - 1], correlation[peak + 1]);
        let bend = left - 2.0 * height + right;
        let shift = if bend < 0.0 {
            (0.5 * (left - right) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let weight = height * tooth as f32;
        total += (peak as f32 + shift) / tooth as f32 * weight;
        weights += weight;
        lag = total / weights;
    }
    lag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempos_an_octave_apart_are_no_way_apart() {
        assert!(gap(87.0, 174.0) < 0.001);
        assert!(gap(120.0, 60.0) < 0.001);
        assert!((gap(100.0, 110.0) - 0.1).abs() < 0.001);
        assert!((gap(110.0, 200.0) - 0.1).abs() < 0.001);
        assert!(gap(0.0, 120.0).is_infinite());
    }

    #[test]
    fn an_envelope_too_short_or_flat_tells_no_tempo() {
        assert_eq!(estimate(&[&[0.0; 4000]], 172.0, 1.0), None);
        assert_eq!(estimate(&[&[1.0, 0.0, 1.0]], 172.0, 1.0), None);
        assert_eq!(estimate(&[], 172.0, 1.0), None);
    }
}
