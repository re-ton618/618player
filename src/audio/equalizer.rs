//! The equalizer: a gain and the balance between left and right, then
//! the bands of a [`Layout`] (5 to 31 of them, evenly spaced in pitch),
//! each a peaking filter of the Audio EQ
//! Cookbook (<https://www.w3.org/TR/audio-eq-cookbook/>), then the
//! parametric filters (up to [`MOST_FILTERS`] of them, each a peak or a
//! shelf of the cookbook with its own frequency and width), then a
//! compressor that brings the loud closer to the quiet, then a limiter
//! that holds what is over full scale back to it. The app plays the bands
//! or the filters, and sends the others at rest.
//!
//! A band's filter is also heard at its neighbours' frequencies, so the
//! filters are not simply given the bands' gains: theirs are worked out
//! ([`filter_gains`]) so that the curve of all of them together goes
//! through each band's gain at its own frequency. Every band lifted by
//! 6 dB is then 6 dB louder, not 10. A filter is as wide as its layout's
//! bands are apart, so the curve between two bands is level too.
//!
//! The engine sets a [`Curve`] ([`Control::set`]); the output's callback
//! plays it ([`Processor::process`]) without waiting or allocating, moving
//! to a new curve over a moment so that no change clicks: a gain a step
//! every [`STRIDE`] frames, and the filter it makes a frame at a time on
//! the way to that step. A flat curve leaves the samples as they are.
//!
//! A parametric [`Filter`] is given its own gain as it is. Its gain moves
//! as a band's does; its frequency and its width move with it while they
//! are near ([`NEAR_OCTAVES`]), and a filter that is to be another kind, or
//! far from where it is, first comes to rest and is the other one there.

use std::f64::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use super::Format;

/// The bands of the layout that has the most.
pub(crate) const MOST_BANDS: usize = 31;
/// The parametric filters there are at most.
pub(crate) const MOST_FILTERS: usize = 20;

/// How many bands there are, and where: two octaves apart, one, two
/// thirds of one or a third of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Layout {
    Five,
    #[default]
    Ten,
    Fifteen,
    ThirtyOne,
}

impl Layout {
    /// Every layout, from the fewest bands to the most.
    pub(crate) const ALL: [Self; 4] = [Self::Five, Self::Ten, Self::Fifteen, Self::ThirtyOne];

    /// Where each band is, in Hz, low to high.
    pub(crate) const fn frequencies(self) -> &'static [f32] {
        match self {
            Self::Five => &[63.0, 250.0, 1_000.0, 4_000.0, 16_000.0],
            Self::Ten => &[
                31.25, 62.5, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
            ],
            Self::Fifteen => &[
                25.0, 40.0, 63.0, 100.0, 160.0, 250.0, 400.0, 630.0, 1_000.0, 1_600.0, 2_500.0,
                4_000.0, 6_300.0, 10_000.0, 16_000.0,
            ],
            Self::ThirtyOne => &[
                20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0,
                400.0, 500.0, 630.0, 800.0, 1_000.0, 1_250.0, 1_600.0, 2_000.0, 2_500.0, 3_150.0,
                4_000.0, 5_000.0, 6_300.0, 8_000.0, 10_000.0, 12_500.0, 16_000.0, 20_000.0,
            ],
        }
    }

    /// How many bands it has.
    pub(crate) const fn count(self) -> usize {
        self.frequencies().len()
    }

    /// The layout of `count` bands.
    pub(crate) fn of_count(count: usize) -> Option<Self> {
        Self::ALL.into_iter().find(|layout| layout.count() == count)
    }

    /// How wide a band's filter is: 1.4 times what the bands are apart,
    /// with which bands lifted alike make a curve that is level to a
    /// third of a dB.
    const fn q(self) -> f64 {
        match self {
            Self::Five => 0.45,
            Self::Ten => 1.0,
            Self::Fifteen => 1.53,
            Self::ThirtyOne => 3.1,
        }
    }

    /// Its place in [`Self::ALL`], which names it where a number has to.
    fn index(self) -> u8 {
        self as u8
    }

    fn at(index: u8) -> Self {
        Self::ALL
            .get(usize::from(index))
            .copied()
            .unwrap_or_default()
    }
}

const _: () = assert!(Layout::ThirtyOne.count() == MOST_BANDS);
// The callback keeps which bands and which filters move as the bits of a
// `u32` each.
const _: () = assert!(MOST_BANDS <= u32::BITS as usize);
const _: () = assert!(MOST_FILTERS <= u32::BITS as usize);
/// The highest a filter sits, as a share of the output's rate: a band
/// above that plays there.
const HIGHEST_SHARE: f64 = 0.45;
/// The most a filter is given, in dB: what makes up for its neighbours
/// comes on top of its band's gain.
const MOST_FILTER_DB: f64 = 24.0;
/// The curve is at a band's gain when it is this close to it, in dB; it
/// is brought closer this many times at most.
const CLOSE_DB: f64 = 0.01;
const ROUNDS: usize = 4;
/// The rate [`peak_db`] measures a curve at.
const REFERENCE_RATE: f64 = 48_000.0;
/// Where [`peak_db`] looks: this many points an octave, from 20 Hz up to
/// 20 kHz.
const POINTS_PER_OCTAVE: u32 = 12;
const OCTAVES: u32 = 10;
/// Where [`filters_peak_db`] looks: a filter may be much narrower than a
/// band, so twice as many points an octave, and where each filter sits.
const FILTER_POINTS_PER_OCTAVE: u32 = 24;
/// How fast a filter's frequency and its Q move to the ones asked for, in
/// doublings: slow enough that a narrow filter's move is not heard as
/// steps, fast enough to follow a hand on a slider.
const OCTAVES_PER_SECOND: f64 = 8.0;
/// How far, in doublings, a filter's frequency or its Q moves while it
/// plays. Further than that, a move would be heard as a sweep: the filter
/// comes to rest and is the one asked for there.
const NEAR_OCTAVES: f64 = 1.0;
/// The frames played between two steps towards a new curve.
const STRIDE: usize = 32;
/// How fast a gain moves to the one asked for.
const DB_PER_SECOND: f32 = 120.0;
/// How long the filters go on after the curve went flat, for what still
/// rings in them.
const RING_OUT_SECONDS: f64 = 0.25;
/// Below this, what rings in a filter is nothing.
const QUIET: f64 = 1e-25;
/// How fast the balance moves to the one asked for: from one side to the
/// other in a quarter of a second.
const BALANCE_PER_SECOND: f32 = 8.0;
/// The limiter lets nothing over this: full scale.
const CEILING: f64 = 1.0;
/// After a peak the limiter keeps the level down this long, so that a low
/// note's next half wave finds it there, then lets it back up this slowly.
const LIMITER_HOLD_SECONDS: f64 = 0.02;
const LIMITER_RELEASE_SECONDS: f64 = 0.12;
/// This close to letting everything through, the limiter does.
const LIMITER_OPEN: f64 = 0.9999;
/// How wide, in dB, the compressor's bend around its threshold is: it
/// comes in over that much instead of at a corner.
const KNEE_DB: f64 = 6.0;
/// What the compressor takes silence for, in dB of full scale.
const SILENCE_DB: f64 = -120.0;
/// This close to lowering nothing, in dB, the compressor lowers nothing.
const COMPRESSOR_OPEN_DB: f64 = 0.001;

/// What a parametric filter does: lifts or lowers what is around its
/// frequency, or all that is below it, or all that is above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterKind {
    Peak,
    LowShelf,
    HighShelf,
}

impl FilterKind {
    /// Every kind, in the order they are offered.
    pub(crate) const ALL: [Self; 3] = [Self::Peak, Self::LowShelf, Self::HighShelf];
}

/// A parametric filter, in whole numbers, so that two curves of them are
/// the same or are not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) kind: FilterKind,
    /// Where it sits, in Hz: the middle of a peak, the half way of a
    /// shelf's slope.
    pub(crate) hz: u16,
    /// What it lifts or lowers by, in tenths of a dB.
    pub(crate) gain: i16,
    /// Its Q, in thousandths: how narrow a peak is, how steep a shelf.
    pub(crate) q: u16,
    /// It plays. Off, it keeps what it is set to.
    pub(crate) on: bool,
}

impl Filter {
    /// Where a filter may sit, in Hz.
    pub(crate) const HZ: (u16, u16) = (20, 20_000);
    /// How far a filter's gain goes each way: 24 dB, which is also the
    /// most a band's filter is given ([`MOST_FILTER_DB`]).
    pub(crate) const MOST_GAIN: i16 = 240;
    /// The Q a filter may have, in thousandths: 0.1 to 20.
    pub(crate) const Q: (u16, u16) = (100, 20_000);
    /// The Q of a peak that names none, and of a shelf that names none:
    /// the steepest that does not overshoot.
    pub(crate) const PEAK_Q: u16 = 1_000;
    pub(crate) const SHELF_Q: u16 = 707;

    /// The filter with each of its settings brought into its range.
    pub(crate) fn held(self) -> Self {
        Self {
            hz: self.hz.clamp(Self::HZ.0, Self::HZ.1),
            gain: self.gain.clamp(-Self::MOST_GAIN, Self::MOST_GAIN),
            q: self.q.clamp(Self::Q.0, Self::Q.1),
            ..self
        }
    }

    /// Whether it changes the sound: it is on, and lifts or lowers.
    pub(crate) fn plays(&self) -> bool {
        self.on && self.gain != 0
    }

    /// The filter as one number, which the callback reads whole: its
    /// kind (from 1, so that no filter is 0), then its frequency, its Q
    /// and its gain, 16 bits each.
    fn packed(self) -> u64 {
        let kind = match self.kind {
            FilterKind::Peak => 1,
            FilterKind::LowShelf => 2,
            FilterKind::HighShelf => 3,
        };
        kind << 48
            | u64::from(self.hz) << 32
            | u64::from(self.q) << 16
            | u64::from(self.gain as u16)
    }

