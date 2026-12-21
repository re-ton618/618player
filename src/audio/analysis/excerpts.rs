//! The excerpts of a file the analysis is told from: a stretch or two
//! from its middle, where a track is most itself, rather than the whole
//! of it. A fifth of a second of work a track instead of several.

use std::path::Path;
use std::time::Duration;

use super::super::decoder::Decoder;
use super::{Features, analyse};

/// How long an excerpt is.
const EXCERPT: Duration = Duration::from_secs(20);
/// Where in a track its excerpts start, as shares of it: past the
/// intro, and before the outro.
const STARTS: [f64; 2] = [0.30, 0.60];
/// A track shorter than this has one excerpt, from its middle.
const SHORT: Duration = Duration::from_secs(60);
/// Where the excerpts of a file that does not tell its length start.
const BLIND_START: Duration = Duration::from_secs(20);
/// No file has more channels than this: one that says so is not read.
const MOST_CHANNELS: usize = 32;
/// No sound is this far above full scale (1): a frame that says so, or
/// that is no number, is a broken float file's.
const LOUDEST: f32 = 1000.0;

/// Why a file's analysis told nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// It was told to leave the file.
    Left,
    /// The file could not be analysed, and why.
    Failed(String),
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

/// Reads the excerpts of the file at `path` and tells what they sound
/// like. `cancelled` is asked between packets: once it says so the file
/// is left ([`Failure::Left`]).
pub(crate) fn analyse_file(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<Features, Failure> {
    let mut decoder = Decoder::open(path)?;
    let starts: Vec<Duration> = match decoder.duration() {
        Some(length) if length < SHORT => {
            vec![length.saturating_sub(EXCERPT.min(length)) / 2]
        }
        Some(length) => STARTS
            .iter()
            .map(|share| length.mul_f64(*share))
            .collect(),
        None => vec![BLIND_START, BLIND_START + EXCERPT],
    };

    let mut rate = 0;
    let mut excerpts: Vec<Vec<f32>> = Vec::with_capacity(starts.len());
    for start in starts {
        // A file that cannot be sought is read on from where it is.
        let _ = decoder.seek(start);
        let (read_at, samples) = read(&mut decoder, cancelled)?;
        if samples.is_empty() {
            continue;
        }
        if rate == 0 {
            rate = read_at;
        }
        // An excerpt at another rate than the first is none of this
        // track's (a chained stream).
        if read_at == rate {
            excerpts.push(samples);
        }
    }
    let excerpts: Vec<&[f32]> = excerpts.iter().map(Vec::as_slice).collect();
    analyse(&excerpts, rate).ok_or_else(|| Failure::Failed("nothing to hear in it".to_owned()))
}

/// The next [`EXCERPT`] of the file, as the mean of its channels, and
/// the rate it is at; less at the file's end. A broken frame
/// ([`LOUDEST`]) is silence: the sums over an excerpt with one as large
/// as a float goes overflow, and some of what is told of it is no
/// number.
fn read(decoder: &mut Decoder, cancelled: &dyn Fn() -> bool) -> Result<(u32, Vec<f32>), Failure> {
    let mut samples = Vec::new();
    let mut rate = 0;
    loop {
        if cancelled() {
            return Err(Failure::Left);
        }
        let Some((format, frames)) = decoder.next()? else {
            break;
        };
        if format.channels > MOST_CHANNELS {
            return Err(Failure::Failed("more channels than a file has".to_owned()));
        }
        if rate == 0 {
            rate = format.rate;
            samples.reserve((EXCERPT.as_secs_f64() * f64::from(rate)) as usize);
        } else if format.rate != rate {
            break;
        }
        let wanted = (EXCERPT.as_secs_f64() * f64::from(rate)) as usize;
        samples.extend(
            frames
                .chunks_exact(format.channels)
                .take(wanted - samples.len())
                .map(|frame| frame.iter().sum::<f32>() / format.channels as f32)
                // What is no number is not within it either.
                .map(|mean| if mean.abs() <= LOUDEST { mean } else { 0.0 }),
        );
        if samples.len() >= wanted {
            break;
        }
    }
    Ok((rate, samples))
}
