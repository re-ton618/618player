//! How loud a whole file is and how high its peaks go, for playing songs
//! as loud as each other (ReplayGain). Apart from [`super::analysis`],
//! which hears two excerpts of a file unweighted: this is EBU R 128's
//! measure (ITU-R BS.1770), of every frame there is.
//!
//! What is measured is what two speakers are given of the file, as the
//! player folds it for them ([`super::convert`]), one channel being heard
//! from both: that is what nearly everyone hears. On a real surround output
//! a file of more channels plays somewhat louder than the others.
//!
//! The two are weighted as the ear hears them and taken in blocks of
//! 400 ms, one beginning every 100 ms. The loudness is the mean of those
//! that are neither silence nor far under the rest. What is kept of a file
//! is how many of its blocks were how loud ([`Blocks`]) and not the
//! loudness alone: an album's is that of all its songs' blocks together,
//! which no mean of its songs' loudnesses is.
//!
//! The peak is the highest the sound goes between the samples too (the
//! true peak), as that is what a resampler makes of it on the way to the
//! output. It is that of the file's own channels: no output can clip then,
//! as the fold never goes higher than the highest of them.
//!
//! [`VERSION`] counts what is told of the same file: a change that tells
//! it otherwise raises it, and every file is measured again.

use std::fs::File;
use std::path::Path;

use super::Format;
use super::convert::folded;
use super::decoder::Decoder;

/// The measure whose values these are.
pub(crate) const VERSION: u32 = 1;

/// Blocks no louder than this, in LUFS, are silence and count for nothing.
const SILENCE: f64 = -70.0;
/// Blocks this far under the mean of the rest are a pause in the music.
const PAUSE: f64 = -10.0;
/// What the weighting adds to a sound of 1 kHz, in LU.
const OFFSET: f64 = -0.691;
/// The blocks are counted in steps of this many LU, from [`SILENCE`] up.
const STEP: f64 = 0.1;
/// The steps there are: up to 10 LUFS, which no file reaches; what is
/// louder still counts for the last.
const STEPS: usize = 800;
/// A step and its count, as they are kept.
const KEPT_STEP: usize = 6;

/// A block is four of these, and a new one begins with each.
const HOPS_PER_SECOND: u32 = 10;
const HOPS_PER_BLOCK: usize = 4;

/// The places between two samples the true peak is looked for at, and the
/// samples each is told from, half of them on either side: with fewer, a
/// resampler goes higher than what is told.
const BETWEEN: usize = 3;
const TAPS: usize = 64;

/// No file has more channels than this: one that says so is not read.
const MOST_CHANNELS: usize = 32;
/// No sound is this far over full scale (1): a sample that says so, or
/// that is no number, is a broken float file's, and is silence here.
const LOUDEST: f32 = 1000.0;

/// What is told of a file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Measured {
    pub(crate) blocks: Blocks,
    /// The highest it goes, 1 being full scale.
    pub(crate) peak: f32,
}

/// Why nothing is told of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unmeasured {
    /// It was told to leave the file.
    Left,
    /// The file cannot even be opened: its drive is away or another
    /// program holds it, which may pass.
    Unreachable(String),
    /// The file is there and could not be decoded.
    Failed(String),
}