    /// The filter [`Self::packed`] made `bits` of; none of 0.
    fn unpacked(bits: u64) -> Option<Self> {
        let kind = match bits >> 48 {
            1 => FilterKind::Peak,
            2 => FilterKind::LowShelf,
            3 => FilterKind::HighShelf,
            _ => return None,
        };
        Some(Self {
            kind,
            hz: (bits >> 32) as u16,
            gain: bits as u16 as i16,
            q: (bits >> 16) as u16,
            on: true,
        })
    }
}

impl Default for Filter {
    /// A peak in the middle of what is heard, that lifts nothing yet.
    fn default() -> Self {
        Self {
            kind: FilterKind::Peak,
            hz: 1_000,
            gain: 0,
            q: Self::PEAK_Q,
            on: true,
        }
    }
}

/// What the equalizer plays; its gains are in tenths of a dB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Curve {
    /// The level before the bands.
    pub(crate) gain: i16,
    pub(crate) layout: Layout,
    /// The gain of each band of the layout, low to high; the rest are 0.
    pub(crate) bands: [i16; MOST_BANDS],
    /// Where the sound sits, in percent: 0 in the middle, -100 all on the
    /// left, 100 all on the right. The side it leans away from is lowered.
    pub(crate) balance: i8,
    /// Peaks over full scale are held to it instead of clipping.
    pub(crate) limiter: bool,
    /// How what is loud is brought closer to what is quiet, when it is.
    pub(crate) compression: Option<Compression>,
    /// The parametric filters that play, each in its place among them.
    pub(crate) filters: [Option<Filter>; MOST_FILTERS],
}

/// What a compressor does: of what is louder than `threshold`, it lets
/// through one part in `ratio`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Compression {
    /// In tenths of a dB of full scale: 0 or below.
    pub(crate) threshold: i16,
    /// In tenths: 30 is 3 to 1. At 10 nothing is lowered.
    pub(crate) ratio: u16,
    /// How fast it lowers the level when the sound gets loud, and lets it
    /// back up after, in milliseconds.
    pub(crate) attack: u16,
    pub(crate) release: u16,
}

impl Default for Compression {
    fn default() -> Self {
        Self {
            threshold: -180,
            ratio: 30,
            attack: 10,
            release: 150,
        }
    }
}

impl Curve {
    /// Nothing changes: the samples go through as they are.
    pub(crate) const FLAT: Self = Self {
        gain: 0,
        layout: Layout::Ten,
        bands: [0; MOST_BANDS],
        balance: 0,
        limiter: false,
        compression: None,
        filters: [None; MOST_FILTERS],
    };

    /// It changes nothing of the sound, which goes through as it is: with
    /// nothing lifted the limiter has nothing to hold, and how the bands
    /// are laid out is not heard ([`Processor`]).
    pub(crate) fn is_at_rest(&self) -> bool {
        self.gain == 0
            && self.bands.iter().all(|&band| band == 0)
            && self.balance == 0
            && self.compression.is_none()
            && !self.filters.iter().flatten().any(Filter::plays)
    }
}

/// The highest point of the curve `bands` of `layout` make, in dB above
/// the level; 0 when nothing is lifted. Lowering the level by it keeps
/// what was not clipping from clipping.
pub(crate) fn peak_db(layout: Layout, bands: &[i16; MOST_BANDS]) -> f32 {
    let gains = filter_gains(layout, bands, REFERENCE_RATE);
    if gains.iter().all(|gain| *gain == 0.0) {
        return 0.0;
    }
    let sections = sections(layout, &gains, REFERENCE_RATE);
    let sections = &sections[..layout.count()];
    let grid = (0..=OCTAVES * POINTS_PER_OCTAVE)
        .map(|point| 20.0 * 2f64.powf(f64::from(point) / f64::from(POINTS_PER_OCTAVE)));
    let centers = (0..layout.count()).map(|band| center(layout, band, REFERENCE_RATE));
    grid.chain(centers)
        .map(|hz| curve_db(sections, hz, REFERENCE_RATE))
        .fold(0.0, f64::max) as f32
}

/// The highest point of the curve the `filters` that play make together,
/// in dB above the level; 0 when none lifts anything. Each filter adds its
/// own gain: where two meet, the curve is at both.
pub(crate) fn filters_peak_db(filters: &[Option<Filter>; MOST_FILTERS]) -> f32 {
    let (centers, sections) = playing(filters);
    if sections.is_empty() {
        return 0.0;
    }
    let grid = (0..=OCTAVES * FILTER_POINTS_PER_OCTAVE)
        .map(|point| 20.0 * 2f64.powf(f64::from(point) / f64::from(FILTER_POINTS_PER_OCTAVE)));
    grid.chain(centers)
        .map(|hz| curve_db(&sections, hz, REFERENCE_RATE))
        .fold(0.0, f64::max) as f32
}

/// Where each of the `filters` that play sits at the rate [`peak_db`]
/// measures at, and the section each makes there.
fn playing(filters: &[Option<Filter>; MOST_FILTERS]) -> (Vec<f64>, Vec<Section>) {
    filters
        .iter()
        .flatten()
        .filter(|filter| filter.plays())
        .map(|filter| {
            let voice = Voice::of(filter.held(), REFERENCE_RATE);
            (voice.hz, voice.section(REFERENCE_RATE))
        })
        .unzip()
}

/// What `curve`'s bands and filters do to a tone of each of `tones`, in
/// dB, at the rate [`peak_db`] measures at: its shape, without its gain,
/// as the Equalizer tab draws it.
pub(crate) fn response_db(curve: &Curve, tones: &[f64]) -> Vec<f32> {
    let gains = filter_gains(curve.layout, &curve.bands, REFERENCE_RATE);
    let mut all = playing(&curve.filters).1;
    if gains.iter().any(|gain| *gain != 0.0) {
        let bands = sections(curve.layout, &gains, REFERENCE_RATE);
        all.extend(&bands[..curve.layout.count()]);
    }
    tones
        .iter()
        .map(|hz| curve_db(&all, *hz, REFERENCE_RATE) as f32)
        .collect()
}

/// Where the filter of `band` of `layout` sits at `rate`.
fn center(layout: Layout, band: usize, rate: f64) -> f64 {
    f64::from(layout.frequencies()[band]).min(rate * HIGHEST_SHARE)
}

/// A second order filter: `y = b0 x + b1 x1 + b2 x2 - a1 y1 - a2 y2`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Section {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Section {
    /// Changes nothing: the filter of a band its layout does not have.
    const THROUGH: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// The cookbook's peaking filter: `db` at `hz`, as wide as `q` has
    /// it, nothing far from it. At 0 dB it changes nothing.
    fn peak(hz: f64, db: f64, q: f64, rate: f64) -> Self {
        let turn = TAU * hz / rate;
        let amplitude = 10f64.powf(db / 40.0);
        let alpha = turn.sin() / (2.0 * q);
        let cosine = turn.cos();
        let a0 = 1.0 + alpha / amplitude;
        Self {
            b0: (1.0 + alpha * amplitude) / a0,
            b1: -2.0 * cosine / a0,
            b2: (1.0 - alpha * amplitude) / a0,
            a1: -2.0 * cosine / a0,
            a2: (1.0 - alpha / amplitude) / a0,
        }
    }

    /// The cookbook's shelf: `db` below `hz` (a low shelf) or above it (a
    /// `high` one), half of it at `hz`, nothing on the other side; `q`
    /// is how steep it gets there. At 0 dB it changes nothing. A high shelf
    /// is a low one seen from the other end: its cosine turns.
    fn shelf(high: bool, hz: f64, db: f64, q: f64, rate: f64) -> Self {
        let turn = TAU * hz / rate;
        let amplitude = 10f64.powf(db / 40.0);
        let side = if high { -1.0 } else { 1.0 };
        let cosine = side * turn.cos();
        let slope = 2.0 * amplitude.sqrt() * turn.sin() / (2.0 * q);
        let (more, less) = (amplitude + 1.0, amplitude - 1.0);
        let a0 = more + less * cosine + slope;
        Self {
            b0: amplitude * (more - less * cosine + slope) / a0,
            b1: side * 2.0 * amplitude * (less - more * cosine) / a0,
            b2: amplitude * (more - less * cosine - slope) / a0,
            a1: side * -2.0 * (less + more * cosine) / a0,
            a2: (more + less * cosine - slope) / a0,
        }
    }

    /// What a frame adds to each of its numbers on the way to `end` in
    /// `frames` of them. Every filter on that way is one that settles, as
    /// both ends are.
    fn rise(&self, end: &Self, frames: f64) -> Self {
        Self {
            b0: (end.b0 - self.b0) / frames,
            b1: (end.b1 - self.b1) / frames,
            b2: (end.b2 - self.b2) / frames,
            a1: (end.a1 - self.a1) / frames,
            a2: (end.a2 - self.a2) / frames,
        }
    }

    /// Moves it by what [`Self::rise`] found a frame adds.
    fn add(&mut self, rise: &Self) {
        self.b0 += rise.b0;
        self.b1 += rise.b1;
        self.b2 += rise.b2;
        self.a1 += rise.a1;
        self.a2 += rise.a2;
    }

    /// What the filter does to a tone of `hz`, in dB.
    fn response(&self, hz: f64, rate: f64) -> f64 {
        let turn = TAU * hz / rate;
        let (sine, cosine) = turn.sin_cos();
        let (sine2, cosine2) = (2.0 * turn).sin_cos();
        let power = |c0: f64, c1: f64, c2: f64| {
            let real = c0 + c1 * cosine + c2 * cosine2;
            let imaginary = c1 * sine + c2 * sine2;
            real * real + imaginary * imaginary
        };
        10.0 * (power(self.b0, self.b1, self.b2) / power(1.0, self.a1, self.a2)).log10()
    }
}

/// The filter of `band` of `layout` at `rate`, given `db`.
fn section(layout: Layout, band: usize, db: f64, rate: f64) -> Section {
    Section::peak(center(layout, band, rate), db, layout.q(), rate)
}

