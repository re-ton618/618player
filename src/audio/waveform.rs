//! The shape of a whole file's sound, for a seek bar that draws it: how
//! loud each of [`BUCKETS`] equal stretches of it is. Read with a decoder
//! of its own, apart from the one that plays, by whoever asks, on the
//! thread that asks: the engine knows nothing of it.
//!
//! A stretch's loudness is the RMS of its samples, every channel's
//! together, and not their peak: a master pressed against full scale
//! peaks alike from end to end, and its RMS still tells a verse from a
//! chorus.
//!
//! What is kept while a file is read is as large for a day of sound as for
//! a second of it ([`Folding`]): the decoder's one packet, and at most
//! twice [`BUCKETS`] sums.

use std::path::Path;
use std::time::Duration;

use super::decoder::Decoder;

/// How many stretches a shape tells the loudness of, whatever the file's
/// length and whatever the width it is drawn at: some two a point of a
/// wide bar, and 2 KB a file kept.
pub(crate) const BUCKETS: usize = 1024;
/// The longest file a shape is read of, six hours: a longer one is not
/// decoded whole for a picture, and its bar stays a line.
const LONGEST_SECONDS: u64 = 6 * 60 * 60;
/// The frames a sum is of at first: it doubles each time the sums are
/// twice [`BUCKETS`].
const FIRST_SPAN: u64 = 16;
/// What is said of a file too long to read a shape of.
const TOO_LONG: &str = "the file is too long to draw";
/// What is said of a file that decodes to no frames.
const EMPTY: &str = "the file has no sound to draw";

/// How loud each of [`BUCKETS`] equal stretches of a file is, first to
/// last: its RMS, from 0 (silence) to 65 535 (full scale).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shape(Vec<u16>);

impl Shape {
    /// A shape of `levels`, when they are [`BUCKETS`] of them.
    pub(crate) fn of(levels: Vec<u16>) -> Option<Self> {
        (levels.len() == BUCKETS).then_some(Self(levels))
    }

    pub(crate) fn levels(&self) -> &[u16] {
        &self.0
    }
}

/// Reads the shape of the file at `path`, all of it. `go_on` is asked
/// before each packet is decoded: it may wait, which is how the reader is
/// slowed, and once it says no the read ends with no shape (`Ok(None)`).
pub(crate) fn read(path: &Path, mut go_on: impl FnMut() -> bool) -> Result<Option<Shape>, String> {
    let mut decoder = Decoder::open(path)?;
    // A file whose container tells it is too long is not decoded at all;
    // one that tells a wrong length is still caught by its frames.
    if decoder
        .duration()
        .is_some_and(|length| length > Duration::from_secs(LONGEST_SECONDS))
    {
        return Err(TOO_LONG.to_owned());
    }
    let mut folding = Folding::new();
    let mut most = None;
    loop {
        if !go_on() {
            return Ok(None);
        }
        let Some((format, samples)) = decoder.next()? else {
            break;
        };
        if format.channels == 0 {
            continue;
        }
        let most = *most.get_or_insert(u64::from(format.rate.max(1)) * LONGEST_SECONDS);
        for frame in samples.chunks_exact(format.channels) {
            let squares: f64 = frame.iter().map(|&sample| f64::from(sample).powi(2)).sum();
            let energy = squares / format.channels as f64;
            // A sample that is no number is silence, not a shape of none.
            folding.push(if energy.is_finite() { energy } else { 0.0 });
        }
        if folding.frames > most {
            return Err(TOO_LONG.to_owned());
        }
    }
    folding.finish().map(Some).ok_or_else(|| EMPTY.to_owned())
}

/// The energy of the frames read so far, in sums of `span` frames each.
/// Once there are twice [`BUCKETS`] of them they are folded two into one,
/// so a file's length need not be known before it is read, and is not
/// trusted where its container tells it.
struct Folding {
    /// The frames a full sum is of.
    span: u64,
    /// The mean squares of each frame's samples, summed; all full but the
    /// last.
    sums: Vec<f64>,
    /// The frames the last sum is of.
    filled: u64,
    frames: u64,
}