/// Measures the file at `path`, all of it. `cancelled` is asked between
/// packets: once it says so the file is left ([`Unmeasured::Left`]).
pub(crate) fn measure_file(
    path: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<Measured, Unmeasured> {
    let failed = |why: String| match File::open(path) {
        Ok(_) => Unmeasured::Failed(why),
        Err(error) => Unmeasured::Unreachable(error.to_string()),
    };
    let mut decoder = Decoder::open(path).map_err(failed)?;
    let mut measured = Measured {
        blocks: Blocks::default(),
        peak: 0.0,
    };
    let mut meter: Option<Meter> = None;
    loop {
        if cancelled() {
            return Err(Unmeasured::Left);
        }
        let Some((format, samples)) = decoder.next().map_err(failed)? else {
            break;
        };
        if format.channels > MOST_CHANNELS {
            return Err(Unmeasured::Failed("more channels than a file has".to_owned()));
        }
        // Another layout in the middle of a file (a chained stream) is
        // heard by a meter of its own.
        if meter.as_ref().is_none_or(|meter| meter.format != format)
            && let Some(mut last) = meter.replace(Meter::new(format))
        {
            last.finish(&mut measured);
        }
        if let Some(meter) = &mut meter {
            meter.hear(samples, &mut measured);
        }
    }
    let Some(mut meter) = meter else {
        return Err(Unmeasured::Failed("nothing to hear in it".to_owned()));
    };
    meter.finish(&mut measured);
    Ok(measured)
}

/// How many blocks were how loud: of a file or, added up, of an album.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Blocks(Vec<u32>);

impl Default for Blocks {
    fn default() -> Self {
        Self(vec![0; STEPS])
    }
}

impl Blocks {
    /// Counts a block of this weighted power.
    fn count(&mut self, power: f64) {
        let loudness = OFFSET + 10.0 * power.log10();
        // No number is no louder than silence either.
        if loudness > SILENCE {
            let step = ((loudness - SILENCE) / STEP) as usize;
            self.0[step.min(STEPS - 1)] += 1;
        }
    }

    /// Counts the blocks of `other` too.
    pub(crate) fn add(&mut self, other: &Self) {
        for (count, more) in self.0.iter_mut().zip(&other.0) {
            *count = count.saturating_add(*more);
        }
    }

    /// The loudness of them all, in LUFS; none of silence.
    pub(crate) fn loudness(&self) -> Option<f64> {
        let floor = self.mean_from(0)? + PAUSE;
        let first = ((floor - SILENCE) / STEP - 0.5).ceil().max(0.0) as usize;
        self.mean_from(first)
    }

    /// The loudness of the blocks of step `first` and up.
    fn mean_from(&self, first: usize) -> Option<f64> {
        let (mut power, mut blocks) = (0.0, 0u64);
        for (step, &count) in self.0.iter().enumerate().skip(first) {
            if count > 0 {
                let loudness = SILENCE + (step as f64 + 0.5) * STEP;
                power += f64::from(count) * 10.0_f64.powf((loudness - OFFSET) / 10.0);
                blocks += u64::from(count);
            }
        }
        (blocks > 0).then(|| OFFSET + 10.0 * (power / blocks as f64).log10())
    }

    /// The counts as they are kept: the steps that have any, each with how
    /// many. Under a kilobyte for nearly every song.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let counted = self.0.iter().enumerate().filter(|(_, count)| **count > 0);
        counted
            .flat_map(|(step, count)| {
                let [low, high] = (step as u16).to_le_bytes();
                let [a, b, c, d] = count.to_le_bytes();
                [low, high, a, b, c, d]
            })
            .collect()
    }

    /// The counts that were kept as `bytes`; none when they are not any.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut blocks = Self::default();
        let (steps, []) = bytes.as_chunks::<KEPT_STEP>() else {
            return None;
        };
        for &[low, high, a, b, c, d] in steps {
            let step = usize::from(u16::from_le_bytes([low, high]));
            *blocks.0.get_mut(step)? = u32::from_le_bytes([a, b, c, d]);
        }
        Some(blocks)
    }
}

/// Hears the frames of one layout.
struct Meter {
    format: Format,
    weighting: [Biquad; 2],
    /// What the filters hold of the two speakers' channels.
    held: [[[f64; 2]; 2]; 2],
    /// The frames of a hop, how many of the one under way were heard, and
    /// their power.
    hop: usize,
    heard: usize,
    power: f64,
    /// The hops that are over: the last few, and how many there were.
    hops: [f64; HOPS_PER_BLOCK],
    over: usize,
    peaks: Peaks,
}

impl Meter {
    fn new(format: Format) -> Self {
        Self {
            format,
            weighting: weighting(f64::from(format.rate)),
            held: Default::default(),
            hop: (format.rate.div_ceil(HOPS_PER_SECOND) as usize).max(1),
            heard: 0,
            power: 0.0,
            hops: [0.0; HOPS_PER_BLOCK],
            over: 0,
            peaks: Peaks::new(format.channels),
        }
    }