/// The filters of `layout`'s bands at `rate`, each given its gain of
/// `gains`.
fn sections(layout: Layout, gains: &[f64; MOST_BANDS], rate: f64) -> [Section; MOST_BANDS] {
    std::array::from_fn(|band| {
        if band < layout.count() {
            section(layout, band, gains[band], rate)
        } else {
            Section::THROUGH
        }
    })
}

/// What `sections` together do to a tone of `hz`, in dB.
fn curve_db(sections: &[Section], hz: f64, rate: f64) -> f64 {
    sections
        .iter()
        .map(|section| section.response(hz, rate))
        .sum()
}

/// The gains, in dB, to give the filters of `layout`'s bands at `rate` so
/// that their curve is at each of `bands`' gains at that band's frequency:
/// what the neighbours add there is taken off. A first guess takes every
/// filter to add its share in proportion to its gain; it is then
/// corrected by how far the curve it makes is off, a few times.
fn filter_gains(layout: Layout, bands: &[i16; MOST_BANDS], rate: f64) -> [f64; MOST_BANDS] {
    let count = layout.count();
    let asked: [f64; MOST_BANDS] = std::array::from_fn(|band| {
        if band < count {
            f64::from(bands[band]) / 10.0
        } else {
            0.0
        }
    });
    if asked.iter().all(|db| *db == 0.0) {
        return asked;
    }
    // What a dB of each band's filter (a column) adds at each band's
    // frequency (a row).
    let mut shares = [[0.0; MOST_BANDS]; MOST_BANDS];
    for band in 0..count {
        let section = section(layout, band, 1.0, rate);
        for (at, row) in shares.iter_mut().enumerate().take(count) {
            row[band] = section.response(center(layout, at, rate), rate);
        }
    }
    // At a low rate the highest bands sit on one another and cannot be
    // told apart: each filter then takes its band's gain as it is.
    let Some(mut gains) = solve(shares, asked, count) else {
        return asked;
    };
    for _ in 0..ROUNDS {
        gains = gains.map(|gain| gain.clamp(-MOST_FILTER_DB, MOST_FILTER_DB));
        let sections = sections(layout, &gains, rate);
        let short: [f64; MOST_BANDS] = std::array::from_fn(|band| {
            if band < count {
                asked[band] - curve_db(&sections[..count], center(layout, band, rate), rate)
            } else {
                0.0
            }
        });
        if short.iter().all(|db| db.abs() < CLOSE_DB) {
            break;
        }
        let Some(more) = solve(shares, short, count) else {
            break;
        };
        for (gain, more) in gains.iter_mut().zip(more) {
            *gain += more;
        }
    }
    gains.map(|gain| gain.clamp(-MOST_FILTER_DB, MOST_FILTER_DB))
}

/// The first `count` of the `x` of `matrix · x = right`, the rest 0; none
/// when the rows do not tell the unknowns apart.
fn solve(
    mut matrix: [[f64; MOST_BANDS]; MOST_BANDS],
    mut right: [f64; MOST_BANDS],
    count: usize,
) -> Option<[f64; MOST_BANDS]> {
    for column in 0..count {
        let pivot = (column..count).max_by(|a, b| {
            matrix[*a][column]
                .abs()
                .total_cmp(&matrix[*b][column].abs())
        })?;
        if matrix[pivot][column].abs() < 1e-9 {
            return None;
        }
        matrix.swap(column, pivot);
        right.swap(column, pivot);
        for row in column + 1..count {
            let factor = matrix[row][column] / matrix[column][column];
            for at in column..count {
                matrix[row][at] -= factor * matrix[column][at];
            }
            right[row] -= factor * right[column];
        }
    }
    let mut found = [0.0; MOST_BANDS];
    for row in (0..count).rev() {
        let known: f64 = (row + 1..count).map(|at| matrix[row][at] * found[at]).sum();
        found[row] = (right[row] - known) / matrix[row][row];
    }
    Some(found)
}

/// A parametric filter as the callback plays it: where it sits at the
/// output's rate, its Q and its gain, in dB.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Voice {
    kind: FilterKind,
    hz: f64,
    q: f64,
    gain: f32,
}

impl Voice {
    /// A filter that was never asked for: nothing is heard of it.
    const REST: Self = Self {
        kind: FilterKind::Peak,
        hz: 1_000.0,
        q: 1.0,
        gain: 0.0,
    };

    /// `filter` at `rate`: as a band's, it sits no higher than
    /// [`HIGHEST_SHARE`] of it.
    fn of(filter: Filter, rate: f64) -> Self {
        Self {
            kind: filter.kind,
            hz: f64::from(filter.hz).min(rate * HIGHEST_SHARE),
            q: f64::from(filter.q) / 1_000.0,
            gain: f32::from(filter.gain) / 10.0,
        }
    }

    /// The section it makes at `rate`.
    fn section(&self, rate: f64) -> Section {
        let db = f64::from(self.gain);
        match self.kind {
            FilterKind::Peak => Section::peak(self.hz, db, self.q, rate),
            FilterKind::LowShelf => Section::shelf(false, self.hz, db, self.q, rate),
            FilterKind::HighShelf => Section::shelf(true, self.hz, db, self.q, rate),
        }
    }

    /// Whether `asked` is too far from it for its frequency and its Q to
    /// move there while it plays: another kind, or more than
    /// [`NEAR_OCTAVES`] away.
    fn far_from(&self, asked: &Self) -> bool {
        let apart = |now: f64, asked: f64| (asked / now).log2().abs() > NEAR_OCTAVES;
        self.kind != asked.kind || apart(self.hz, asked.hz) || apart(self.q, asked.q)
    }
}

/// The curve asked for, where the callback reads it: the layout (its
/// place among them), then the gain and each band's filter's, in dB, and
/// the balance, from -1 to 1, as the bits of `f32`s; then each parametric
/// filter as [`Filter::packed`] has it, 0 where none plays.
pub(super) struct Control {
    layout: AtomicU8,
    gain: AtomicU32,
    filters: [AtomicU32; MOST_BANDS],
    voices: [AtomicU64; MOST_FILTERS],
    balance: AtomicU32,
    limiter: AtomicBool,
    /// The compressor is on; its threshold in dB, its ratio, and its
    /// attack and release in milliseconds.
    compressing: AtomicBool,
    compression: [AtomicU32; 4],
}

impl Control {
    /// Flat.
    pub(super) fn new() -> Self {
        Self {
            layout: AtomicU8::new(Layout::Ten as u8),
            gain: AtomicU32::new(0.0_f32.to_bits()),
            filters: [const { AtomicU32::new(0.0_f32.to_bits()) }; MOST_BANDS],
            voices: [const { AtomicU64::new(0) }; MOST_FILTERS],
            balance: AtomicU32::new(0.0_f32.to_bits()),
            limiter: AtomicBool::new(false),
            compressing: AtomicBool::new(false),
            compression: [const { AtomicU32::new(0.0_f32.to_bits()) }; 4],
        }
    }

    /// Has an output of `rate` play `curve` from now on.
    pub(super) fn set(&self, curve: Curve, rate: u32) {
        let gains = filter_gains(curve.layout, &curve.bands, f64::from(rate));
        self.layout.store(curve.layout.index(), Ordering::Relaxed);
        let gain = f32::from(curve.gain) / 10.0;
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
        for (filter, gain) in self.filters.iter().zip(gains) {
            let gain = if gain.is_finite() { gain as f32 } else { 0.0 };
            filter.store(gain.to_bits(), Ordering::Relaxed);
        }
        for (voice, filter) in self.voices.iter().zip(curve.filters) {
            let bits = filter
                .filter(Filter::plays)
                .map_or(0, |filter| filter.held().packed());
            voice.store(bits, Ordering::Relaxed);
        }
        let balance = f32::from(curve.balance.clamp(-100, 100)) / 100.0;
        self.balance.store(balance.to_bits(), Ordering::Relaxed);
        self.limiter.store(curve.limiter, Ordering::Relaxed);
        if let Some(compression) = curve.compression {
            let asked = [
                f32::from(compression.threshold) / 10.0,
                f32::from(compression.ratio) / 10.0,
                f32::from(compression.attack),
                f32::from(compression.release),
            ];
            for (slot, asked) in self.compression.iter().zip(asked) {
                slot.store(asked.to_bits(), Ordering::Relaxed);
            }
        }
        self.compressing
            .store(curve.compression.is_some(), Ordering::Relaxed);
    }
}

/// The callback's compressor: what it is asked, and how far it lowers the
/// level now.
struct Compressor {
    on: bool,
    /// In dB of full scale.
    threshold: f64,
    /// The share of what is over the threshold that is taken off: none
    /// at a ratio of 1, nearly all of it at 20.
    slope: f64,
    /// The attack and the release asked for, in milliseconds, and the
    /// share of the way each goes in a frame.
    times: [f32; 2],
    attack: f64,
    release: f64,
    /// How far the level is lowered now, in dB: 0 or below.
    reduction: f64,
}

impl Compressor {
    fn new() -> Self {
        Self {
            on: false,
            threshold: 0.0,
            slope: 0.0,
            times: [0.0; 2],
            attack: 1.0,
            release: 1.0,
            reduction: 0.0,
        }
    }

    /// Takes up what `control` asks of it, for an output of `rate`.
    fn follow(&mut self, control: &Control, rate: f64) {
        self.on = control.compressing.load(Ordering::Relaxed);
        if !self.on {
            return;
        }
        let [threshold, ratio, attack, release] = std::array::from_fn(|at| {
            f32::from_bits(control.compression[at].load(Ordering::Relaxed))
        });
        self.threshold = f64::from(threshold);
        self.slope = 1.0 - 1.0 / f64::from(ratio).max(1.0);
        if self.times != [attack, release] {
            self.times = [attack, release];
            let pace = |milliseconds: f32| {
                1.0 - (-1.0 / (f64::from(milliseconds.max(0.1)) / 1_000.0 * rate)).exp()
            };
            self.attack = pace(attack);
            self.release = pace(release);
        }
    }