impl Folding {
    fn new() -> Self {
        Self {
            span: FIRST_SPAN,
            sums: Vec::with_capacity(2 * BUCKETS),
            filled: 0,
            frames: 0,
        }
    }

    /// Takes the next frame: `energy` is the mean of its samples' squares.
    fn push(&mut self, energy: f64) {
        if self.sums.is_empty() || self.filled == self.span {
            if self.sums.len() == 2 * BUCKETS {
                self.fold();
            }
            self.sums.push(0.0);
            self.filled = 0;
        }
        if let Some(last) = self.sums.last_mut() {
            *last += energy;
        }
        self.filled += 1;
        self.frames += 1;
    }

    /// Makes one sum of every two: called when all are full.
    fn fold(&mut self) {
        self.sums = self.sums.chunks(2).map(|pair| pair.iter().sum()).collect();
        self.sums.reserve(2 * BUCKETS - self.sums.len());
        self.span *= 2;
        self.filled = self.span;
    }

    /// The shape of what was taken: none of nothing. A stretch of the
    /// shape takes of each sum the part of it that lies in the stretch.
    fn finish(self) -> Option<Shape> {
        if self.frames == 0 {
            return None;
        }
        let (total, span) = (self.frames as f64, self.span as f64);
        let stretch = total / BUCKETS as f64;
        let levels = (0..BUCKETS)
            .map(|bucket| {
                let from = bucket as f64 * stretch;
                let to = from + stretch;
                let first = (from / span) as usize;
                let mut energy = 0.0;
                for (index, sum) in self.sums.iter().enumerate().skip(first) {
                    let start = index as f64 * span;
                    if start >= to {
                        break;
                    }
                    let end = (start + span).min(total);
                    let shared = to.min(end) - from.max(start);
                    if shared > 0.0 && end > start {
                        energy += sum * shared / (end - start);
                    }
                }
                let rms = (energy / stretch).sqrt();
                (rms.clamp(0.0, 1.0) * f64::from(u16::MAX)).round() as u16
            })
            .collect();
        Shape::of(levels)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    /// The level of a sound whose RMS is `rms`.
    fn level(rms: f64) -> i32 {
        (rms * f64::from(u16::MAX)).round() as i32
    }

    fn shape_of(energies: impl IntoIterator<Item = f64>) -> Shape {
        let mut folding = Folding::new();
        for energy in energies {
            folding.push(energy);
        }
        folding.finish().unwrap()
    }

    /// Whether every level of `levels` is within `slack` of `wanted`.
    fn all_near(levels: &[u16], wanted: i32, slack: i32) -> bool {
        levels
            .iter()
            .all(|&level| (i32::from(level) - wanted).abs() <= slack)
    }

    /// A mono 16-bit WAV at 8 kHz of `samples`.
    fn wav(samples: &[i16]) -> Vec<u8> {
        let (rate, size) = (8_000_u32, samples.len() as u32 * 2);
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(1_u16.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2).to_le_bytes());
        bytes.extend(2_u16.to_le_bytes());
        bytes.extend(16_u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(size.to_le_bytes());
        for sample in samples {
            bytes.extend(sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn a_shape_is_as_many_levels_whatever_the_length() {
        // Shorter than the levels, a length no span divides, and one that
        // is folded many times.
        for frames in [1, 100, 1_000, 123_457, 5_000_000] {
            let shape = shape_of((0..frames).map(|_| 0.25));
            assert_eq!(shape.levels().len(), BUCKETS, "{frames} frames");
            // The RMS of an even sound is the root of its energy.
            assert!(
                all_near(shape.levels(), level(0.5), 1),
                "{frames} frames: {:?}",
                &shape.levels()[..4]
            );
        }
        assert!(Folding::new().finish().is_none());
    }

    #[test]
    fn a_stretch_is_as_loud_as_its_own_part_of_the_file() {
        // Silence, then full scale, then a quarter of it: thirds, which
        // fall on no edge of a sum or of a level.
        let third = 100_000;
        let shape = shape_of((0..3 * third).map(|frame| match frame / third {
            0 => 0.0,
            1 => 1.0,
            _ => 0.0625,
        }));
        let levels = shape.levels();
        let edge = BUCKETS / 3;
        assert!(all_near(&levels[..edge - 1], 0, 0));
        assert!(all_near(&levels[edge + 2..2 * edge - 1], level(1.0), 1));
        assert!(all_near(&levels[2 * edge + 2..], level(0.25), 1));
    }

    #[test]
    fn what_is_kept_does_not_grow_with_the_file() {
        let mut folding = Folding::new();
        let mut most = 0;
        for _ in 0..20_000_000_u32 {
            folding.push(0.5);
            most = most.max(folding.sums.len());
        }
        assert_eq!(most, 2 * BUCKETS);
        assert_eq!(folding.sums.capacity(), 2 * BUCKETS);
        assert_eq!(folding.frames, 20_000_000);
        // Every sum but the last is of a whole span.
        let whole = (folding.sums.len() as u64 - 1) * folding.span;
        assert_eq!(whole + folding.filled, folding.frames);
    }

    #[test]
    fn a_file_is_read_whole_and_a_read_that_is_stopped_gives_none() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("sound.wav");
        // A second of silence, then a second of a square wave at half of
        // full scale.
        let samples: Vec<i16> = (0..16_000)
            .map(|frame| match (frame < 8_000, frame % 2) {
                (true, _) => 0,
                (false, 0) => i16::MAX / 2,
                (false, _) => -(i16::MAX / 2),
            })
            .collect();
        fs::write(&path, wav(&samples)).unwrap();

        let shape = read(&path, || true).unwrap().unwrap();
        let levels = shape.levels();
        // The sum the sound begins in is shared by the levels around it.
        assert!(all_near(&levels[..BUCKETS / 2 - 2], 0, 0));
        assert!(all_near(&levels[BUCKETS / 2 + 2..], level(0.5), 8));

        assert_eq!(read(&path, || false), Ok(None));
        let mut asked = 0;
        let stopped = read(&path, || {
            asked += 1;
            asked < 2
        });
        assert_eq!(stopped, Ok(None));
    }

    #[test]
    fn a_file_that_tells_it_is_too_long_is_not_decoded() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("long.wav");
        // A second of sound whose header tells seven hours of it.
        let mut bytes = wav(&[1_000; 8_000]);
        let told = 7 * 60 * 60 * 8_000 * 2_u32;
        bytes[4..8].copy_from_slice(&(36 + told).to_le_bytes());
        bytes[40..44].copy_from_slice(&told.to_le_bytes());
        fs::write(&path, bytes).unwrap();

        let mut asked = 0;
        let read = read(&path, || {
            asked += 1;
            true
        });
        assert_eq!(read, Err(TOO_LONG.to_owned()));
        assert_eq!(asked, 0);
    }

    #[test]
    fn a_file_that_is_no_sound_has_no_shape() {
        let directory = tempdir().unwrap();
        let missing = directory.path().join("missing.flac");
        assert!(read(&missing, || true).is_err());

        let text = directory.path().join("notes.wav");
        fs::write(&text, b"not a sound at all").unwrap();
        assert!(read(&text, || true).is_err());

        let empty = directory.path().join("empty.wav");
        fs::write(&empty, wav(&[])).unwrap();
        assert!(read(&empty, || true).is_err());
    }

    #[test]
    fn a_shape_is_of_as_many_levels_as_it_tells() {
        assert!(Shape::of(vec![0; BUCKETS]).is_some());
        assert!(Shape::of(vec![0; BUCKETS - 1]).is_none());
        assert!(Shape::of(Vec::new()).is_none());
    }
}