    fn hear(&mut self, samples: &[f32], measured: &mut Measured) {
        self.peaks.hear(samples, &mut measured.peak);
        let channels = self.format.channels;
        let mut rest = samples;
        while rest.len() >= channels {
            let frames = (self.hop - self.heard).min(rest.len() / channels);
            let (part, after) = rest.split_at(frames * channels);
            rest = after;
            let [left, right] = &mut self.held;
            let heard = || part.chunks_exact(channels).map(folded);
            self.power += power(&self.weighting, left, heard().map(|(left, _)| left));
            self.power += power(&self.weighting, right, heard().map(|(_, right)| right));
            self.heard += frames;
            if self.heard == self.hop {
                self.hop_over(&mut measured.blocks);
            }
        }
    }

    fn hop_over(&mut self, blocks: &mut Blocks) {
        self.hops[self.over % HOPS_PER_BLOCK] = std::mem::take(&mut self.power);
        self.over += 1;
        self.heard = 0;
        if self.over >= HOPS_PER_BLOCK {
            let power: f64 = self.hops.iter().sum();
            blocks.count(power / (HOPS_PER_BLOCK * self.hop) as f64);
        }
    }

    /// Nothing follows: the last samples are looked behind for a peak too.
    fn finish(&mut self, measured: &mut Measured) {
        let silence = vec![0.0; TAPS * self.format.channels];
        self.peaks.hear(&silence, &mut measured.peak);
    }
}

fn sound(sample: f32) -> f32 {
    // What is no number is not within it either.
    if sample.abs() <= LOUDEST { sample } else { 0.0 }
}

/// A filter of two poles and two zeros.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    fn step(&self, held: &mut [f64; 2], sample: f64) -> f64 {
        let out = self.b[0] * sample + held[0];
        held[0] = self.b[1] * sample - self.a[0] * out + held[1];
        held[1] = self.b[2] * sample - self.a[1] * out;
        out
    }
}

/// The weighting of BS.1770 at `rate`: what the head does to a sound (a
/// shelf over 1.5 kHz), then how little the ear hears of the bass. The
/// standard gives the filters at 48 kHz only; these are the analogue ones
/// they come from, made at any rate.
fn weighting(rate: f64) -> [Biquad; 2] {
    let shelf = {
        let k = (std::f64::consts::PI * 1_681.974_450_955_533 / rate).tan();
        let q = 0.707_175_236_955_419_6;
        let high = 10.0_f64.powf(3.999_843_853_973_347 / 20.0);
        let middle = high.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b: [
                (high + middle * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - middle * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        }
    };
    let bass = {
        let k = (std::f64::consts::PI * 38.135_470_876_024_44 / rate).tan();
        let q = 0.500_327_037_323_877_3;
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        }
    };
    [shelf, bass]
}

/// The power of `samples` through `filters`, summed.
fn power(
    filters: &[Biquad; 2],
    held: &mut [[f64; 2]; 2],
    samples: impl Iterator<Item = f32>,
) -> f64 {
    let [shelf, bass] = filters;
    let [in_shelf, in_bass] = held;
    let mut power = 0.0;
    for sample in samples {
        let shelved = shelf.step(in_shelf, f64::from(sound(sample)));
        let weighted = bass.step(in_bass, shelved);
        power += weighted * weighted;
    }
    // In silence what is held only ever halves: a number that small costs
    // the processor many times what another does.
    for held in held.iter_mut().flatten() {
        if held.abs() < 1e-30 {
            *held = 0.0;
        }
    }
    power
}

/// Looks for the highest the sound goes, at its samples and between them.
struct Peaks {
    /// What each of the samples around a place counts for there.
    between: [[f32; TAPS]; BETWEEN],
    /// The most a place between samples can be over the highest of them.
    most: f32,
    /// The last samples of each channel, which the next places are among
    /// too, and then the ones that are heard.
    lines: Vec<Vec<f32>>,
    /// What the sound is between them.
    places: Vec<f32>,
}

