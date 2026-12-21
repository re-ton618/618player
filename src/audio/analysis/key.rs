//! The key of an excerpt: which of the twelve major and twelve minor
//! scales its pitches fit best.
//!
//! The spectrum is folded into the twelve pitch classes (a chroma), and
//! that is held against what each key's music has of each class (the
//! Krumhansl-Kessler profiles). This tells a key a fifth away, or the
//! relative one, nearly as readily as the right one, so a key is only
//! told with how far ahead of the next it was: [`super::Features::key`]
//! leaves out what is not clear.

use super::spectrum::Spectra;

/// The frame pitches are told from: long, so that a semitone is more
/// than a bin wide from the octave below middle C up.
const FRAME: usize = 8192;
const HOP: usize = 4096;
/// The pitches counted, as MIDI notes: C2 to B6. Below, a bin holds
/// several; above, overtones outnumber notes.
const LOWEST_NOTE: i32 = 36;
const HIGHEST_NOTE: i32 = 95;
/// Concert pitch: A4 (MIDI 69), in Hz. A recording tuned off it by a
/// quarter tone is told wrong.
const A4_HZ: f32 = 440.0;

/// How much of each pitch class, from its tonic up, music in a major and
/// in a minor key has (Krumhansl and Kessler's probe-tone ratings).
const MAJOR: [f32; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR: [f32; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];

#[cfg(test)]
const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// A key: its tonic, as semitones above C, and its mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    tonic: u8,
    minor: bool,
}

impl Key {
    pub(crate) const fn new(tonic: u8, minor: bool) -> Self {
        Self {
            tonic: tonic % 12,
            minor,
        }
    }

    /// As one number, 0 to 23: what is stored of it.
    pub(crate) const fn code(self) -> u8 {
        self.tonic + if self.minor { 12 } else { 0 }
    }

    pub(crate) const fn from_code(code: u8) -> Option<Self> {
        if code < 24 {
            Some(Self::new(code % 12, code >= 12))
        } else {
            None
        }
    }

    /// "F# minor".
    #[cfg(test)]
    pub(crate) fn name(self) -> String {
        let mode = if self.minor { "minor" } else { "major" };
        format!("{} {mode}", NAMES[usize::from(self.tonic)])
    }

    /// Where the key is on the circle of fifths, a minor key at its
    /// relative major's place: 0 for C major and A minor.
    const fn place(self) -> u8 {
        let major = if self.minor {
            (self.tonic + 3) % 12
        } else {
            self.tonic
        };
        (major * 7) % 12
    }

    /// How far a mix from this key into `other` is, as DJs count it: 0
    /// for the same key, 1 for a neighbour on the circle of fifths or the
    /// relative key (they share all notes but one, or all), and up to 7.
    pub(crate) fn distance(self, other: Self) -> u8 {
        let apart = self.place().abs_diff(other.place());
        let around = apart.min(12 - apart);
        around + u8::from(self.minor != other.minor)
    }
}

/// How much of each pitch class sound at one rate has, and what it is
/// heard through.
pub(super) struct Chroma {
    spectra: Spectra,
    /// The pitch class of every bin that is a note's.
    classes: Vec<Option<usize>>,
    heard: [f64; 12],
}

impl Chroma {
    /// Of nothing yet, for sound at `rate`.
    pub(super) fn new(rate: f32) -> Self {
        let width = rate / FRAME as f32;
        let classes = (0..FRAME / 2 + 1)
            .map(|bin| {
                let hz = bin as f32 * width;
                if hz <= 0.0 {
                    return None;
                }
                let note = (69.0 + 12.0 * (hz / A4_HZ).log2()).round() as i32;
                (LOWEST_NOTE..=HIGHEST_NOTE)
                    .contains(&note)
                    .then(|| note.rem_euclid(12) as usize)
            })
            .collect();
        Self {
            spectra: Spectra::new(FRAME),
            classes,
            heard: [0.0; 12],
        }
    }

    /// Adds what `samples` have.
    pub(super) fn hear(&mut self, samples: &[f32]) {
        if samples.len() < FRAME {
            return;
        }
        for frame in 0..=(samples.len() - FRAME) / HOP {
            let magnitudes = self.spectra.of(&samples[frame * HOP..frame * HOP + FRAME]);
            let mut heard = [0.0f64; 12];
            for (magnitude, class) in magnitudes.iter().zip(&self.classes) {
                if let Some(class) = class {
                    heard[*class] += f64::from(magnitude * magnitude);
                }
            }
            // Each frame as a share of itself: a loud bar does not drown
            // the quiet ones.
            let total: f64 = heard.iter().sum();
            if total > 1e-12 {
                for (sum, heard) in self.heard.iter_mut().zip(heard) {
                    *sum += (heard / total).sqrt();
                }
            }
        }
    }

    /// The key that fits best, and how clearly it does: how far its fit
    /// is ahead of the best key that shares fewer notes with it than a
    /// neighbour does, from 0 to 1. None of silence.
    pub(super) fn key(&self) -> Option<(Key, f32)> {
        if self.heard.iter().sum::<f64>() <= 0.0 {
            return None;
        }
        let heard = self.heard.map(|value| value as f32);
        let mut fits: Vec<(Key, f32)> = (0..24)
            .filter_map(Key::from_code)
            .map(|key| {
                let profile = if key.minor { &MINOR } else { &MAJOR };
                let turned: [f32; 12] =
                    std::array::from_fn(|class| profile[(class + 12 - key.tonic as usize) % 12]);
                (key, correlation(&heard, &turned))
            })
            .collect();
        fits.sort_by(|a, b| b.1.total_cmp(&a.1));
        let (best, fit) = fits[0];
        let rival = fits[1..]
            .iter()
            .find(|(key, _)| best.distance(*key) > 1)
            .map_or(0.0, |(_, fit)| *fit);
        Some((best, (fit - rival.max(0.0)).clamp(0.0, 1.0) * fit.max(0.0)))
    }
}

/// Pearson's correlation of two sets of twelve.
fn correlation(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let mean = |values: &[f32; 12]| values.iter().sum::<f32>() / 12.0;
    let (mean_a, mean_b) = (mean(a), mean(b));
    let (mut both, mut of_a, mut of_b) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(b) {
        let (a, b) = (a - mean_a, b - mean_b);
        both += a * b;
        of_a += a * a;
        of_b += b * b;
    }
    let scale = (of_a * of_b).sqrt();
    if scale <= f32::EPSILON {
        0.0
    } else {
        both / scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_keep_their_code_and_say_their_name() {
        for code in 0..24 {
            assert_eq!(Key::from_code(code).unwrap().code(), code);
        }
        assert_eq!(Key::from_code(24), None);
        assert_eq!(Key::new(6, true).name(), "F# minor");
        assert_eq!(Key::new(0, false).name(), "C major");
    }

    #[test]
    fn keys_are_as_far_apart_as_the_circle_of_fifths_puts_them() {
        let (c, g, d, a_minor, e_minor, f_sharp) = (
            Key::new(0, false),
            Key::new(7, false),
            Key::new(2, false),
            Key::new(9, true),
            Key::new(4, true),
            Key::new(6, false),
        );
        assert_eq!(c.distance(c), 0);
        assert_eq!(c.distance(g), 1);
        assert_eq!(g.distance(c), 1);
        assert_eq!(c.distance(d), 2);
        // The relative minor shares every note.
        assert_eq!(c.distance(a_minor), 1);
        assert_eq!(a_minor.distance(e_minor), 1);
        assert_eq!(c.distance(e_minor), 2);
        assert_eq!(c.distance(f_sharp), 6);
    }
}