    /// What a frame whose loudest sample is `peak` is to be multiplied
    /// by: the level follows the sound at the attack's pace when it has
    /// to come down, at the release's when it may go back up.
    fn factor(&mut self, peak: f64) -> f64 {
        let wanted = if self.on {
            let level = (20.0 * peak.log10()).max(SILENCE_DB);
            let over = level - self.threshold;
            if over <= -KNEE_DB / 2.0 {
                0.0
            } else if over < KNEE_DB / 2.0 {
                -self.slope * (over + KNEE_DB / 2.0).powi(2) / (2.0 * KNEE_DB)
            } else {
                -self.slope * over
            }
        } else {
            0.0
        };
        let pace = if wanted < self.reduction {
            self.attack
        } else {
            self.release
        };
        self.reduction += (wanted - self.reduction) * pace;
        if !self.reduction.is_finite() || (wanted == 0.0 && self.reduction > -COMPRESSOR_OPEN_DB) {
            self.reduction = 0.0;
        }
        if self.reduction == 0.0 {
            1.0
        } else {
            10f64.powf(self.reduction / 20.0)
        }
    }
}

/// The callback's equalizer: the curve that plays now, on its way to the
/// one asked for, and what rings in its filters.
pub(super) struct Processor {
    rate: f64,
    channels: usize,
    /// The gain now, in dB, and as the factor it is.
    gain: f32,
    level: f64,
    /// The layout whose bands play now.
    layout: Layout,
    /// Each band's filter's gain at the end of this stride, in dB, the
    /// section it makes there, and the section that plays now.
    filters: [f32; MOST_BANDS],
    ends: [Section; MOST_BANDS],
    sections: [Section; MOST_BANDS],
    /// The bands whose filters move in this stride, a bit each, and what
    /// a frame adds to the section of each. A section moves a frame at a
    /// time: it is as large as what its filter lifts by where the filter
    /// is high or wide, and a step of it is heard.
    bands_moving: u32,
    rises: [Section; MOST_BANDS],
    /// What each filter holds of the frames before, a channel after
    /// another.
    delays: Vec<[[f64; 2]; MOST_BANDS]>,
    /// The frames the bands' filters still play for: none once every band
    /// has been at rest long enough for nothing to ring in them.
    bands_left: usize,
    /// Each parametric filter as it is at the end of this stride, the
    /// section it makes there, the section that plays now, and what it
    /// holds of the frames before, a channel after another.
    voices: [Voice; MOST_FILTERS],
    voice_ends: [Section; MOST_FILTERS],
    voice_sections: [Section; MOST_FILTERS],
    voice_delays: Vec<[[f64; 2]; MOST_FILTERS]>,
    /// The filters that move in this stride and what a frame adds to the
    /// section of each, as the bands have them.
    moving: u32,
    voice_rises: [Section; MOST_FILTERS],
    /// The frames each parametric filter still plays for, as the bands
    /// do, and how many of them there are to play: up to the last that
    /// does.
    voice_left: [usize; MOST_FILTERS],
    reach: usize,
    /// How far a gain moves in a stride, in dB.
    step: f32,
    /// The most a filter's frequency or its Q is multiplied or divided by
    /// in a stride.
    glide: f64,
    /// The balance now, from -1 to 1, and how far it moves in a stride.
    balance: f32,
    balance_step: f32,
    compressor: Compressor,
    /// The limiter is to hold peaks back.
    limit: bool,
    /// What the limiter lets through now, 1 when everything; the frames
    /// it stays there for, and how many of them are left; and the share
    /// of the way back up it goes in a frame.
    limiting: f64,
    hold: usize,
    hold_left: usize,
    release: f64,
    /// The frames the filters go on for once the curve is flat, and how
    /// many of them are left.
    ring_out: usize,
    left: usize,
    /// Flat, and nothing rings: the samples are left alone.
    resting: bool,
}

impl Processor {
    pub(super) fn new(format: Format) -> Self {
        let rate = f64::from(format.rate);
        Self {
            rate,
            channels: format.channels,
            gain: 0.0,
            level: 1.0,
            layout: Layout::Ten,
            filters: [0.0; MOST_BANDS],
            ends: sections(Layout::Ten, &[0.0; MOST_BANDS], rate),
            sections: sections(Layout::Ten, &[0.0; MOST_BANDS], rate),
            bands_moving: 0,
            rises: [Section::THROUGH; MOST_BANDS],
            delays: vec![[[0.0; 2]; MOST_BANDS]; format.channels],
            bands_left: 0,
            voices: [Voice::REST; MOST_FILTERS],
            voice_ends: [Section::THROUGH; MOST_FILTERS],
            voice_sections: [Section::THROUGH; MOST_FILTERS],
            voice_delays: vec![[[0.0; 2]; MOST_FILTERS]; format.channels],
            moving: 0,
            voice_rises: [Section::THROUGH; MOST_FILTERS],
            voice_left: [0; MOST_FILTERS],
            reach: 0,
            step: DB_PER_SECOND * STRIDE as f32 / format.rate as f32,
            glide: 2f64.powf(OCTAVES_PER_SECOND * STRIDE as f64 / rate),
            balance: 0.0,
            balance_step: BALANCE_PER_SECOND * STRIDE as f32 / format.rate as f32,
            compressor: Compressor::new(),
            limit: false,
            limiting: 1.0,
            hold: (LIMITER_HOLD_SECONDS * rate) as usize,
            hold_left: 0,
            release: 1.0 - (-1.0 / (LIMITER_RELEASE_SECONDS * rate)).exp(),
            ring_out: (RING_OUT_SECONDS * rate) as usize,
            left: 0,
            resting: true,
        }
    }

    /// Plays the whole frames of `samples` through the curve `control`
    /// asks for, a step closer to it every [`STRIDE`] frames.
    pub(super) fn process(&mut self, control: &Control, samples: &mut [f32]) {
        if self.channels == 0 {
            return;
        }
        for stride in samples.chunks_mut(STRIDE * self.channels) {
            let (from, leaning) = (self.level, f64::from(self.balance));
            if !self.approach(control) {
                continue;
            }
            // The level and the balance move a frame at a time: a step of
            // them is heard.
            let frames = (stride.len() / self.channels).max(1) as f64;
            let rise = (self.level - from) / frames;
            let lean = (f64::from(self.balance) - leaning) / frames;
            let (mut level, mut balance) = (from, leaning);
            let count = if self.bands_left > 0 {
                self.layout.count()
            } else {
                0
            };
            let bands_moved = self.bands_moving;
            let band_moving = move |band: &usize| bands_moved & (1 << band) != 0;
            for band in (0..count).filter(band_moving) {
                self.rises[band] = self.sections[band].rise(&self.ends[band], frames);
            }
            let (reach, moved) = (self.reach, self.moving);
            let moving = move |slot: &usize| moved & (1 << slot) != 0;
            for slot in (0..reach).filter(moving) {
                self.voice_rises[slot] =
                    self.voice_sections[slot].rise(&self.voice_ends[slot], frames);
            }
            for frame in stride.chunks_exact_mut(self.channels) {
                level += rise;
                balance += lean;
                if bands_moved != 0 {
                    for band in (0..count).filter(band_moving) {
                        self.sections[band].add(&self.rises[band]);
                    }
                }
                if moved != 0 {
                    for slot in (0..reach).filter(moving) {
                        self.voice_sections[slot].add(&self.voice_rises[slot]);
                    }
                }
                let sides = self.sides(balance);
                let delays = self.delays.iter_mut().zip(&mut self.voice_delays);
                for (channel, (sample, (delays, voice_delays))) in
                    frame.iter_mut().zip(delays).enumerate()
                {
                    let side = sides.get(channel).copied().unwrap_or(1.0);
                    let mut value = f64::from(*sample) * level * side;
                    let bands = self.sections[..count].iter().zip(delays);
                    let voices = self.voice_sections[..reach].iter().zip(voice_delays);
                    for (section, delay) in bands.chain(voices) {
                        let out = section.b0 * value + delay[0];
                        delay[0] = section.b1 * value - section.a1 * out + delay[1];
                        delay[1] = section.b2 * value - section.a2 * out;
                        value = out;
                    }
                    *sample = value as f32;
                }
                self.compress(frame);
                self.hold_back(frame);
            }
            // Each section that moved is where its filter is, to the
            // last bit.
            for band in (0..count).filter(band_moving) {
                self.sections[band] = self.ends[band];
            }
            for slot in (0..reach).filter(moving) {
                self.voice_sections[slot] = self.voice_ends[slot];
            }
            // Silence fades towards numbers too small to be worked with
            // fast; what is not a number would stay for good.
            let held = self.delays.iter_mut().flatten();
            for delay in held.chain(self.voice_delays.iter_mut().flatten()).flatten() {
                if !(delay.is_finite() && delay.abs() >= QUIET) {
                    *delay = 0.0;
                }
            }
        }
    }

    /// What the left and the right channel keep at `balance`: the side it
    /// leans away from is lowered, the other left as it is. One channel
    /// has no sides.
    fn sides(&self, balance: f64) -> [f64; 2] {
        if self.channels < 2 {
            return [1.0; 2];
        }
        [(1.0 - balance).min(1.0), (1.0 + balance).min(1.0)]
    }

    /// The compressor: every channel of a frame is lowered alike, by what
    /// its loudest sample asks.
    fn compress(&mut self, frame: &mut [f32]) {
        if !self.compressor.on && self.compressor.reduction == 0.0 {
            return;
        }
        let peak = frame
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        let factor = self.compressor.factor(f64::from(peak));
        if factor != 1.0 {
            for sample in frame {
                *sample = (f64::from(*sample) * factor) as f32;
            }
        }
    }

    /// The limiter: a frame whose loudest sample is over full scale is
    /// brought down to it at once, every channel alike, and so are the
    /// frames after it, less and less, once it has held a moment. Only
    /// the peak that brought it down is cut; what follows keeps its shape.
    fn hold_back(&mut self, frame: &mut [f32]) {
        let peak = frame
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        let peak = f64::from(peak);
        if self.limit && peak * self.limiting > CEILING {
            self.limiting = CEILING / peak;
            self.hold_left = self.hold;
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
        } else if self.limiting < 1.0 {
            self.limiting += (1.0 - self.limiting) * self.release;
            if self.limiting > LIMITER_OPEN {
                self.limiting = 1.0;
            }
        }
        if self.limiting < 1.0 {
            for sample in frame {
                *sample = (f64::from(*sample) * self.limiting) as f32;
            }
        }
    }