impl Peaks {
    fn new(channels: usize) -> Self {
        let between = std::array::from_fn(|place| {
            let after = (place + 1) as f64 / (BETWEEN + 1) as f64;
            let half = (TAPS / 2) as f64;
            let raw: [f64; TAPS] = std::array::from_fn(|tap| {
                // How far the sample is from the place.
                let apart = tap as f64 - (half - 1.0) - after;
                let turn = std::f64::consts::PI * apart;
                let window = (turn / (2.0 * half)).cos().powi(2);
                turn.sin() / turn * window
            });
            let whole: f64 = raw.iter().sum();
            raw.map(|weight| (weight / whole) as f32)
        });
        let most = between
            .iter()
            .map(|weights: &[f32; TAPS]| weights.iter().map(|weight| weight.abs()).sum())
            .fold(1.0, f32::max);
        Self {
            between,
            most,
            lines: vec![vec![0.0; TAPS - 1]; channels],
            places: Vec::new(),
        }
    }

    /// Raises `peak` to the highest `samples` go.
    fn hear(&mut self, samples: &[f32], peak: &mut f32) {
        let channels = self.lines.len();
        for (channel, line) in self.lines.iter_mut().enumerate() {
            line.extend(samples.iter().skip(channel).step_by(channels).map(|&sample| sound(sample)));
            let highest = line.iter().fold(0.0_f32, |highest, sample| highest.max(sample.abs()));
            *peak = peak.max(highest);
            // Nearly always the samples are too low for what is between
            // them to be the peak, and it is not worked out.
            if highest * self.most > *peak {
                for weights in &self.between {
                    self.places.clear();
                    self.places.resize(line.len() - (TAPS - 1), 0.0);
                    for (tap, weight) in weights.iter().enumerate() {
                        for (place, sample) in self.places.iter_mut().zip(&line[tap..]) {
                            *place += weight * sample;
                        }
                    }
                    *peak = self.places.iter().fold(*peak, |peak, place| peak.max(place.abs()));
                }
            }
            let heard = line.len() - (TAPS - 1);
            line.drain(..heard);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::f64::consts::TAU;

    use tempfile::tempdir;

    use super::super::convert::Converter;
    use super::*;

    /// `seconds` of a sine of `pitch` Hz as loud as `level` (1 being full
    /// scale), in every one of `channels`.
    pub(crate) fn sine(rate: u32, channels: usize, pitch: f64, level: f64, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .flat_map(|frame| {
                let sample = (frame as f64 * pitch * TAU / f64::from(rate)).sin() * level;
                std::iter::repeat_n(sample as f32, channels)
            })
            .collect()
    }

    /// What is told of `samples`, heard in uneven pieces.
    pub(crate) fn measured(rate: u32, channels: usize, samples: &[f32]) -> Measured {
        let mut measured = Measured {
            blocks: Blocks::default(),
            peak: 0.0,
        };
        let mut meter = Meter::new(Format { rate, channels });
        for piece in samples.chunks(1_153 * channels) {
            meter.hear(piece, &mut measured);
        }
        meter.finish(&mut measured);
        measured
    }

    pub(crate) fn loudness(rate: u32, channels: usize, samples: &[f32]) -> f64 {
        measured(rate, channels, samples).blocks.loudness().expect("it is no silence")
    }

    fn decibels(db: f64) -> f64 {
        10.0_f64.powf(db / 20.0)
    }

    fn assert_near(told: f64, wanted: f64, slack: f64) {
        assert!((told - wanted).abs() <= slack, "{told} is not {wanted}");
    }

    #[test]
    fn a_tone_is_as_loud_as_ebu_tech_3341_has_it_at_every_rate() {
        // Its first two cases: a stereo sine of 1 kHz at -23 dBFS is -23
        // LUFS, one at -33 is -33, to a tenth.
        for rate in [22_050, 44_100, 48_000, 96_000] {
            for level in [-23.0, -33.0] {
                let tone = sine(rate, 2, 1_000.0, decibels(level), 5.0);
                assert_near(loudness(rate, 2, &tone), level, 0.1);
            }
        }
    }

    #[test]
    fn quiet_parts_far_under_the_rest_and_silence_count_for_nothing() {
        // Tech 3341's cases 3 and 4: the tone at -23 between quieter ones.
        let tone = |level: f64, seconds: f64| sine(48_000, 2, 1_000.0, decibels(level), seconds);
        let paused = [tone(-36.0, 10.0), tone(-23.0, 60.0), tone(-36.0, 10.0)].concat();
        assert_near(loudness(48_000, 2, &paused), -23.0, 0.1);
        let faded = [tone(-72.0, 10.0), paused, tone(-72.0, 10.0)].concat();
        assert_near(loudness(48_000, 2, &faded), -23.0, 0.1);
        // Case 5: what is near enough to the rest does count.
        let moving = [tone(-26.0, 20.0), tone(-20.0, 20.1), tone(-26.0, 20.0)].concat();
        assert_near(loudness(48_000, 2, &moving), -23.0, 0.1);

        let silence = measured(48_000, 2, &vec![0.0; 48_000 * 4]);
        assert_eq!((silence.blocks.loudness(), silence.peak), (None, 0.0));
    }

    #[test]
    fn one_channel_is_as_loud_as_the_two_it_is_heard_from() {
        let mono = sine(44_100, 1, 1_000.0, 0.1, 3.0);
        let stereo = sine(44_100, 2, 1_000.0, 0.1, 3.0);
        assert_near(loudness(44_100, 1, &mono), loudness(44_100, 2, &stereo), 1e-9);
    }

    #[test]
    fn a_file_of_more_channels_is_as_loud_as_two_speakers_play_it_and_as_high_as_it_is() {
        for channels in [3, 5, 6, 8] {
            // Every channel its own tone, as loud as its place.
            let tones: Vec<Vec<f32>> = (1..=channels)
                .map(|place| sine(48_000, 1, 300.0 * place as f64, 0.1 * place as f64, 2.0))
                .collect();
            let file: Vec<f32> = (0..tones[0].len())
                .flat_map(|frame| tones.iter().map(move |tone| tone[frame]))
                .collect();
            let (from, to) = (Format { rate: 48_000, channels }, Format { rate: 48_000, channels: 2 });
            let mut played = Vec::new();
            Converter::new(from, to).unwrap().push(&file, &mut played);

            let told = measured(48_000, channels, &file);
            assert_near(told.blocks.loudness().unwrap(), loudness(48_000, 2, &played), 1e-9);
            // Its loudest channel is not heard on two speakers, or hardly:
            // on eight it is, and may not clip there either.
            let highest = f64::from(measured(48_000, 2, &played).peak);
            assert_near(f64::from(told.peak), 0.1 * channels as f64, 0.01);
            assert!(highest < f64::from(told.peak), "{highest}");
        }
    }

    #[test]
    fn the_peak_is_found_between_the_samples_too() {
        // A quarter of the rate, with every sample halfway up the wave:
        // the samples say 3 dB less than the sound goes.
        let samples: Vec<f32> = (0..44_100)
            .map(|frame| ((f64::from(frame) + 0.5) * TAU / 4.0).sin() as f32 * 0.5)
            .collect();
        let highest = samples.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert_near(f64::from(highest), 0.5 / 2.0_f64.sqrt(), 1e-4);
        // The edges of the tone go a little over it, as any cut wave does.
        let peak = f64::from(measured(44_100, 1, &samples).peak);
        assert!((0.495..0.56).contains(&peak), "{peak}");

        // A lone sample is a peak wherever it is: the last one as well.
        for place in [0, 2_000, 4_409] {
            let mut click = vec![0.0; 4_410 * 2];
            click[place * 2 + 1] = -0.75;
            assert_eq!(measured(44_100, 2, &click).peak, 0.75);
        }
    }

    #[test]
    fn the_peak_is_as_high_as_a_resampler_makes_the_sound_go() {
        // Noise cut off at half of full scale, as a master pressed against
        // it is: what it is resampled to goes far over its samples.
        let mut seed = 1_u64;
        let mut low = 0.0_f32;
        let samples: Vec<f32> = (0..88_200)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = (seed as i64 as f64 / i64::MAX as f64) as f32;
                low += (noise - low) * 0.2;
                (low * 8.0).clamp(-0.5, 0.5)
            })
            .collect();
        let told = f64::from(measured(44_100, 1, &samples).peak);
        let from = Format { rate: 44_100, channels: 1 };
        for rate in [48_000, 96_000] {
            let to = Format { rate, channels: 1 };
            let mut converter = Converter::new(from, to).unwrap();
            let mut out = Vec::new();
            converter.push(&samples, &mut out);
            converter.finish(&mut out);
            let highest = out.iter().fold(0.0_f32, |highest, sample| highest.max(sample.abs()));
            assert!(highest > 0.8, "{highest}");
            // To a third of a dB.
            assert!(f64::from(highest) < told * decibels(0.33), "{highest} at {rate}, told {told}");
        }
    }