    /// Moves the curve a step towards the one asked for; false when it is
    /// flat and at rest, with nothing to play the samples through.
    fn approach(&mut self, control: &Control) -> bool {
        let asked = f32::from_bits(control.gain.load(Ordering::Relaxed));
        if self.gain != asked {
            self.gain = toward(self.gain, asked, self.step);
            self.level = 10f64.powf(f64::from(self.gain) / 20.0);
        }
        let mut flat = self.gain == 0.0;
        // Another layout's bands are elsewhere: this one's filters come
        // to rest first, then the bands are the other's.
        let layout = Layout::at(control.layout.load(Ordering::Relaxed));
        let leaving = layout != self.layout;
        let mut still = true;
        self.bands_moving = 0;
        for band in 0..self.layout.count() {
            let asked = if leaving {
                0.0
            } else {
                f32::from_bits(control.filters[band].load(Ordering::Relaxed))
            };
            if self.filters[band] != asked {
                self.filters[band] = toward(self.filters[band], asked, self.step);
                self.ends[band] =
                    section(self.layout, band, f64::from(self.filters[band]), self.rate);
                self.bands_moving |= 1 << band;
            }
            still &= self.filters[band] == 0.0;
        }
        // The other layout's once the last of this one's filters has
        // played its way to rest: the stride after it got there.
        if leaving && still && self.bands_moving == 0 {
            self.layout = layout;
            self.sections = sections(layout, &[0.0; MOST_BANDS], self.rate);
            self.ends = self.sections;
            // What rang in a band this layout does not have is not for
            // the next one that has it.
            for delays in &mut self.delays {
                delays[layout.count()..].fill([0.0; 2]);
            }
        }
        // The bands' filters play on while any is lifted or lowered, and
        // for what rings in them after.
        if !still {
            self.bands_left = self.ring_out;
        } else if self.bands_left > 0 {
            self.bands_left = self.bands_left.saturating_sub(STRIDE);
            if self.bands_left == 0 {
                self.delays.fill([[0.0; 2]; MOST_BANDS]);
            }
        }
        flat &= still;
        self.reach = 0;
        self.moving = 0;
        for slot in 0..MOST_FILTERS {
            let asked = Filter::unpacked(control.voices[slot].load(Ordering::Relaxed));
            flat &= self.follow(slot, asked);
            if self.voice_left[slot] > 0 {
                self.reach = slot + 1;
            }
        }
        let asked = f32::from_bits(control.balance.load(Ordering::Relaxed));
        if self.balance != asked {
            self.balance = toward(self.balance, asked, self.balance_step);
        }
        flat &= self.balance == 0.0;
        // A compressor changes the sound of a flat curve too.
        self.compressor.follow(control, self.rate);
        flat &= !self.compressor.on;
        // Flat, nothing was lifted: the limiter only lets back up what it
        // still holds down.
        self.limit = !flat && control.limiter.load(Ordering::Relaxed);
        if !flat {
            self.left = self.ring_out;
            self.resting = false;
            return true;
        }
        if self.resting {
            return false;
        }
        if self.left == 0 && self.limiting >= 1.0 && self.compressor.reduction == 0.0 {
            self.delays.fill([[0.0; 2]; MOST_BANDS]);
            self.voice_delays.fill([[0.0; 2]; MOST_FILTERS]);
            self.bands_left = 0;
            self.voice_left = [0; MOST_FILTERS];
            self.reach = 0;
            self.hold_left = 0;
            self.resting = true;
            return false;
        }
        self.left = self.left.saturating_sub(STRIDE);
        true
    }

    /// Moves the parametric filter of `slot` a step towards `asked`, or
    /// to rest when none is; true when it is at rest. At rest nothing is
    /// heard of it, and it is the filter asked for at once. While it plays,
    /// its frequency and its Q move to ones that are near; for another
    /// kind, or ones that are far, it comes to rest first.
    fn follow(&mut self, slot: usize, asked: Option<Filter>) -> bool {
        let asked = asked.map(|filter| Voice::of(filter, self.rate));
        let before = self.voices[slot];
        let mut voice = before;
        match asked {
            Some(asked) if voice.gain == 0.0 => {
                voice = Voice {
                    gain: toward(0.0, asked.gain, self.step),
                    ..asked
                };
            }
            Some(asked) if voice.far_from(&asked) => {
                voice.gain = toward(voice.gain, 0.0, self.step);
            }
            Some(asked) => {
                voice.hz = glide(voice.hz, asked.hz, self.glide);
                voice.q = glide(voice.q, asked.q, self.glide);
                voice.gain = toward(voice.gain, asked.gain, self.step);
            }
            None => voice.gain = toward(voice.gain, 0.0, self.step),
        }
        if voice != before {
            self.voices[slot] = voice;
            self.voice_ends[slot] = voice.section(self.rate);
            self.moving |= 1 << slot;
        }
        // It plays on while it lifts or lowers, and for what rings in it
        // after.
        if voice.gain != 0.0 {
            self.voice_left[slot] = self.ring_out;
        } else if self.voice_left[slot] > 0 {
            self.voice_left[slot] = self.voice_left[slot].saturating_sub(STRIDE);
            if self.voice_left[slot] == 0 {
                for delays in &mut self.voice_delays {
                    delays[slot] = [0.0; 2];
                }
            }
        }
        voice.gain == 0.0
    }
}

/// `now`, multiplied or divided by at most `factor` on its way to
/// `asked`.
fn glide(now: f64, asked: f64, factor: f64) -> f64 {
    if asked > now {
        asked.min(now * factor)
    } else {
        asked.max(now / factor)
    }
}