    #[test]
    fn a_sample_that_is_no_sound_is_silence() {
        let mut tone = sine(48_000, 2, 1_000.0, 0.1, 3.0);
        let clean = measured(48_000, 2, &tone);
        for (place, broken) in [(48_000, f32::NAN), (60_001, f32::INFINITY), (70_000, 1e30)] {
            tone[place] = broken;
        }
        let told = measured(48_000, 2, &tone);
        assert_near(told.blocks.loudness().unwrap(), clean.blocks.loudness().unwrap(), 0.1);
        assert!(told.peak < 0.12, "{}", told.peak);
    }

    #[test]
    fn an_albums_loudness_is_that_of_all_its_blocks_and_no_mean_of_its_songs() {
        let loud = sine(48_000, 2, 1_000.0, decibels(-10.0), 30.0);
        let quiet = sine(48_000, 2, 1_000.0, decibels(-40.0), 60.0);
        let mut album = measured(48_000, 2, &loud).blocks;
        album.add(&measured(48_000, 2, &quiet).blocks);
        // The quiet song is so far under the loud one that it is a pause.
        assert_near(album.loudness().unwrap(), -10.0, 0.1);

        // As the songs would be, one after the other in one file.
        let near = sine(48_000, 2, 1_000.0, decibels(-15.0), 30.0);
        let mut album = measured(48_000, 2, &loud).blocks;
        album.add(&measured(48_000, 2, &near).blocks);
        let joined = loudness(48_000, 2, &[loud, near].concat());
        assert_near(album.loudness().unwrap(), joined, 0.05);
    }

    #[test]
    fn the_blocks_are_kept_as_they_were_counted_and_nonsense_is_none() {
        let tone = [
            sine(48_000, 2, 1_000.0, 0.5, 2.0),
            sine(48_000, 2, 300.0, 0.01, 2.0),
        ]
        .concat();
        let blocks = measured(48_000, 2, &tone).blocks;
        let kept = blocks.to_bytes();
        assert!(!kept.is_empty() && kept.len() < 1_024);
        assert_eq!(Blocks::from_bytes(&kept), Some(blocks));
        assert_eq!(Blocks::from_bytes(&[]), Some(Blocks::default()));
        assert_eq!(Blocks::from_bytes(&kept[1..]), None);
        assert_eq!(Blocks::from_bytes(&[0xff, 0xff, 1, 0, 0, 0]), None);
    }

    #[test]
    fn a_file_is_measured_whole_left_when_told_and_what_failed_is_told_apart() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("tone.wav");
        // Loud only in its last second: no excerpt from its middle.
        let samples = [
            sine(44_100, 1, 1_000.0, decibels(-50.0), 4.0),
            sine(44_100, 1, 1_000.0, decibels(-20.0), 1.0),
        ]
        .concat();
        std::fs::write(&path, crate::audio::test_wav(44_100, &samples)).unwrap();
        let told = measure_file(&path, &|| false).unwrap();
        assert_near(told.blocks.loudness().unwrap(), -20.0, 1.5);
        assert_near(f64::from(told.peak), 0.1, 0.002);

        assert_eq!(measure_file(&path, &|| true), Err(Unmeasured::Left));

        let gone = folder.path().join("gone.wav");
        assert!(matches!(measure_file(&gone, &|| false), Err(Unmeasured::Unreachable(_))));
        std::fs::write(&gone, b"no sound at all").unwrap();
        assert!(matches!(measure_file(&gone, &|| false), Err(Unmeasured::Failed(_))));
    }
}