/// `now`, at most `step` closer to `asked`.
fn toward(now: f32, asked: f32, step: f32) -> f32 {
    if !asked.is_finite() {
        return now;
    }
    if (asked - now).abs() <= step {
        asked
    } else {
        now + step.copysign(asked - now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: Format = Format {
        rate: 48_000,
        channels: 2,
    };

    /// The bands of a layout, of the gains `db` in whole dB.
    fn bands<const N: usize>(db: [i16; N]) -> [i16; MOST_BANDS] {
        std::array::from_fn(|band| db.get(band).map_or(0, |db| db * 10))
    }

    /// A second of a tone of `hz` on both channels, at half of full scale.
    fn tone(hz: f32) -> Vec<f32> {
        (0..FORMAT.rate)
            .flat_map(|frame| {
                let sample = 0.5 * (std::f32::consts::TAU * hz * frame as f32 / 48_000.0).sin();
                [sample, sample]
            })
            .collect()
    }

    /// A second of a tone of 1 kHz as [`tone`] makes one, each sample to
    /// its last bit: what is off in a sample is heard through a filter
    /// that lifts the highs, as a bend the tone does not have.
    fn clean_tone() -> Vec<f32> {
        (0..FORMAT.rate)
            .flat_map(|frame| {
                let turn = TAU * 1_000.0 * f64::from(frame) / f64::from(FORMAT.rate);
                [(0.5 * turn.sin()) as f32; 2]
            })
            .collect()
    }

    /// How loud the last half of `samples` is against that of `before`, in
    /// dB.
    fn change_db(before: &[f32], samples: &[f32]) -> f32 {
        let power = |samples: &[f32]| {
            samples[samples.len() / 2..]
                .iter()
                .map(|sample| sample * sample)
                .sum::<f32>()
        };
        10.0 * (power(samples) / power(before)).log10()
    }

    /// A list of parametric filters, each in its place.
    fn filters<const N: usize>(list: [Filter; N]) -> [Option<Filter>; MOST_FILTERS] {
        std::array::from_fn(|slot| list.get(slot).copied())
    }

    /// A filter of `kind` at `hz`, of `db` and a Q of `q`.
    fn filter(kind: FilterKind, hz: u16, db: f32, q: f32) -> Filter {
        Filter {
            kind,
            hz,
            gain: (db * 10.0).round() as i16,
            q: (q * 1_000.0).round() as u16,
            on: true,
        }
    }

    /// The curve of the parametric filters of `list`, with nothing else.
    fn parametric<const N: usize>(list: [Filter; N]) -> Curve {
        Curve {
            filters: filters(list),
            ..Curve::FLAT
        }
    }

    /// What the filters of `list` do together to a tone of `hz`, in dB.
    fn heard_db(list: &[Filter], hz: f64) -> f32 {
        let rate = f64::from(FORMAT.rate);
        list.iter()
            .filter(|filter| filter.plays())
            .map(|filter| Voice::of(*filter, rate).section(rate).response(hz, rate))
            .sum::<f64>() as f32
    }

    /// How far the left channel of `out` bends from one frame to the
    /// next, at most, after the two frames `before` it: the largest
    /// change of its step. A tone bends by its height times the square of
    /// its turn a frame; a step in it bends it by the step.
    fn sharpest_bend(before: [f32; 2], out: &[f32]) -> f32 {
        let left = out.chunks(FORMAT.channels).map(|frame| frame[0]);
        left.fold((before, 0.0_f32), |([first, second], sharpest), sample| {
            let bend = (sample - 2.0 * second + first).abs();
            ([second, sample], sharpest.max(bend))
        })
        .1
    }

    /// The last two frames of the left channel of `out`.
    fn last_two(out: &[f32]) -> [f32; 2] {
        let frame = |back: usize| out[out.len() - back * FORMAT.channels];
        [frame(2), frame(1)]
    }

    /// `curve`, played through from the start of `samples`.
    fn played(curve: Curve, samples: &[f32]) -> Vec<f32> {
        let control = Control::new();
        control.set(curve, FORMAT.rate);
        let mut processor = Processor::new(FORMAT);
        let mut out = samples.to_vec();
        processor.process(&control, &mut out);
        out
    }

    #[test]
    fn the_curve_goes_through_each_band_s_gain_at_its_frequency() {
        let ten = [
            bands([6, 5, 3, 1, 0, 0, 0, 0, 0, 0]),
            bands([4, 3, 1, -1, -2, 0, 2, 3, 4, 4]),
            bands([0, 0, 0, 0, 12, 0, 0, 0, 0, 0]),
            bands([-12, 0, 0, 0, 0, 0, 0, 0, 0, 12]),
        ];
        for layout in Layout::ALL {
            let count = layout.count();
            // Every band lifted alike, one in the middle lifted alone, and
            // a slope from the lowest lifted to the highest lowered.
            let mut settings = vec![
                std::array::from_fn(|band| if band < count { 60 } else { 0 }),
                std::array::from_fn(|band| if band == count / 2 { 120 } else { 0 }),
                std::array::from_fn(|band| {
                    if band < count {
                        60 - (120 * band / (count - 1)) as i16
                    } else {
                        0
                    }
                }),
            ];
            if layout == Layout::Ten {
                settings.extend(ten);
            }
            for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
                for asked in &settings {
                    let gains = filter_gains(layout, asked, rate);
                    let sections = sections(layout, &gains, rate);
                    for (band, asked) in asked.iter().enumerate().take(count) {
                        let hz = center(layout, band, rate);
                        let heard = curve_db(&sections[..count], hz, rate);
                        let asked = f64::from(*asked) / 10.0;
                        assert!(
                            (heard - asked).abs() < 0.05,
                            "{layout:?} at {rate} Hz, band {band}: {heard} for {asked}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn bands_lifted_alike_are_that_much_louder_and_nothing_lifted_has_no_peak() {
        let ten = Layout::Ten;
        assert_eq!(peak_db(ten, &[0; MOST_BANDS]), 0.0);
        // Lowered bands lift nothing but the little by which the curve
        // overshoots between them.
        assert!(peak_db(ten, &bands([-6, -3, 0, 0, 0, 0, 0, 0, -2, -4])) < 0.5);
        let peak = peak_db(ten, &bands([6, 5, 3, 1, 0, 0, 0, 0, 0, 0]));
        assert!((6.0..7.0).contains(&peak), "{peak}");
        // However many bands there are, the curve between them is level.
        for layout in Layout::ALL {
            let peak = peak_db(layout, &bands([6; MOST_BANDS]));
            assert!((6.0..6.6).contains(&peak), "{layout:?}: {peak}");
        }
    }

    #[test]
    fn a_low_rate_whose_bands_meet_still_has_its_gains() {
        let low = [
            filter_gains(Layout::Ten, &bands([0, 0, 0, 0, 0, 0, 3, 3, 3, 3]), 8_000.0),
            filter_gains(Layout::ThirtyOne, &bands([3; MOST_BANDS]), 32_000.0),
        ];
        for gains in low {
            assert!(gains.iter().all(|gain| gain.is_finite()));
            assert!(gains.iter().all(|gain| gain.abs() <= MOST_FILTER_DB));
        }
    }

    #[test]
    fn another_layout_takes_over_once_the_filters_are_at_rest() {
        let lifted = tone(1_000.0);
        let control = Control::new();
        let mut processor = Processor::new(FORMAT);
        control.set(
            Curve {
                bands: bands([0, 0, 0, 0, 0, 6, 0, 0, 0, 0]),
                ..Curve::FLAT
            },
            FORMAT.rate,
        );
        let mut out = lifted.clone();
        processor.process(&control, &mut out);
        assert!((change_db(&lifted, &out) - 6.0).abs() < 0.1);

        // 1 kHz is the eighteenth of 31 bands: lowered there, the tone
        // is, with no step on the way from one layout to the other.
        let mut thirds = [0; MOST_BANDS];
        thirds[17] = -60;
        assert_eq!(Layout::ThirtyOne.frequencies()[17], 1_000.0);
        control.set(
            Curve {
                layout: Layout::ThirtyOne,
                bands: thirds,
                ..Curve::FLAT
            },
            FORMAT.rate,
        );
        let last = out[out.len() - FORMAT.channels];
        let mut out = lifted.clone();
        processor.process(&control, &mut out);
        assert_eq!(processor.layout, Layout::ThirtyOne);
        let change = change_db(&lifted, &out);
        assert!((change + 6.0).abs() < 0.1, "{change}");
        let largest = out
            .chunks(FORMAT.channels)
            .map(|frame| frame[0])
            .fold((last, 0.0_f32), |(previous, largest), sample| {
                (sample, largest.max((sample - previous).abs()))
            })
            .1;
        // A tone twice as high as the one that came in steps this far
        // from a frame to the next.
        assert!(largest < 0.14, "{largest}");

        // At rest, a layout is taken up at once.
        let control = Control::new();
        let mut processor = Processor::new(FORMAT);
        control.set(
            Curve {
                layout: Layout::Five,
                ..Curve::FLAT
            },
            FORMAT.rate,
        );
        let mut out = lifted.clone();
        processor.process(&control, &mut out);
        assert_eq!(processor.layout, Layout::Five);
        assert_eq!(out, lifted);
    }

    #[test]
    fn a_flat_curve_leaves_the_samples_as_they_are() {
        let samples = tone(440.0);
        assert_eq!(played(Curve::FLAT, &samples), samples);
    }

    #[test]
    fn a_band_lifts_its_own_tone_and_leaves_the_far_ones() {
        let curve = Curve {
            bands: bands([0, 0, 0, 0, 0, 6, 0, 0, 0, 0]),
            ..Curve::FLAT
        };
        let lifted = tone(1_000.0);
        let change = change_db(&lifted, &played(curve, &lifted));
        assert!((change - 6.0).abs() < 0.1, "{change}");
        for hz in [62.5, 250.0, 4_000.0, 16_000.0] {
            let far = tone(hz);
            let change = change_db(&far, &played(curve, &far));
            assert!(change.abs() < 0.1, "{hz} Hz: {change}");
        }
    }

    #[test]
    fn the_gain_moves_to_the_one_asked_for_without_a_step() {
        let level = vec![0.5_f32; FORMAT.rate as usize * FORMAT.channels];
        let out = played(
            Curve {
                gain: -120,
                ..Curve::FLAT
            },
            &level,
        );
        let largest = out
            .chunks(FORMAT.channels)
            .map(|frame| frame[0])
            .fold((0.5_f32, 0.0_f32), |(previous, largest), sample| {
                (sample, largest.max((sample - previous).abs()))
            })
            .1;
        assert!(largest < 0.001, "{largest}");
        let quieter = 0.5 * 10f32.powf(-12.0 / 20.0);
        assert!((out[out.len() - 1] - quieter).abs() < 1e-5);
    }

    #[test]
    fn flat_again_the_filters_ring_out_and_rest() {
        let control = Control::new();
        let mut processor = Processor::new(FORMAT);
        control.set(
            Curve {
                bands: bands([6, 0, 0, 0, 0, -6, 0, 0, 0, 3]),
                ..Curve::FLAT
            },
            FORMAT.rate,
        );
        let samples = tone(100.0);
        let mut lifted = samples.clone();
        processor.process(&control, &mut lifted);
        assert_ne!(lifted, samples);
        assert!(!processor.resting);

        // Flat again: after the move back and the ring out, the samples
        // are the feed's own.
        control.set(Curve::FLAT, FORMAT.rate);
        let mut settling = samples.clone();
        processor.process(&control, &mut settling);
        assert!(processor.resting);
        let mut flat = samples.clone();
        processor.process(&control, &mut flat);
        assert_eq!(flat, samples);
    }

    #[test]
    fn the_balance_lowers_the_side_it_leans_away_from() {
        let samples = tone(440.0);
        let last = samples.len() - FORMAT.channels;
        let leaning = |balance: i8| {
            let curve = Curve {
                balance,
                ..Curve::FLAT
            };
            played(curve, &samples)
        };

        // All the way left, the right is silent and the left as it was.
        let left = leaning(-100);
        assert_eq!(left[last], samples[last]);
        assert_eq!(left[last + 1], 0.0);
        // Half way right, the left is at half and the right as it was.
        let right = leaning(50);
        assert!((right[last] - 0.5 * samples[last]).abs() < 1e-6);
        assert_eq!(right[last + 1], samples[last + 1]);
        // It gets there without a step.
        let largest = left
            .chunks(FORMAT.channels)
            .zip(samples.chunks(FORMAT.channels))
            .map(|(out, source)| (out[1], source[1]))
            .fold((0.0_f32, 0.0_f32), |(before, largest), (out, source)| {
                let off = out - source;
                (off, largest.max((off - before).abs()))
            })
            .1;
        assert!(largest < 0.04, "{largest}");

        // One channel has no sides.
        let control = Control::new();
        control.set(
            Curve {
                balance: -100,
                ..Curve::FLAT
            },
            FORMAT.rate,
        );
        let mut processor = Processor::new(Format {
            rate: FORMAT.rate,
            channels: 1,
        });
        let mut mono = samples.clone();
        processor.process(&control, &mut mono);
        assert_eq!(mono, samples);
    }

    #[test]
    fn the_limiter_holds_what_is_lifted_over_full_scale_and_keeps_its_shape() {
        let samples = tone(440.0);
        let lifted = Curve {
            gain: 120,
            ..Curve::FLAT
        };
        let peak = |samples: &[f32]| samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));

        // Without it, a tone at half of full scale lifted 12 dB is at
        // twice full scale.
        assert!(peak(&played(lifted, &samples)) > 1.9);

        let control = Control::new();
        control.set(
            Curve {
                limiter: true,
                ..lifted
            },
            FORMAT.rate,
        );
        let mut processor = Processor::new(FORMAT);
        let mut held = samples.clone();
        processor.process(&control, &mut held);
        assert!(peak(&held) <= 1.0, "{}", peak(&held));
        // Held, the tone is a tone at full scale, not one with its tops
        // cut: as loud as a sine of that height.
        let settled = &held[held.len() / 2..];
        let loudness = (settled.iter().map(|s| s * s).sum::<f32>() / settled.len() as f32).sqrt();
        assert!((peak(settled) - 1.0).abs() < 0.01, "{}", peak(settled));
        assert!((loudness - 0.5_f32.sqrt()).abs() < 0.01, "{loudness}");

        // Flat again, it lets the level back up and rests.
        control.set(Curve::FLAT, FORMAT.rate);
        for _ in 0..2 {
            let mut settling = samples.clone();
            processor.process(&control, &mut settling);
        }
        assert!(processor.resting);
        let mut flat = samples.clone();
        processor.process(&control, &mut flat);
        assert_eq!(flat, samples);
    }

    #[test]
    fn the_compressor_lowers_what_is_over_its_threshold_and_leaves_the_rest() {
        let compressed = |compression| Curve {
            compression: Some(compression),
            ..Curve::FLAT
        };
        let squeeze = Compression::default();

        // A tone 12 dB over the threshold, at 3 to 1, comes down by up to
        // 8 dB: less, as it is only that loud at its tops.
        let loud = tone(440.0);
        let change = change_db(&loud, &played(compressed(squeeze), &loud));
        assert!((-8.2..-5.5).contains(&change), "{change}");
        // A ratio of 1 lowers nothing, and neither does a tone under the
        // threshold.
        let even = Compression {
            ratio: 10,
            ..squeeze
        };
        assert_eq!(played(compressed(even), &loud), loud);
        let quiet: Vec<f32> = loud.iter().map(|sample| sample * 0.1).collect();
        assert_eq!(played(compressed(squeeze), &quiet), quiet);
        // A higher ratio lowers more.
        let hard = Compression {
            ratio: 200,
            ..squeeze
        };
        let harder = change_db(&loud, &played(compressed(hard), &loud));
        assert!(harder < change - 2.0, "{harder} against {change}");

        // It comes in at the attack's pace, without a step.
        let out = played(compressed(squeeze), &loud);
        let largest = out
            .chunks(FORMAT.channels)
            .zip(loud.chunks(FORMAT.channels))
            .map(|(out, source)| out[0] - source[0])
            .fold((0.0_f32, 0.0_f32), |(before, largest), off| {
                (off, largest.max((off - before).abs()))
            })
            .1;
        assert!(largest < 0.03, "{largest}");

        // Off again, the level comes back up and it rests.
        let control = Control::new();
        control.set(compressed(squeeze), FORMAT.rate);
        let mut processor = Processor::new(FORMAT);
        let mut out = loud.clone();
        processor.process(&control, &mut out);
        assert!(!processor.resting);
        control.set(Curve::FLAT, FORMAT.rate);
        for _ in 0..3 {
            let mut settling = loud.clone();
            processor.process(&control, &mut settling);
        }
        assert!(processor.resting);
        let mut flat = loud.clone();
        processor.process(&control, &mut flat);
        assert_eq!(flat, loud);
    }

    #[test]
    fn a_filter_lifts_its_own_frequency_by_its_own_gain() {
        use FilterKind::Peak;
        let source = tone(1_000.0);
        let lifted = [filter(Peak, 1_000, 6.0, 1.4)];
        let change = change_db(&source, &played(parametric(lifted), &source));
        assert!((change - 6.0).abs() < 0.1, "{change}");
        // Far from it, nothing.
        for hz in [62.5, 16_000.0] {
            let far = tone(hz);
            let change = change_db(&far, &played(parametric(lifted), &far));
            assert!(change.abs() < 0.2, "{hz} Hz: {change}");
        }

        // Its gain is its own: two filters at one place lift twice, where
        // two bands there would be given less to lift once.
        let twice = [lifted[0], lifted[0]];
        let change = change_db(&source, &played(parametric(twice), &source));
        assert!((change - 12.0).abs() < 0.1, "{change}");

        // As far down as a filter goes.
        let lowered = [filter(Peak, 1_000, -24.0, 1.0)];
        let change = change_db(&source, &played(parametric(lowered), &source));
        assert!((change + 24.0).abs() < 0.1, "{change}");

        // A narrow one is all there at its frequency, and nearly gone a
        // third of an octave away; a wide one still lifts there.
        for (q, least, most) in [(20.0, 0.0, 1.0), (0.5, 9.0, 12.0)] {
            let set = [filter(Peak, 1_000, 12.0, q)];
            let change = change_db(&source, &played(parametric(set), &source));
            assert!((change - 12.0).abs() < 0.1, "Q {q}: {change}");
            let beside = tone(1_260.0);
            let change = change_db(&beside, &played(parametric(set), &beside));
            assert!((least..most).contains(&change), "Q {q}: {change}");
            assert!((change - heard_db(&set, 1_260.0)).abs() < 0.1, "Q {q}");
        }
    }

    #[test]
    fn a_shelf_lifts_all_that_is_below_it_or_above_it_and_half_where_it_sits() {
        use FilterKind::{HighShelf, LowShelf};
        let measured = |set: [Filter; 1], hz: f32| {
            let source = tone(hz);
            change_db(&source, &played(parametric(set), &source))
        };

        let low = [filter(LowShelf, 200, 6.0, 0.707)];
        let below = measured(low, 40.0);
        assert!((below - 6.0).abs() < 0.2, "{below}");
        let at = measured(low, 200.0);
        assert!((at - 3.0).abs() < 0.1, "{at}");
        let above = measured(low, 4_000.0);
        assert!(above.abs() < 0.1, "{above}");

        let high = [filter(HighShelf, 4_000, -9.0, 0.707)];
        let above = measured(high, 16_000.0);
        assert!((above + 9.0).abs() < 0.2, "{above}");
        let at = measured(high, 4_000.0);
        assert!((at + 4.5).abs() < 0.1, "{at}");
        let below = measured(high, 250.0);
        assert!(below.abs() < 0.1, "{below}");
    }

    #[test]
    fn the_filters_peak_is_the_highest_point_of_the_curve_they_make_together() {
        use FilterKind::{HighShelf, LowShelf, Peak};
        let peak =
            |list: &[Filter]| filters_peak_db(&std::array::from_fn(|slot| list.get(slot).copied()));
        assert_eq!(peak(&[]), 0.0);
        // What only lowers lifts nothing, and neither does a filter that
        // is off or at 0 dB.
        assert_eq!(peak(&[filter(Peak, 1_000, -6.0, 1.0)]), 0.0);
        let off = Filter {
            on: false,
            ..filter(Peak, 1_000, 6.0, 1.0)
        };
        assert_eq!(peak(&[off, filter(LowShelf, 100, 0.0, 0.707)]), 0.0);

        // One filter's highest point is its gain, at its frequency:
        // found however narrow it is and wherever it sits.
        for hz in [20, 1_000, 1_234, 9_999] {
            let found = peak(&[filter(Peak, hz, 10.0, 20.0)]);
            assert!((found - 10.0).abs() < 0.01, "{hz} Hz: {found}");
        }
        // A shelf's is its gain, at its far end.
        let shelf = peak(&[filter(HighShelf, 2_000, 5.0, 0.707)]);
        assert!((4.9..5.01).contains(&shelf), "{shelf}");

        // Filters that meet add up: the curve is higher than either.
        let met = [filter(Peak, 1_000, 6.0, 1.0), filter(Peak, 1_200, 6.0, 1.0)];
        let found = peak(&met);
        assert!((10.0..12.0).contains(&found), "{found}");
        // And a cut beside a lift takes off some of it.
        let cut = [
            filter(Peak, 1_000, 6.0, 1.0),
            filter(Peak, 1_000, -2.0, 1.0),
        ];
        let found = peak(&cut);
        assert!((3.9..4.1).contains(&found), "{found}");
    }

    #[test]
    fn a_filter_crosses_to_the_callback_whole() {
        let extremes = [
            filter(FilterKind::Peak, Filter::HZ.0, -24.0, 0.1),
            filter(FilterKind::LowShelf, 105, 6.5, 0.707),
            filter(FilterKind::HighShelf, Filter::HZ.1, 24.0, 20.0),
        ];
        for filter in extremes {
            assert_eq!(Filter::unpacked(filter.packed()), Some(filter));
        }
        assert_eq!(Filter::unpacked(0), None);
        // What is out of range is held before it crosses.
        let wild = Filter {
            hz: 5,
            gain: 900,
            q: 1,
            ..Filter::default()
        };
        let control = Control::new();
        control.set(parametric([wild]), FORMAT.rate);
        let crossed = Filter::unpacked(control.voices[0].load(Ordering::Relaxed));
        assert_eq!(crossed, Some(wild.held()));
        assert_eq!(
            wild.held(),
            filter(FilterKind::Peak, Filter::HZ.0, 24.0, 0.1)
        );
    }

    #[test]
    fn filters_that_lift_nothing_leave_the_samples_and_the_filters_rest_once_gone() {
        use FilterKind::{LowShelf, Peak};
        let samples = tone(440.0);
        // A filter that is off and one at 0 dB: nothing plays.
        let idle = [
            Filter {
                on: false,
                ..filter(Peak, 440, 6.0, 1.0)
            },
            filter(LowShelf, 100, 0.0, 0.707),
        ];
        assert_eq!(played(parametric(idle), &samples), samples);

        let control = Control::new();
        let mut processor = Processor::new(FORMAT);
        let set = [
            filter(LowShelf, 100, 4.0, 0.707),
            filter(Peak, 440, -6.0, 2.0),
            filter(Peak, 8_000, 3.0, 5.0),
        ];
        control.set(parametric(set), FORMAT.rate);
        let mut lifted = samples.clone();
        processor.process(&control, &mut lifted);
        assert_ne!(lifted, samples);
        assert!(!processor.resting);
        // Only the filters that play are worked through, not the bands.
        assert_eq!((processor.reach, processor.bands_left), (3, 0));

        // Gone again: after the move back and the ring out, the samples
        // are the feed's own.
        control.set(Curve::FLAT, FORMAT.rate);
        let mut settling = samples.clone();
        processor.process(&control, &mut settling);
        assert!(processor.resting);
        assert_eq!(processor.reach, 0);
        let mut flat = samples.clone();
        processor.process(&control, &mut flat);
        assert_eq!(flat, samples);
    }

    /// Plays a second of a 1 kHz tone through `from`, then one through
    /// `to`: how sharply the second bends, against what the loudest of
    /// the tone that went out bends by (a tone alone is at 1, a step in it
    /// far over), and how loud it ends, in dB against the tone that came
    /// in.
    fn moved(from: Curve, to: Curve) -> (f32, f32) {
        let source = clean_tone();
        let control = Control::new();
        let mut processor = Processor::new(FORMAT);
        control.set(from, FORMAT.rate);
        let mut first = source.clone();
        processor.process(&control, &mut first);
        control.set(to, FORMAT.rate);
        let mut second = source.clone();
        processor.process(&control, &mut second);
        let settled = &first[first.len() / 2..];
        let loudest = settled
            .iter()
            .chain(&second)
            .fold(0.0_f32, |loudest, sample| loudest.max(sample.abs()));
        let turn = std::f32::consts::TAU * 1_000.0 / FORMAT.rate as f32;
        let bend = sharpest_bend(last_two(&first), &second) / (loudest * turn * turn);
        (bend, change_db(&source, &second))
    }

    /// The most a tone may bend by, against its own bend, on its way from
    /// one curve to another: a step of a five hundredth of its height
    /// would take it past this. (A section that moved a stride at a time
    /// had a high shelf at 2.2 and the bands' highs at 1.7.)
    const SMOOTH: f32 = 1.1;

    #[test]
    fn a_filter_moves_to_another_frequency_width_or_kind_without_a_step() {
        use FilterKind::{HighShelf, LowShelf, Peak};
        let moves = [
            // Near: its frequency and its Q move with it while it plays.
            (
                "near frequency",
                filter(Peak, 1_000, 12.0, 4.0),
                filter(Peak, 1_400, 12.0, 4.0),
            ),
            (
                "near width",
                filter(Peak, 900, 12.0, 1.0),
                filter(Peak, 900, 12.0, 1.8),
            ),
            (
                "near, narrow and high",
                filter(Peak, 1_000, 24.0, 20.0),
                filter(Peak, 1_100, 24.0, 20.0),
            ),
            (
                "across the tone",
                filter(Peak, 600, 24.0, 20.0),
                filter(Peak, 1_150, 24.0, 20.0),
            ),
            (
                "a cut across the tone",
                filter(Peak, 700, -24.0, 20.0),
                filter(Peak, 1_300, -24.0, 20.0),
            ),
            (
                "a shelf's corner",
                filter(HighShelf, 700, 24.0, 2.0),
                filter(HighShelf, 1_300, 24.0, 2.0),
            ),
            (
                "frequency, width and gain",
                filter(Peak, 800, 9.0, 2.0),
                filter(Peak, 1_100, -7.0, 3.5),
            ),
            // Far, or another kind: it comes to rest and is the other there.
            (
                "far frequency",
                filter(Peak, 1_000, 12.0, 4.0),
                filter(Peak, 4_000, 12.0, 4.0),
            ),
            (
                "far width",
                filter(Peak, 900, 12.0, 0.5),
                filter(Peak, 900, 12.0, 8.0),
            ),
            (
                "another kind",
                filter(Peak, 1_000, 12.0, 1.0),
                filter(LowShelf, 1_000, 12.0, 1.0),
            ),
            (
                "another kind, far",
                filter(LowShelf, 100, -24.0, 0.707),
                filter(HighShelf, 900, 24.0, 5.0),
            ),
        ];
        for (what, from, to) in moves {
            let (bend, change) = moved(parametric([from]), parametric([to]));
            assert!(bend < SMOOTH, "{what}: {bend}");
            // It ends as the filter asked for.
            let asked = heard_db(&[to], 1_000.0);
            assert!((change - asked).abs() < 0.1, "{what}: {change} for {asked}");
        }

        // Off, or taken out: it comes to rest.
        let playing = filter(Peak, 1_000, 24.0, 20.0);
        let off = Filter {
            on: false,
            ..playing
        };
        for to in [parametric([off]), parametric([])] {
            let (bend, change) = moved(parametric([playing]), to);
            assert!(bend < SMOOTH, "{bend}");
            assert_eq!(change, 0.0);
        }
    }

    #[test]
    fn every_filter_replaced_at_once_plays_without_a_step() {
        use FilterKind::{HighShelf, LowShelf, Peak};
        // Two lists as squig.link writes them, one read in over the other.
        let first = [
            filter(LowShelf, 22, 1.7, 0.7),
            filter(Peak, 180, -5.0, 0.5),
            filter(Peak, 860, 0.9, 2.0),
            filter(Peak, 1_400, -1.3, 2.9),
            filter(Peak, 3_200, -1.5, 5.3),
            filter(Peak, 4_200, 2.1, 5.7),
            filter(Peak, 4_300, 11.9, 1.3),
            filter(Peak, 5_200, -5.0, 5.2),
            filter(Peak, 6_500, 2.2, 4.4),
            filter(HighShelf, 10_000, 5.6, 4.3),
        ];
        let second = [
            filter(Peak, 20, 1.3, 0.5),
            filter(Peak, 180, -2.9, 0.6),
            filter(Peak, 790, 0.9, 2.6),
            filter(Peak, 1_700, -2.6, 1.8),
            filter(Peak, 6_400, 2.1, 4.4),
            filter(Peak, 6_700, 5.0, 0.6),
            filter(Peak, 8_100, -5.5, 4.8),
            filter(Peak, 10_000, 8.2, 3.2),
            filter(Peak, 14_000, -12.0, 2.5),
        ];
        let (bend, change) = moved(parametric(first), parametric(second));
        assert!(bend < SMOOTH, "{bend}");
        let asked = heard_db(&second, 1_000.0);
        assert!((change - asked).abs() < 0.1, "{change} for {asked}");

        // One taken out of the middle moves the ones after it up a place.
        let mut fewer = first.to_vec();
        fewer.remove(2);
        let fewer: [Filter; 9] = fewer.try_into().unwrap();
        let (bend, change) = moved(parametric(first), parametric(fewer));
        assert!(bend < SMOOTH, "{bend}");
        let asked = heard_db(&fewer, 1_000.0);
        assert!((change - asked).abs() < 0.1, "{change} for {asked}");
    }

    #[test]
    fn the_filters_take_over_from_the_bands_and_the_bands_from_them_without_a_step() {
        let graphic = Curve {
            bands: bands([0, 0, 0, 0, 0, 6, 0, 0, 0, 0]),
            ..Curve::FLAT
        };
        let set = [
            filter(FilterKind::Peak, 1_000, -6.0, 1.0),
            filter(FilterKind::LowShelf, 300, 9.0, 0.707),
        ];
        let asked = heard_db(&set, 1_000.0);

        let (bend, change) = moved(graphic, parametric(set));
        assert!(bend < SMOOTH, "{bend}");
        assert!((change - asked).abs() < 0.1, "{change} for {asked}");

        let (bend, change) = moved(parametric(set), graphic);
        assert!(bend < SMOOTH, "{bend}");
        assert!((change - 6.0).abs() < 0.1, "{change}");

        // Bands that lift the highs, whose sections are large, and as
        // many of them as there are.
        let highs = Curve {
            bands: bands([0, 0, 0, 0, 0, 6, 3, 6, 9, 12]),
            ..Curve::FLAT
        };
        let thirds = Curve {
            layout: Layout::ThirtyOne,
            bands: bands([12; MOST_BANDS]),
            ..Curve::FLAT
        };
        for (from, to, ends_at) in [
            (highs, parametric(set), asked),
            (parametric(set), highs, 6.0),
            (highs, thirds, 12.0),
            (thirds, parametric(set), asked),
        ] {
            let (bend, change) = moved(from, to);
            assert!(bend < SMOOTH, "{bend}");
            assert!((change - ends_at).abs() < 0.1, "{change} for {ends_at}");
        }

        // The level moves with them: a list's preamp comes in as its
        // filters do.
        let quieter = Curve {
            gain: -131,
            ..parametric(set)
        };
        let (bend, change) = moved(graphic, quieter);
        assert!(bend < SMOOTH, "{bend}");
        assert!((change - (asked - 13.1)).abs() < 0.1, "{change}");
    }

    #[test]
    fn the_response_is_that_of_the_bands_and_the_filters_that_play() {
        let tones = [100.0, 1_000.0, 10_000.0];
        assert_eq!(response_db(&Curve::FLAT, &tones), [0.0; 3]);

        let graphic = Curve {
            bands: bands([0, 0, 0, 0, 0, 6, 0, 0, 0, 0]),
            ..Curve::FLAT
        };
        let heard = response_db(&graphic, &tones);
        assert!((heard[1] - 6.0).abs() < 0.05, "{heard:?}");
        assert!(heard[0].abs() < 0.1 && heard[2].abs() < 0.1, "{heard:?}");

        let set = [
            filter(FilterKind::LowShelf, 300, 9.0, 0.707),
            filter(FilterKind::Peak, 1_000, -6.0, 1.0),
        ];
        let heard = response_db(&parametric(set), &tones);
        for (heard, hz) in heard.iter().zip(tones) {
            assert!((heard - heard_db(&set, hz)).abs() < 0.001, "{hz} Hz");
        }
        assert!(heard[0] > 8.0, "{heard:?}");
        // What is measured is what plays: a tone through the processor
        // comes out that much louder.
        let source = tone(1_000.0);
        let change = change_db(&source, &played(parametric(set), &source));
        assert!((change - heard[1]).abs() < 0.1, "{change} for {}", heard[1]);
        // Neither its gain nor a filter that is off is part of its shape.
        let shifted = Curve {
            gain: -60,
            filters: filters([
                set[0],
                set[1],
                Filter {
                    on: false,
                    ..filter(FilterKind::Peak, 100, 12.0, 1.0)
                },
            ]),
            ..Curve::FLAT
        };
        assert_eq!(response_db(&shifted, &tones), heard);
    }
}
