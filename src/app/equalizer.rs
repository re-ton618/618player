//! What the Equalizer tab sets: whether the equalizer plays, the sound it
//! makes (a preamp, then either the bass, the treble and the gains of its
//! bands, 5 to 31 of them, or its parametric filters, up to
//! [`MOST_FILTERS`] of them), the
//! balance, the compressor, what keeps it from clipping (headroom and the
//! limiter), and the presets: the ones the app comes with and the ones
//! the user keeps.
//! All of it stays beside the workspace as lines of text. UI-free.
//!
//! Gains are in tenths of a dB, [`MOST_GAIN`] each way; a filter's go
//! twice as far ([`Filter::MOST_GAIN`]).
//!
//! The bands and the filters each keep what they are set to while the
//! other plays, their preamp too: a list of filters comes with the level
//! it is to play at, which is not the bands'. A preset is of one or the
//! other: it carries the half that plays, and choosing it leaves the
//! other half as the user has it.

pub(super) mod import;

use std::fs;
use std::path::{Path, PathBuf};

use nsh_core::prelude::SharedString;

use crate::audio::equalizer::{filters_peak_db, peak_db, response_db};
pub(super) use crate::audio::equalizer::{
    Compression, Curve, Filter, FilterKind, Layout, MOST_BANDS, MOST_FILTERS,
};

/// How far the bass, the treble and a band go each way: 12 dB.
pub(super) const MOST_GAIN: i16 = 120;
/// How far the filters' preamp goes: as high as the bands', and twice as
/// low, which is where a filter list's own preamp may be once its filters
/// lift by more than a band does.
pub(super) const PREAMPS: (i16, i16) = (-240, MOST_GAIN);
/// How far the balance goes each way, in percent.
pub(super) const MOST_BALANCE: i8 = 100;
/// How far the compressor's settings go: its threshold in tenths of a dB,
/// its ratio in tenths, its attack and its release in milliseconds.
pub(super) const THRESHOLDS: (i16, i16) = (-600, 0);
pub(super) const RATIOS: (u16, u16) = (10, 200);
pub(super) const ATTACKS: (u16, u16) = (1, 100);
pub(super) const RELEASES: (u16, u16) = (20, 1_000);
/// The most a band plays at with the bass or the treble on top of it.
const MOST_SHAPED: f32 = 240.0;
/// Where the bass and the treble are at half of their gain, in Hz: below
/// and above, they go on to all of it.
const BASS_HZ: f32 = 180.0;
const TREBLE_HZ: f32 = 5_000.0;
/// A kept preset's name, in characters, and how many are kept.
pub(super) const NAME_LENGTH: usize = 40;
const MOST_KEPT: usize = 64;

/// The preset every band is at rest in.
const FLAT: &str = "Flat";

/// The presets the app comes with: the gains, in whole dB, of the ten
/// bands an octave apart. Another layout's bands take theirs from the
/// curve these make.
const BUILT_IN: [(&str, [i16; Layout::Ten.count()]); 10] = [
    (FLAT, [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    ("Bass boost", [6, 5, 3, 1, 0, 0, 0, 0, 0, 0]),
    ("Treble boost", [0, 0, 0, 0, 0, 1, 2, 3, 4, 5]),
    ("Vocal", [-2, -2, -1, 0, 2, 3, 3, 2, 0, -1]),
    ("Rock", [4, 3, 1, -1, -2, 0, 2, 3, 4, 4]),
    ("Pop", [-1, 1, 3, 4, 3, 1, -1, -1, 1, 2]),
    ("Jazz", [3, 2, 1, 1, -1, -1, 0, 1, 2, 3]),
    ("Classical", [3, 2, 1, 0, -1, -1, 0, 1, 2, 3]),
    ("Electronic", [5, 4, 1, -1, -2, 0, 1, 3, 4, 4]),
    ("Acoustic", [3, 2, 1, 2, 2, 2, 3, 2, 1, 2]),
];

/// The names of the presets the app comes with, in the order they are
/// offered.
pub(super) fn built_in_names() -> impl Iterator<Item = &'static str> {
    BUILT_IN.iter().map(|(name, _)| *name)
}

/// The sound of the app's preset of `name`, for the bands of `layout`.
fn built_in(name: &str, layout: Layout) -> Option<Sound> {
    BUILT_IN
        .iter()
        .find(|(built_in, _)| *built_in == name)
        .map(|(_, bands)| {
            let bands = std::array::from_fn(|band| bands.get(band).map_or(0, |db| db * 10));
            Sound {
                layout,
                bands: spread(Layout::Ten, &bands, layout),
                ..Sound::default()
            }
        })
}

/// The gains the bands of layout `to` take from the curve the `bands` of
/// layout `from` make: at each band's frequency, what is between the two
/// bands around it, by pitch; past the ends, what the end is at.
fn spread(from: Layout, bands: &[i16; MOST_BANDS], to: Layout) -> [i16; MOST_BANDS] {
    if from == to {
        return *bands;
    }
    let known = from.frequencies();
    std::array::from_fn(|band| {
        let Some(&hz) = to.frequencies().get(band) else {
            return 0;
        };
        let above = known.partition_point(|at| *at < hz);
        if above == 0 {
            return bands[0];
        }
        if above == known.len() {
            return bands[above - 1];
        }
        let (low, high) = (known[above - 1], known[above]);
        let share = (hz / low).ln() / (high / low).ln();
        let (below, over) = (f32::from(bands[above - 1]), f32::from(bands[above]));
        (below + (over - below) * share).round() as i16
    })
}

/// The parametric filters, in the order the user has them: the first
/// `count` of `list`. The rest are as a new filter is, so that two lists
/// of the same filters are equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Filters {
    /// The level before them, in tenths of a dB. It is theirs, and not
    /// the bands': a list of filters is made for the level it names.
    preamp: i16,
    count: usize,
    list: [Filter; MOST_FILTERS],
}

impl Filters {
    /// The first [`MOST_FILTERS`] of `filters` behind `preamp`, each held
    /// to its range.
    pub(super) fn of(preamp: i16, filters: impl IntoIterator<Item = Filter>) -> Self {
        let mut kept = Self {
            preamp: preamp.clamp(PREAMPS.0, PREAMPS.1),
            ..Self::default()
        };
        for filter in filters.into_iter().take(MOST_FILTERS) {
            kept.list[kept.count] = filter.held();
            kept.count += 1;
        }
        kept
    }

    /// Other filters behind the same preamp.
    fn with(&self, filters: impl IntoIterator<Item = Filter>) -> Self {
        Self::of(self.preamp, filters)
    }

    pub(super) fn as_slice(&self) -> &[Filter] {
        &self.list[..self.count]
    }

    /// The ones that change the sound, each in its place among them.
    fn playing(&self) -> [Option<Filter>; MOST_FILTERS] {
        std::array::from_fn(|slot| {
            let filter = self.as_slice().get(slot).copied();
            filter.filter(Filter::plays)
        })
    }
}

/// What a preset carries: the bands' half (the level before them, the
/// bass and the treble that lift or lower the two ends on top of them,
/// how many bands there are, and the gain of each, low to high; the rest
/// are 0) and the filters' half, and which of the two plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Sound {
    pub(super) preamp: i16,
    pub(super) bass: i16,
    pub(super) treble: i16,
    pub(super) layout: Layout,
    pub(super) bands: [i16; MOST_BANDS],
    /// The filters play, in place of the bass, the treble and the bands.
    pub(super) parametric: bool,
    pub(super) filters: Filters,
}

impl Sound {
    /// The sound with the half that does not play at rest. Two sounds that
    /// play alike are then equal, which is what a preset is told by, and a
    /// preset is kept so.
    fn heard(self) -> Self {
        if self.parametric {
            Self {
                parametric: true,
                filters: self.filters,
                ..Self::default()
            }
        } else {
            Self {
                filters: Filters::default(),
                ..self
            }
        }
    }

    /// The level before what plays: the bands' preamp or the filters'.
    fn level(&self) -> i16 {
        if self.parametric {
            self.filters.preamp
        } else {
            self.preamp
        }
    }

    /// The highest point of the curve that plays, the bands' or the
    /// filters', in tenths of a dB above the level.
    fn peak(&self) -> i16 {
        let peak = if self.parametric {
            filters_peak_db(&self.filters.playing())
        } else {
            peak_db(self.layout, &self.shaped())
        };
        (peak * 10.0).round() as i16
    }

    /// The bands as they play: each with what the bass and the treble
    /// add at its frequency.
    fn shaped(&self) -> [i16; MOST_BANDS] {
        std::array::from_fn(|band| {
            let Some(&hz) = self.layout.frequencies().get(band) else {
                return 0;
            };
            let bass = f32::from(self.bass) / (1.0 + (hz / BASS_HZ).powi(2));
            let treble = f32::from(self.treble) / (1.0 + (TREBLE_HZ / hz).powi(2));
            (f32::from(self.bands[band]) + bass + treble)
                .round()
                .clamp(-MOST_SHAPED, MOST_SHAPED) as i16
        })
    }
}

/// The pitches the curve is drawn over, in Hz: what is heard.
pub(super) const RESPONSE_HZ: (f64, f64) = (20.0, 20_000.0);
/// How many steps the curve is measured in from one end to the other: 24
/// an octave, as the headroom looks for its highest point, so that what
/// is drawn and what is lowered agree.
const RESPONSE_STEPS: usize = 240;

/// Two tones this close, as a share of their pitch, are one.
const SAME_PITCH: f64 = 1e-9;

/// The curve that plays, as the Equalizer tab draws it.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Response {
    /// Points of the curve, low to high: how far along [`RESPONSE_HZ`] by
    /// pitch, from 0 to 1, and what a tone there is lifted by, in dB.
    pub(super) points: Vec<(f32, f32)>,
    /// Where each filter that plays sits on it, as its points are.
    pub(super) marks: Vec<(f32, f32)>,
}

/// How far along [`RESPONSE_HZ`] a tone of `hz` is by pitch, from 0 to 1.
pub(super) fn along(hz: f64) -> f32 {
    let (low, high) = RESPONSE_HZ;
    ((hz / low).ln() / (high / low).ln()).clamp(0.0, 1.0) as f32
}

/// The curve `shape`'s bands or filters make ([`State::shape`]): measured
/// every step of the way, and where each filter sits, which is where a
/// narrow one has its top.
pub(super) fn response(shape: &Curve) -> Response {
    let (low, high) = RESPONSE_HZ;
    let centers: Vec<f64> = shape
        .filters
        .iter()
        .flatten()
        .map(|filter| f64::from(filter.hz))
        .collect();
    let steps = (0..=RESPONSE_STEPS)
        .map(|step| low * (high / low).powf(step as f64 / RESPONSE_STEPS as f64));
    let mut tones: Vec<f64> = steps.chain(centers.iter().copied()).collect();
    tones.sort_by(f64::total_cmp);
    // A filter that sits on a step is measured once there.
    tones.dedup_by(|tone, before| (*tone / *before - 1.0).abs() < SAME_PITCH);
    let measured = |tones: &[f64]| -> Vec<(f32, f32)> {
        let heard = response_db(shape, tones);
        tones.iter().map(|hz| along(*hz)).zip(heard).collect()
    };
    Response {
        points: measured(&tones),
        marks: measured(&centers),
    }
}

/// What the Equalizer tab tells of a filter list that was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Notice {
    pub(super) said: SharedString,
    /// Nothing of the list plays, or not all of it: it wants a look.
    pub(super) warning: bool,
}

/// A sound the user named to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Preset {
    pub(super) name: SharedString,
    pub(super) sound: Sound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct State {
    enabled: bool,
    /// The level is lowered by the highest point of the curve that plays,
    /// so that lifting a band or a filter clips nothing.
    headroom: bool,
    /// Peaks that are over full scale all the same are held to it.
    limiter: bool,
    /// Where the sound sits between left and right, in percent.
    balance: i8,
    /// The compressor plays, and what it does when it does.
    compressor: bool,
    compression: Compression,
    sound: Sound,
    kept: Vec<Preset>,
    /// The highest point of the curve the sound plays, above the level.
    peak: i16,
    /// It differs from what was last given out to be saved.
    unsaved: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            enabled: false,
            headroom: true,
            limiter: true,
            balance: 0,
            compressor: false,
            compression: Compression::default(),
            sound: Sound::default(),
            kept: Vec::new(),
            peak: 0,
            unsaved: false,
        }
    }
}

impl State {
    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn headroom(&self) -> bool {
        self.headroom
    }

    pub(super) fn limiter(&self) -> bool {
        self.limiter
    }

    pub(super) fn balance(&self) -> i8 {
        self.balance
    }

    pub(super) fn compressor(&self) -> bool {
        self.compressor
    }

    pub(super) fn compression(&self) -> Compression {
        self.compression
    }

    /// The preamp of what plays: the bands' or the filters'.
    pub(super) fn preamp(&self) -> i16 {
        self.sound.level()
    }

    pub(super) fn bass(&self) -> i16 {
        self.sound.bass
    }

    pub(super) fn treble(&self) -> i16 {
        self.sound.treble
    }

    /// How many bands there are, and where.
    pub(super) fn layout(&self) -> Layout {
        self.sound.layout
    }

    pub(super) fn band(&self, band: usize) -> i16 {
        self.sound.bands.get(band).copied().unwrap_or(0)
    }

    /// The filters play, in place of the bass, the treble and the bands.
    pub(super) fn parametric(&self) -> bool {
        self.sound.parametric
    }

    /// The parametric filters, in the order the user has them.
    pub(super) fn filters(&self) -> &[Filter] {
        self.sound.filters.as_slice()
    }

    pub(super) fn filter(&self, index: usize) -> Option<Filter> {
        self.filters().get(index).copied()
    }

    /// The presets the user kept, in the order they were first kept.
    pub(super) fn kept(&self) -> &[Preset] {
        &self.kept
    }

    /// How far the level is lowered to keep the curve's highest point
    /// from clipping.
    pub(super) fn lowered(&self) -> i16 {
        if self.headroom {
            self.peak
        } else {
            0
        }
    }

    /// The preset that sounds as the equalizer is set, a kept one before
    /// one the app comes with; none when the sound is the user's own.
    pub(super) fn preset(&self) -> Option<SharedString> {
        let heard = self.sound.heard();
        self.kept
            .iter()
            .find(|preset| preset.sound == heard)
            .map(|preset| preset.name.clone())
            .or_else(|| self.built_in_name().map(SharedString::from))
    }

    /// The app's preset that sounds as the equalizer is set. Its presets
    /// are of the bands; with no filter and no preamp, the filters sound
    /// as the flat one does.
    fn built_in_name(&self) -> Option<&'static str> {
        if !self.sound.parametric {
            return self.bands_name();
        }
        let flat = Sound {
            parametric: true,
            ..Sound::default()
        };
        (self.sound.heard() == flat).then_some(FLAT)
    }

    /// The app's preset the bands are set as, whether they play or not.
    fn bands_name(&self) -> Option<&'static str> {
        let bands = Sound {
            parametric: false,
            ..self.sound
        }
        .heard();
        built_in_names().find(|name| built_in(name, bands.layout) == Some(bands))
    }

    /// What the player is to play: nothing of it while it is off.
    pub(super) fn curve(&self) -> Curve {
        if !self.enabled {
            return Curve::FLAT;
        }
        Curve {
            gain: self.sound.level() - self.lowered(),
            balance: self.balance,
            limiter: self.limiter,
            compression: self.compressor.then_some(self.compression),
            ..self.shape()
        }
    }

    /// The bands or the filters that play, as the player takes them and
    /// as the tab draws their curve, whether the equalizer is on or not:
    /// the half that does not play is at rest.
    pub(super) fn shape(&self) -> Curve {
        let sound = &self.sound;
        Curve {
            layout: sound.layout,
            bands: if sound.parametric {
                [0; MOST_BANDS]
            } else {
                sound.shaped()
            },
            filters: if sound.parametric {
                sound.filters.playing()
            } else {
                [None; MOST_FILTERS]
            },
            ..Curve::FLAT
        }
    }

    /// The setters tell whether anything changed.
    pub(super) fn enable(&mut self, enabled: bool) -> bool {
        let changed = self.enabled != enabled;
        self.enabled = enabled;
        self.changed(changed)
    }

    pub(super) fn set_headroom(&mut self, headroom: bool) -> bool {
        let changed = self.headroom != headroom;
        self.headroom = headroom;
        self.changed(changed)
    }

    pub(super) fn set_limiter(&mut self, limiter: bool) -> bool {
        let changed = self.limiter != limiter;
        self.limiter = limiter;
        self.changed(changed)
    }

    pub(super) fn set_balance(&mut self, balance: i8) -> bool {
        let balance = balance.clamp(-MOST_BALANCE, MOST_BALANCE);
        let changed = self.balance != balance;
        self.balance = balance;
        self.changed(changed)
    }

    pub(super) fn set_compressor(&mut self, compressor: bool) -> bool {
        let changed = self.compressor != compressor;
        self.compressor = compressor;
        self.changed(changed)
    }

    pub(super) fn set_compression(&mut self, compression: Compression) -> bool {
        let compression = Compression {
            threshold: compression.threshold.clamp(THRESHOLDS.0, THRESHOLDS.1),
            ratio: compression.ratio.clamp(RATIOS.0, RATIOS.1),
            attack: compression.attack.clamp(ATTACKS.0, ATTACKS.1),
            release: compression.release.clamp(RELEASES.0, RELEASES.1),
        };
        let changed = self.compression != compression;
        self.compression = compression;
        self.changed(changed)
    }

    /// Sets the preamp of what plays; the other half keeps its own.
    pub(super) fn set_preamp(&mut self, gain: i16) -> bool {
        let mut sound = self.sound;
        if sound.parametric {
            sound.filters.preamp = gain;
        } else {
            sound.preamp = gain;
        }
        self.sound(sound)
    }

    pub(super) fn set_bass(&mut self, gain: i16) -> bool {
        self.sound(Sound {
            bass: gain,
            ..self.sound
        })
    }

    pub(super) fn set_treble(&mut self, gain: i16) -> bool {
        self.sound(Sound {
            treble: gain,
            ..self.sound
        })
    }

    pub(super) fn set_band(&mut self, band: usize, gain: i16) -> bool {
        if band >= self.sound.layout.count() {
            return false;
        }
        let mut sound = self.sound;
        sound.bands[band] = gain;
        self.sound(sound)
    }

    /// Has the equalizer play `layout`'s bands. One of the app's presets
    /// stays that preset; any other sound keeps its curve, the new bands
    /// taking their gains from it.
    pub(super) fn set_layout(&mut self, layout: Layout) -> bool {
        let preset = self.bands_name().and_then(|name| built_in(name, layout));
        let bands = preset.map_or_else(
            || spread(self.sound.layout, &self.sound.bands, layout),
            |preset| preset.bands,
        );
        self.sound(Sound {
            layout,
            bands,
            ..self.sound
        })
    }

    /// Has the filters play in place of the bands, or the bands in place
    /// of the filters. Both stay as they are set.
    pub(super) fn set_parametric(&mut self, parametric: bool) -> bool {
        self.sound(Sound {
            parametric,
            ..self.sound
        })
    }

    /// Adds a filter after the others, as a new one is: a peak that lifts
    /// nothing yet. Nothing when there are [`MOST_FILTERS`].
    pub(super) fn add_filter(&mut self) -> bool {
        let filters = self.filters().iter().copied().chain([Filter::default()]);
        self.set_filters(self.sound.filters.with(filters))
    }

    /// Takes the filter at `index` out; the ones after it move up.
    pub(super) fn remove_filter(&mut self, index: usize) -> bool {
        let filters = self.filters().iter().copied().enumerate();
        let filters = filters.filter_map(|(at, filter)| (at != index).then_some(filter));
        self.set_filters(self.sound.filters.with(filters))
    }

    /// Sets the filter at `index` to `filter`, held to its range. Nothing
    /// when there is no filter there.
    pub(super) fn set_filter(&mut self, index: usize, filter: Filter) -> bool {
        let mut filters = self.sound.filters;
        match filters.list[..filters.count].get_mut(index) {
            Some(set) => *set = filter.held(),
            None => return false,
        }
        self.set_filters(filters)
    }

    fn set_filters(&mut self, filters: Filters) -> bool {
        self.sound(Sound {
            filters,
            ..self.sound
        })
    }

    /// Brings what plays back to rest: the bands with their preamp, the
    /// bass and the treble, or the filters, which go, with theirs. The
    /// half that does not play stays as it is set.
    pub(super) fn reset(&mut self) -> bool {
        if self.sound.parametric {
            self.set_filters(Filters::default())
        } else {
            self.choose(FLAT)
        }
    }

    /// Has the filters of a filter list play: they take the place of the
    /// ones there were, behind the list's preamp, at the level the list
    /// names. A list's preamp is the room its filters need, which the
    /// headroom makes too while it is on: the preamp is then only what
    /// the list lowers past that ([`import::List::preamp_beside`]), so
    /// that the room is not made twice and the headroom goes on making it
    /// as the filters are set after. Nothing else is changed, and nothing
    /// at all when the list has no filter.
    pub(super) fn import(&mut self, list: &import::List) -> bool {
        if list.filters.is_empty() {
            return false;
        }
        let filters = Filters::of(0, list.filters.iter().copied());
        let room = self.headroom.then(|| {
            Sound {
                parametric: true,
                filters,
                ..Sound::default()
            }
            .peak()
        });
        self.sound(Sound {
            parametric: true,
            filters: Filters::of(list.preamp_beside(room), list.filters.iter().copied()),
            ..self.sound
        })
    }

    /// How far the headroom lowers the level for the filters as they are
    /// set, while it is on: what a list that was just read is told by.
    pub(super) fn filters_room(&self) -> Option<i16> {
        (self.headroom && self.sound.parametric).then_some(self.peak)
    }

    /// Sets the sound of the preset of `name`: a kept one as it was kept,
    /// with the bands or the filters it had; one of the app's on the
    /// bands there are. The half the preset is not of stays as it is set.
    pub(super) fn choose(&mut self, name: &str) -> bool {
        let kept = self
            .kept
            .iter()
            .find(|preset| preset.name.as_ref() == name)
            .map(|preset| preset.sound);
        let Some(preset) = kept.or_else(|| built_in(name, self.sound.layout)) else {
            return false;
        };
        self.sound(if preset.parametric {
            Sound {
                parametric: true,
                filters: preset.filters,
                ..self.sound
            }
        } else {
            Sound {
                filters: self.sound.filters,
                ..preset
            }
        })
    }

    /// Keeps the sound as it is set under `name`, in place of the preset
    /// kept under it before. A name of the app's own presets, or none,
    /// keeps nothing.
    pub(super) fn keep(&mut self, name: &str) -> bool {
        let name = tidy(name);
        let same = |other: &str| other.to_lowercase() == name.to_lowercase();
        if name.is_empty() || built_in_names().any(same) {
            return false;
        }
        let preset = Preset {
            name: SharedString::from(name.clone()),
            sound: self.sound.heard(),
        };
        let place = self.kept.iter().position(|kept| same(kept.name.as_ref()));
        let changed = match place {
            Some(place) if self.kept[place] == preset => false,
            Some(place) => {
                self.kept[place] = preset;
                true
            }
            None if self.kept.len() >= MOST_KEPT => false,
            None => {
                self.kept.push(preset);
                true
            }
        };
        self.changed(changed)
    }

    /// Lets the kept preset of `name` go. The sound stays as it is set.
    pub(super) fn forget(&mut self, name: &str) -> bool {
        let before = self.kept.len();
        self.kept.retain(|preset| preset.name.as_ref() != name);
        self.changed(self.kept.len() != before)
    }

    /// Whether it changed since this was last asked: it is then to be
    /// saved.
    pub(super) fn take_unsaved(&mut self) -> bool {
        std::mem::take(&mut self.unsaved)
    }

    fn sound(&mut self, sound: Sound) -> bool {
        let held = |gain: i16| gain.clamp(-MOST_GAIN, MOST_GAIN);
        let count = sound.layout.count();
        let sound = Sound {
            preamp: held(sound.preamp),
            bass: held(sound.bass),
            treble: held(sound.treble),
            layout: sound.layout,
            bands: std::array::from_fn(|band| {
                if band < count {
                    held(sound.bands[band])
                } else {
                    0
                }
            }),
            parametric: sound.parametric,
            filters: sound.filters.with(sound.filters.as_slice().iter().copied()),
        };
        let changed = self.sound != sound;
        // The curve that plays has another highest point when it is
        // another curve: neither preamp is part of it, nor the half that
        // does not play.
        let shape = |sound: &Sound| {
            let mut heard = sound.heard();
            heard.preamp = 0;
            heard.filters.preamp = 0;
            heard
        };
        if shape(&self.sound) != shape(&sound) {
            self.peak = sound.peak();
        }
        self.sound = sound;
        self.changed(changed)
    }

    fn changed(&mut self, changed: bool) -> bool {
        self.unsaved |= changed;
        changed
    }
}

/// `name` as a preset is kept under: on one line, single spaces, at most
/// [`NAME_LENGTH`] characters.
fn tidy(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .take(NAME_LENGTH)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-equalizer-v1";

/// The equalizer as the last run left it, or off and flat.
pub(super) fn saved() -> State {
    match load_from(&file_path()) {
        Ok(state) => state.unwrap_or_default(),
        Err(error) => {
            eprintln!("Equalizer restore failed: {error}");
            State::default()
        }
    }
}

/// Keeps `state` for the next launch.
pub(super) fn save(state: &State) {
    if let Err(error) = save_to(&file_path(), state) {
        eprintln!("Equalizer save failed: {error}");
    }
}

fn file_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/equalizer-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<State>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn save_to(path: &Path, state: &State) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, encode(state))?;
    Ok(())
}

/// What a filter's kind is called in the file.
const KINDS: [(FilterKind, &str); 3] = [
    (FilterKind::Peak, "peak"),
    (FilterKind::LowShelf, "lowshelf"),
    (FilterKind::HighShelf, "highshelf"),
];
/// What a kept preset of the bands and one of the filters are filed
/// under. A preset of filters has its own key, and not another shape of
/// the bands' line, which a version from before there were filters would
/// refuse the whole file for: it skips a key it does not know.
const BANDS_PRESET: &str = "preset";
const FILTERS_PRESET: &str = "filter-preset";
/// What is between two filters of a preset's line.
const BETWEEN_FILTERS: char = '/';

/// A filter as the file has it: its kind, its frequency in Hz, its gain
/// in tenths of a dB, its Q in thousandths, and whether it is on.
fn encode_filter(filter: &Filter) -> String {
    let kind = KINDS
        .iter()
        .find(|(kind, _)| *kind == filter.kind)
        .map_or("peak", |(_, name)| name);
    format!(
        "{kind},{},{},{},{}",
        filter.hz,
        filter.gain,
        filter.q,
        u8::from(filter.on)
    )
}

/// The filter [`encode_filter`] wrote; none of a kind a later version
/// added, which is skipped as a line of its would be.
fn parse_filter(value: &str) -> StoreResult<Option<Filter>> {
    let [kind, hz, gain, q, on] = value.split(',').collect::<Vec<_>>()[..] else {
        return Err("an equalizer filter has five parts".into());
    };
    let Some((kind, _)) = KINDS.iter().find(|(_, name)| *name == kind) else {
        return Ok(None);
    };
    Ok(Some(
        Filter {
            kind: *kind,
            hz: hz.parse()?,
            gain: gain.parse()?,
            q: q.parse()?,
            on: match on {
                "0" => false,
                "1" => true,
                _ => return Err("an equalizer filter is neither on nor off".into()),
            },
        }
        .held(),
    ))
}

/// A line a setting and a line a filter, then a line a kept preset: its
/// preamp, bass and treble, its bands and its name, which is last as it
/// may hold anything but a line's end; or, of a preset of filters, its
/// preamp, its filters and its name. How many bands a line has tells
/// their layout. The `preamp` line is the bands', as it was before there
/// were filters; theirs has its own.
fn encode(state: &State) -> String {
    let bands = |sound: &Sound| {
        sound.bands[..sound.layout.count()]
            .iter()
            .map(|gain| gain.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let sound = &state.sound;
    let mut text = format!(
        "{HEADER}\nenabled={}\nheadroom={}\nlimiter={}\nbalance={}\n\
         compressor={}\ncompression={},{},{},{}\n\
         preamp={}\nbass={}\ntreble={}\nbands={}\n",
        u8::from(state.enabled),
        u8::from(state.headroom),
        u8::from(state.limiter),
        state.balance,
        u8::from(state.compressor),
        state.compression.threshold,
        state.compression.ratio,
        state.compression.attack,
        state.compression.release,
        sound.preamp,
        sound.bass,
        sound.treble,
        bands(sound),
    );
    text.push_str(&format!(
        "parametric={}\nfilter-preamp={}\n",
        u8::from(sound.parametric),
        sound.filters.preamp
    ));
    for filter in sound.filters.as_slice() {
        text.push_str(&format!("filter={}\n", encode_filter(filter)));
    }
    for preset in &state.kept {
        let sound = &preset.sound;
        if sound.parametric {
            let filters: Vec<_> = sound.filters.as_slice().iter().map(encode_filter).collect();
            text.push_str(&format!(
                "{FILTERS_PRESET}={};{};{}\n",
                sound.filters.preamp,
                filters.join(&BETWEEN_FILTERS.to_string()),
                preset.name
            ));
            continue;
        }
        text.push_str(&format!(
            "{BANDS_PRESET}={},{},{};{};{}\n",
            sound.preamp,
            sound.bass,
            sound.treble,
            bands(sound),
            preset.name
        ));
    }
    text
}

fn parse(contents: &str) -> StoreResult<State> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown equalizer header".into());
    }
    let flag = |value: &str| match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err("an equalizer switch is neither 0 nor 1"),
    };
    let mut state = State::default();
    let mut sound = Sound::default();
    let mut filters = Vec::new();
    let mut filters_preamp = 0;
    for line in lines {
        let (key, value) = line
            .split_once('=')
            .ok_or("an equalizer line has no value")?;
        match key {
            "enabled" => state.enabled = flag(value)?,
            "headroom" => state.headroom = flag(value)?,
            "limiter" => state.limiter = flag(value)?,
            "balance" => {
                state.set_balance(value.parse()?);
            }
            "compressor" => state.compressor = flag(value)?,
            "compression" => {
                let [threshold, ratio, attack, release] = value.split(',').collect::<Vec<_>>()[..]
                else {
                    return Err("an equalizer's compression has four parts".into());
                };
                state.set_compression(Compression {
                    threshold: threshold.parse()?,
                    ratio: ratio.parse()?,
                    attack: attack.parse()?,
                    release: release.parse()?,
                });
            }
            "preamp" => sound.preamp = value.parse()?,
            "bass" => sound.bass = value.parse()?,
            "treble" => sound.treble = value.parse()?,
            "bands" => (sound.layout, sound.bands) = parse_bands(value)?,
            "parametric" => sound.parametric = flag(value)?,
            "filter-preamp" => filters_preamp = value.parse()?,
            "filter" => filters.extend(parse_filter(value)?),
            FILTERS_PRESET => {
                let mut parts = value.splitn(3, ';');
                let (Some(preamp), Some(listed), Some(name)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err("an equalizer preset misses a part".into());
                };
                let mut filters = Vec::new();
                for filter in listed
                    .split(BETWEEN_FILTERS)
                    .filter(|part| !part.is_empty())
                {
                    filters.extend(parse_filter(filter)?);
                }
                state.sound(Sound {
                    parametric: true,
                    filters: Filters::of(preamp.parse()?, filters),
                    ..Sound::default()
                });
                state.keep(name);
            }
            BANDS_PRESET => {
                let mut parts = value.splitn(3, ';');
                let (Some(levels), Some(bands), Some(name)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err("an equalizer preset misses a part".into());
                };
                // The preamp, then the bass and the treble, which a
                // preset kept before there were any does not have.
                let mut levels = levels.split(',').map(str::parse::<i16>);
                let mut level = || levels.next().transpose().map(Option::unwrap_or_default);
                let (layout, bands) = parse_bands(bands)?;
                // Through the setters, which hold a preset to its rules.
                state.sound(Sound {
                    preamp: level()?,
                    bass: level()?,
                    treble: level()?,
                    layout,
                    bands,
                    ..Sound::default()
                });
                state.keep(name);
            }
            // A later version's line.
            _ => {}
        }
    }
    sound.filters = Filters::of(filters_preamp, filters);
    state.sound(sound);
    state.unsaved = false;
    Ok(state)
}

/// The gains of a line of bands, and the layout that has that many.
fn parse_bands(value: &str) -> StoreResult<(Layout, [i16; MOST_BANDS])> {
    let gains = value
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<i16>, _>>()?;
    let layout = Layout::of_count(gains.len()).ok_or("an equalizer has 5, 10, 15 or 31 bands")?;
    let bands = std::array::from_fn(|band| gains.get(band).copied().unwrap_or(0));
    Ok((layout, bands))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_curve_is_flat_while_off_and_lowered_by_its_peak_while_on() {
        let mut equalizer = State::default();
        assert!(equalizer.choose("Bass boost"));
        assert_eq!(equalizer.curve(), Curve::FLAT);

        assert!(equalizer.enable(true));
        assert!(!equalizer.enable(true));
        let curve = equalizer.curve();
        assert_eq!(curve.layout, Layout::Ten);
        assert_eq!(curve.bands[..10], [60, 50, 30, 10, 0, 0, 0, 0, 0, 0]);
        assert_eq!(curve.bands[10..], [0; MOST_BANDS - 10]);
        // The bass is lifted 6 dB: the level makes room for it.
        assert!((-70..=-60).contains(&curve.gain), "{}", curve.gain);
        assert_eq!(equalizer.lowered(), -curve.gain);

        assert!(equalizer.set_preamp(20));
        assert_eq!(equalizer.curve().gain, curve.gain + 20);
        assert!(equalizer.set_headroom(false));
        assert_eq!(equalizer.curve().gain, 20);
        assert_eq!(equalizer.lowered(), 0);
    }

    #[test]
    fn gains_are_held_to_their_range_and_a_band_that_is_not_there_changes_nothing() {
        let mut equalizer = State::default();
        assert!(equalizer.set_band(0, 500));
        assert_eq!(equalizer.band(0), MOST_GAIN);
        assert!(!equalizer.set_band(0, MOST_GAIN));
        assert!(equalizer.set_preamp(-500));
        assert_eq!(equalizer.preamp(), -MOST_GAIN);
        // The filters' preamp goes as high, and twice as low.
        equalizer.set_parametric(true);
        assert!(equalizer.set_preamp(-500));
        assert_eq!(equalizer.preamp(), PREAMPS.0);
        assert!(equalizer.set_preamp(500));
        assert_eq!(equalizer.preamp(), MOST_GAIN);
        equalizer.set_parametric(false);
        assert_eq!(equalizer.preamp(), -MOST_GAIN);
        assert!(!equalizer.set_band(10, 10));
        assert_eq!(equalizer.band(10), 0);
        assert!(!equalizer.set_band(MOST_BANDS, 10));
    }

    #[test]
    fn another_layout_keeps_the_curve_on_the_bands_it_has() {
        let mut equalizer = State::default();
        equalizer.enable(true);
        assert_eq!(equalizer.layout(), Layout::Ten);
        assert!(!equalizer.set_layout(Layout::Ten));

        // One of the app's presets stays that preset on any bands.
        equalizer.choose("Rock");
        assert!(equalizer.set_layout(Layout::ThirtyOne));
        assert_eq!(equalizer.layout(), Layout::ThirtyOne);
        assert_eq!(equalizer.preset().as_deref(), Some("Rock"));
        // 31.5 Hz, 1 kHz and 20 kHz: where Rock is at 4, 0 and 4 dB.
        assert_eq!(
            (equalizer.band(2), equalizer.band(17), equalizer.band(30)),
            (40, 0, 40)
        );
        // 2.5 kHz is a third of the way from 2 kHz to 4 kHz: 2 to 3 dB.
        assert!(
            (22..=24).contains(&equalizer.band(21)),
            "{}",
            equalizer.band(21)
        );
        assert!(equalizer.set_band(30, 55));
        assert_eq!(equalizer.curve().layout, Layout::ThirtyOne);
        assert_eq!(equalizer.curve().bands[30], 55);
        for layout in Layout::ALL {
            equalizer.choose("Rock");
            equalizer.set_layout(layout);
            assert_eq!(equalizer.preset().as_deref(), Some("Rock"), "{layout:?}");
        }

        // The user's own sound keeps its curve: five bands take theirs
        // at 63 Hz, 250 Hz, 1 kHz, 4 kHz and 16 kHz.
        equalizer.set_layout(Layout::Ten);
        for (band, gain) in [10, 20, 30, 40, 50, 60, 70, 80, 90, 100]
            .into_iter()
            .enumerate()
        {
            equalizer.set_band(band, gain);
        }
        assert!(equalizer.set_layout(Layout::Five));
        assert_eq!(equalizer.preset(), None);
        let five: Vec<i16> = (0..5).map(|band| equalizer.band(band)).collect();
        assert_eq!(five, [20, 40, 60, 80, 100]);
        assert!(!equalizer.set_band(5, 10));
        assert_eq!(equalizer.curve().bands[5..], [0; MOST_BANDS - 5]);

        // A kept preset comes back with the bands it was kept on.
        assert!(equalizer.keep("Five"));
        equalizer.set_layout(Layout::Fifteen);
        assert_eq!(equalizer.preset(), None);
        assert!(equalizer.choose("Five"));
        assert_eq!(equalizer.layout(), Layout::Five);
        assert_eq!(equalizer.preset().as_deref(), Some("Five"));
        // And one of the app's is chosen on the bands there are.
        assert!(equalizer.choose("Jazz"));
        assert_eq!(equalizer.layout(), Layout::Five);
    }

    #[test]
    fn presets_are_chosen_kept_under_a_name_and_let_go() {
        let mut equalizer = State::default();
        assert_eq!(equalizer.preset().as_deref(), Some("Flat"));
        assert!(equalizer.choose("Rock"));
        assert!(!equalizer.choose("Rock"));
        assert!(!equalizer.choose("No such preset"));
        assert_eq!(equalizer.preset().as_deref(), Some("Rock"));

        // The user's own sound has no name until it is kept under one.
        assert!(equalizer.set_band(4, 35));
        assert_eq!(equalizer.preset(), None);
        assert!(!equalizer.keep("   "));
        assert!(!equalizer.keep("rock"));
        assert!(equalizer.keep("  My\tcar \n stereo "));
        assert!(!equalizer.keep("My car stereo"));
        assert_eq!(equalizer.preset().as_deref(), Some("My car stereo"));
        assert_eq!(equalizer.kept().len(), 1);

        // Kept again under its name, another sound replaces it.
        assert!(equalizer.set_preamp(-20));
        assert!(equalizer.keep("my car stereo"));
        assert_eq!(equalizer.kept().len(), 1);
        assert_eq!(equalizer.kept()[0].sound.preamp, -20);

        assert!(equalizer.choose("Flat"));
        assert_eq!(equalizer.preamp(), 0);
        assert!(equalizer.choose("my car stereo"));
        assert_eq!((equalizer.preamp(), equalizer.band(4)), (-20, 35));

        assert!(equalizer.forget("my car stereo"));
        assert!(!equalizer.forget("my car stereo"));
        assert_eq!(equalizer.band(4), 35);
        assert_eq!(equalizer.preset(), None);
    }

    #[test]
    fn a_change_is_unsaved_until_it_is_taken() {
        let mut equalizer = State::default();
        assert!(!equalizer.take_unsaved());
        equalizer.set_band(2, 10);
        equalizer.set_band(2, 10);
        assert!(equalizer.take_unsaved());
        assert!(!equalizer.take_unsaved());
    }

    #[test]
    fn the_equalizer_round_trips_with_its_kept_presets() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/equalizer.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        save_to(&path, &State::default()).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(State::default()));

        let mut equalizer = State::default();
        equalizer.choose("Vocal");
        equalizer.set_preamp(-15);
        equalizer.keep("Mine; with = signs");
        equalizer.choose("Electronic");
        equalizer.set_band(9, -75);
        equalizer.set_bass(45);
        equalizer.set_treble(-30);
        equalizer.keep("Warm");
        equalizer.set_layout(Layout::Five);
        equalizer.keep("Five");
        equalizer.set_layout(Layout::ThirtyOne);
        equalizer.set_band(30, 25);
        // Filters, and a preset of them between two of the bands.
        equalizer.set_parametric(true);
        equalizer.add_filter();
        equalizer.set_filter(0, filter(FilterKind::LowShelf, 105, 65, 707));
        equalizer.add_filter();
        equalizer.set_filter(
            1,
            Filter {
                on: false,
                ..filter(FilterKind::Peak, 4_300, -119, 1_300)
            },
        );
        equalizer.set_preamp(-131);
        equalizer.keep("Duo; a/b = c");
        equalizer.reset();
        equalizer.keep("No filters");
        equalizer.set_parametric(false);
        equalizer.keep("Thirds");
        equalizer.set_parametric(true);
        equalizer.add_filter();
        equalizer.set_filter(0, filter(FilterKind::HighShelf, 10_000, 56, 4_300));
        equalizer.set_balance(-35);
        equalizer.enable(true);
        equalizer.set_headroom(false);
        equalizer.set_limiter(false);
        equalizer.set_compressor(true);
        equalizer.set_compression(Compression {
            threshold: -245,
            ratio: 45,
            attack: 3,
            release: 400,
        });
        equalizer.take_unsaved();
        save_to(&path, &equalizer).unwrap();
        assert_eq!(load_from(&path).unwrap(), Some(equalizer));
    }

    #[test]
    fn a_file_that_is_not_an_equalizer_is_refused_and_its_gains_are_held() {
        assert!(parse("618player-equalizer-v9\n").is_err());
        assert!(parse(&format!("{HEADER}\nenabled=yes\n")).is_err());
        assert!(parse(&format!("{HEADER}\nbands=1,2,3\n")).is_err());
        assert!(parse(&format!("{HEADER}\npreset=0;name\n")).is_err());
        assert!(parse(&format!("{HEADER}\ncompression=-180,30\n")).is_err());

        let read = parse(&format!(
            "{HEADER}\nenabled=1\npreamp=900\nbands=0,0,0,0,0,0,0,0,0,-900\nlater=1\n"
        ))
        .unwrap();
        assert!(read.enabled());
        assert_eq!((read.preamp(), read.band(9)), (MOST_GAIN, -MOST_GAIN));
        assert_eq!(parse(&format!("{HEADER}\n")).unwrap(), State::default());

        // A preset kept before there was a bass and a treble has neither.
        let read = parse(&format!(
            "{HEADER}\npreset=-15;1,2,3,4,5,6,7,8,9,10;Old; one\n"
        ))
        .unwrap();
        let [preset] = read.kept() else {
            panic!("one preset was kept: {:?}", read.kept());
        };
        assert_eq!(preset.name.as_ref(), "Old; one");
        assert_eq!(
            (preset.sound.preamp, preset.sound.bass, preset.sound.treble),
            (-15, 0, 0)
        );
        assert_eq!(preset.sound.bands[9], 10);
    }

    fn filter(kind: FilterKind, hz: u16, gain: i16, q: u16) -> Filter {
        Filter {
            kind,
            hz,
            gain,
            q,
            on: true,
        }
    }

    #[test]
    fn a_file_from_before_there_were_filters_loads_and_one_with_them_is_still_its_shape() {
        // The file as it was written before: the bands play, no filter.
        let before = format!(
            "{HEADER}\nenabled=1\nheadroom=0\nlimiter=1\nbalance=0\ncompressor=0\n\
             compression=-180,30,10,150\npreamp=-20\nbass=10\ntreble=0\n\
             bands=0,0,0,0,0,0,0,0,0,30\npreset=-15,0,0;1,2,3,4,5,6,7,8,9,10;Old\n\
             preset=0,5,-5;1,2,3,4,5;Five\n"
        );
        let read = parse(&before).unwrap();
        assert!(read.enabled() && !read.parametric());
        assert!(read.filters().is_empty());
        assert_eq!((read.preamp(), read.bass(), read.band(9)), (-20, 10, 30));
        assert_eq!(read.kept().len(), 2);
        assert!(read.kept().iter().all(|preset| !preset.sound.parametric));

        // Written again with filters and a preset of them, what is new is
        // under keys of its own: without those lines, which is what a
        // version from before reads of it, the file is the one above.
        let mut with = read.clone();
        with.add_filter();
        with.set_filter(0, filter(FilterKind::Peak, 180, -50, 500));
        with.set_parametric(true);
        with.keep("Filters");
        with.set_parametric(false);
        with.remove_filter(0);
        let written = encode(&with);
        let new_keys = ["parametric=", "filter-preamp=", "filter=", "filter-preset="];
        assert_eq!(
            written
                .lines()
                .filter(|line| new_keys.iter().any(|key| line.starts_with(key)))
                .count(),
            3
        );
        let old: String = written
            .lines()
            .filter(|line| !new_keys.iter().any(|key| line.starts_with(key)))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(old, before);
        assert_eq!(parse(&written).unwrap().kept().len(), 3);

        // A filter's line is held to its range; one of a kind a later
        // version added is passed over, and one that is not a filter
        // refuses the file.
        let read = parse(&format!(
            "{HEADER}\nparametric=1\nfilter=peak,5,900,1,1\nfilter=notch,100,0,1000,1\n\
             filter=highshelf,9000,-20,707,0\n"
        ))
        .unwrap();
        assert!(read.parametric());
        assert_eq!(
            read.filters(),
            [
                filter(
                    FilterKind::Peak,
                    Filter::HZ.0,
                    Filter::MOST_GAIN,
                    Filter::Q.0
                ),
                Filter {
                    on: false,
                    ..filter(FilterKind::HighShelf, 9_000, -20, 707)
                },
            ]
        );
        assert!(parse(&format!("{HEADER}\nfilter=peak,100\n")).is_err());
        assert!(parse(&format!("{HEADER}\nfilter=peak,100,0,1000,yes\n")).is_err());
        assert!(parse(&format!("{HEADER}\nfilter-preset=0;peak,1,2,3,1\n")).is_err());
    }

    #[test]
    fn the_filters_play_in_place_of_the_bands_and_each_keeps_what_it_is_set_to() {
        let mut equalizer = State::default();
        equalizer.enable(true);
        equalizer.set_headroom(false);
        equalizer.set_band(0, 60);
        equalizer.set_bass(30);
        equalizer.set_preamp(-20);
        let bands = equalizer.curve();
        assert!(bands.bands[0] > 60);
        assert_eq!(bands.filters, [None; MOST_FILTERS]);

        // Set while the bands play, the filters change nothing that does.
        assert!(equalizer.add_filter());
        assert!(equalizer.set_filter(0, filter(FilterKind::Peak, 180, -50, 500)));
        assert!(equalizer.add_filter());
        assert!(equalizer.add_filter());
        assert!(equalizer.set_filter(2, filter(FilterKind::HighShelf, 9_000, 30, 707)));
        assert_eq!(equalizer.curve(), bands);

        // The filters play: the bands, the bass and the treble are sent at
        // rest, and the level is the filters' own preamp, not the bands'.
        // Each filter is in its place, and one that lifts nothing is not
        // sent.
        assert!(equalizer.set_parametric(true));
        assert!(!equalizer.set_parametric(true));
        assert_eq!(equalizer.curve().gain, 0);
        assert!(equalizer.set_preamp(-65));
        let filters = equalizer.curve();
        assert_eq!(filters.bands, [0; MOST_BANDS]);
        assert_eq!(filters.gain, -65);
        assert_eq!(filters.filters[0], equalizer.filter(0));
        assert_eq!(filters.filters[1], None);
        assert_eq!(filters.filters[2], equalizer.filter(2));
        assert_eq!(filters.filters[3..], [None; MOST_FILTERS - 3]);
        // The bands are as they were set, and move without being heard.
        assert_eq!((equalizer.band(0), equalizer.bass()), (60, 30));
        assert!(equalizer.set_band(1, 40));
        assert_eq!(equalizer.curve(), filters);

        // Off, a filter keeps what it is set to and is not sent.
        let off = Filter {
            on: false,
            ..filters.filters[0].unwrap()
        };
        assert!(equalizer.set_filter(0, off));
        assert_eq!(equalizer.curve().filters[0], None);
        assert_eq!(equalizer.filter(0), Some(off));

        // And back: the bands as they were left.
        assert!(equalizer.set_parametric(false));
        let back = equalizer.curve();
        assert_eq!(back.gain, -20);
        assert_eq!(back.filters, [None; MOST_FILTERS]);
        assert_eq!(back.bands[1], bands.bands[1] + 40);
        assert_eq!(equalizer.filters().len(), 3);

        // While it is off, none of it plays.
        equalizer.set_parametric(true);
        equalizer.enable(false);
        assert_eq!(equalizer.curve(), Curve::FLAT);
    }

    #[test]
    fn filters_are_added_set_within_their_range_and_taken_out() {
        let mut equalizer = State::default();
        assert!(equalizer.filters().is_empty());
        assert_eq!(equalizer.filter(0), None);
        for count in 1..=MOST_FILTERS {
            assert!(equalizer.add_filter());
            assert_eq!(equalizer.filters().len(), count);
        }
        // As many as there may be: another is not added.
        assert!(!equalizer.add_filter());
        assert_eq!(equalizer.filters().len(), MOST_FILTERS);
        assert_eq!(equalizer.filter(MOST_FILTERS - 1), Some(Filter::default()));
        assert_eq!(Filter::default(), filter(FilterKind::Peak, 1_000, 0, 1_000));

        let wild = filter(FilterKind::LowShelf, 5, -900, 60_000);
        assert!(equalizer.set_filter(3, wild));
        assert_eq!(
            equalizer.filter(3),
            Some(filter(
                FilterKind::LowShelf,
                Filter::HZ.0,
                -Filter::MOST_GAIN,
                Filter::Q.1
            ))
        );
        assert!(!equalizer.set_filter(3, wild));
        assert!(!equalizer.set_filter(MOST_FILTERS, wild));

        // Taken out, the ones after it move up.
        assert!(equalizer.set_filter(4, filter(FilterKind::Peak, 440, 10, 2_000)));
        assert!(equalizer.remove_filter(3));
        assert_eq!(equalizer.filters().len(), MOST_FILTERS - 1);
        assert_eq!(equalizer.filter(3).map(|filter| filter.hz), Some(440));
        assert!(!equalizer.remove_filter(MOST_FILTERS - 1));
        assert!(equalizer.take_unsaved());
    }

    #[test]
    fn the_headroom_makes_room_for_what_the_filters_lift() {
        let mut equalizer = State::default();
        equalizer.enable(true);
        equalizer.choose("Bass boost");
        let for_bands = equalizer.lowered();
        assert!(for_bands >= 60);

        // The filters play: with none that lifts, no room is made, whatever
        // the bands are set to.
        equalizer.set_parametric(true);
        assert_eq!(equalizer.lowered(), 0);
        equalizer.add_filter();
        equalizer.set_filter(0, filter(FilterKind::Peak, 1_000, -60, 1_000));
        assert_eq!(equalizer.lowered(), 0);

        // One that lifts: its gain. Two that meet: more than either.
        equalizer.set_filter(0, filter(FilterKind::Peak, 1_000, 60, 1_000));
        assert_eq!(equalizer.lowered(), 60);
        assert_eq!(equalizer.curve().gain, -60);
        equalizer.add_filter();
        equalizer.set_filter(1, filter(FilterKind::Peak, 1_200, 60, 1_000));
        let met = equalizer.lowered();
        assert!((100..120).contains(&met), "{met}");
        // A narrow one between two points of any grid is found.
        equalizer.set_filter(1, filter(FilterKind::Peak, 7_777, 240, 20_000));
        assert!(
            (239..=241).contains(&equalizer.lowered()),
            "{}",
            equalizer.lowered()
        );

        // Off, it lifts nothing; and the bands' room is theirs again.
        let off = Filter {
            on: false,
            ..equalizer.filter(1).unwrap()
        };
        equalizer.set_filter(1, off);
        assert_eq!(equalizer.lowered(), 60);
        equalizer.set_parametric(false);
        assert_eq!(equalizer.lowered(), for_bands);
        equalizer.set_headroom(false);
        equalizer.set_parametric(true);
        assert_eq!(equalizer.curve().gain, 0);
    }

    #[test]
    fn a_preset_is_of_the_bands_or_of_the_filters_and_leaves_the_other_half() {
        let mut equalizer = State::default();
        equalizer.choose("Rock");
        // Filters set while the bands play are not part of their sound.
        equalizer.add_filter();
        equalizer.set_filter(0, filter(FilterKind::Peak, 180, -50, 500));
        assert_eq!(equalizer.preset().as_deref(), Some("Rock"));
        assert!(equalizer.keep("Bands"));
        assert_eq!(equalizer.kept()[0].sound.filters, Filters::default());

        // The filters' sound is the preamp and the filters: the user's own
        // until it is kept, whatever the bands are.
        equalizer.set_parametric(true);
        equalizer.set_preamp(-35);
        assert_eq!(equalizer.preset(), None);
        assert!(equalizer.keep("Filters"));
        assert_eq!(equalizer.preset().as_deref(), Some("Filters"));
        equalizer.set_band(0, -10);
        assert_eq!(equalizer.preset().as_deref(), Some("Filters"));
        assert!(equalizer.set_filter(0, filter(FilterKind::Peak, 180, -45, 500)));
        assert_eq!(equalizer.preset(), None);

        // One of the app's is of the bands: they play, on its sound, and
        // the filters stay as the user has them for the way back, their
        // preamp with them.
        assert!(equalizer.choose("Jazz"));
        assert!(!equalizer.parametric());
        assert_eq!(equalizer.preset().as_deref(), Some("Jazz"));
        assert_eq!(equalizer.preamp(), 0);
        assert_eq!(equalizer.filter(0).map(|filter| filter.gain), Some(-45));
        assert!(equalizer.set_parametric(true));
        assert_eq!(equalizer.filter(0).map(|filter| filter.gain), Some(-45));
        assert_eq!(equalizer.preamp(), -35);

        // A kept one of the filters: they play, as they were kept, with
        // its preamp, and the bands stay as they are.
        equalizer.set_parametric(false);
        assert!(equalizer.choose("Filters"));
        assert!(equalizer.parametric());
        assert_eq!(equalizer.preamp(), -35);
        assert_eq!(equalizer.filter(0).map(|filter| filter.gain), Some(-50));
        assert_eq!(equalizer.preset().as_deref(), Some("Filters"));
        // The bands are Jazz still, at their own preamp.
        assert!(equalizer.set_parametric(false));
        assert_eq!(equalizer.band(0), 30);
        assert_eq!(equalizer.preamp(), 0);
        assert_eq!(equalizer.preset().as_deref(), Some("Jazz"));

        // Rest: the bands' while they play, with the filters left; then
        // the filters', which go, with the bands left.
        equalizer.set_band(3, 20);
        assert!(equalizer.reset());
        assert_eq!(equalizer.preset().as_deref(), Some("Flat"));
        assert_eq!(equalizer.filters().len(), 1);
        equalizer.choose("Rock");
        equalizer.set_parametric(true);
        equalizer.set_preamp(-35);
        assert!(equalizer.reset());
        assert!(equalizer.parametric());
        assert!(equalizer.filters().is_empty());
        assert_eq!(equalizer.preamp(), 0);
        // No filter and no preamp is as flat as the bands at rest.
        assert_eq!(equalizer.preset().as_deref(), Some("Flat"));
        assert!(!equalizer.reset());
        // The bands are Rock still, which was kept under a name.
        equalizer.set_parametric(false);
        assert_eq!(equalizer.preset().as_deref(), Some("Bands"));

        // Another layout of bands that do not play keeps the app's preset
        // they are, and the filters.
        equalizer.set_parametric(true);
        equalizer.add_filter();
        assert!(equalizer.set_layout(Layout::Five));
        assert_eq!(equalizer.filters().len(), 1);
        equalizer.set_parametric(false);
        assert_eq!(equalizer.preset().as_deref(), Some("Rock"));
    }

    #[test]
    fn a_filter_list_takes_the_place_of_the_filters_and_brings_its_preamp() {
        let duo = import::parse(
            "Preamp: -13.1267 dB\r\n\
             Filter 1: ON PK Fc 22 Hz Gain 1.7 dB Q 0.7\r\n\
             Filter 2: OFF PK Fc 180 Hz Gain -5 dB Q 0.5\r\n\
             Filter 3: ON HSC Fc 10000 Hz Gain 5.6 dB Q 4.3\r\n",
        );
        let mut equalizer = State::default();
        equalizer.enable(true);
        equalizer.choose("Rock");
        equalizer.add_filter();
        equalizer.add_filter();
        equalizer.add_filter();
        equalizer.add_filter();
        equalizer.take_unsaved();
        assert!(equalizer.headroom());

        // The list's filters are the filters, and they play, at the level
        // the list names, which is below what a band goes to. The
        // headroom stays on and makes the room the shelf needs; the
        // preamp is what the list lowers past that.
        assert!(equalizer.import(&duo));
        assert!(equalizer.parametric());
        assert_eq!(
            equalizer.filters(),
            [
                filter(FilterKind::Peak, 22, 17, 700),
                Filter {
                    on: false,
                    ..filter(FilterKind::Peak, 180, -50, 500)
                },
                filter(FilterKind::HighShelf, 10_000, 56, 4_300),
            ]
        );
        assert!(equalizer.headroom());
        let room = equalizer.lowered();
        assert!((100..131).contains(&room), "{room}");
        assert_eq!(equalizer.filters_room(), Some(room));
        assert_eq!(equalizer.preamp(), -131 + room);
        let curve = equalizer.curve();
        assert_eq!(curve.gain, -131);
        assert_eq!(curve.filters[1], None);
        assert_eq!(curve.bands, [0; MOST_BANDS]);
        assert!(equalizer.take_unsaved());
        // The bands are left for the way back, their preamp too.
        equalizer.set_parametric(false);
        assert_eq!(equalizer.preamp(), 0);
        assert_eq!(equalizer.preset().as_deref(), Some("Rock"));
        assert_eq!(equalizer.filters_room(), None);
        // Read again, the same list changes nothing but what was changed.
        assert!(equalizer.import(&duo));
        assert!(!equalizer.import(&duo));

        // With the headroom off, the list's preamp is the preamp.
        equalizer.set_headroom(false);
        assert!(equalizer.import(&duo));
        assert_eq!(equalizer.preamp(), -131);
        assert_eq!(equalizer.curve().gain, -131);
        assert!(!equalizer.headroom());
        assert_eq!(equalizer.filters_room(), None);

        // A list that lifts by less than its preamp lowers is not lifted
        // back to full scale: the headroom makes all the room there is to
        // make, and the level is the headroom's.
        equalizer.set_headroom(true);
        let loud = import::parse("Preamp: -2 dB\nFilter 1: ON PK Fc 1000 Hz Gain 6 dB Q 1\n");
        assert!(equalizer.import(&loud));
        assert_eq!((equalizer.preamp(), equalizer.lowered()), (0, 60));

        // A list with no preamp has none: the last list's does not stay.
        equalizer.set_preamp(-20);
        let bare = import::parse("Filter 1: ON LSC Fc 105 Hz Gain 6.5 dB Q 0.71\n");
        assert!(equalizer.import(&bare));
        assert_eq!(equalizer.filters().len(), 1);
        assert_eq!(equalizer.preamp(), 0);
        assert!(equalizer.headroom());
        assert_eq!(equalizer.lowered(), 65);
        equalizer.set_preamp(-20);

        // One with no filter changes nothing, whatever else it names.
        equalizer.take_unsaved();
        let none = import::parse("Preamp: -3 dB\nFilter 1: ON LP Fc 100 Hz\n");
        assert!(!equalizer.import(&none));
        assert_eq!(equalizer.preamp(), -20);
        assert!(equalizer.headroom());
        assert_eq!(equalizer.filters().len(), 1);
        assert!(!equalizer.take_unsaved());
    }

    #[test]
    fn the_curve_drawn_is_the_one_that_plays_on_or_off() {
        let mut equalizer = State::default();
        // Nothing lifted: level from one end to the other.
        let flat = response(&equalizer.shape());
        assert_eq!(flat.points.len(), RESPONSE_STEPS + 1);
        assert_eq!(
            (flat.points[0].0, flat.points[RESPONSE_STEPS].0),
            (0.0, 1.0)
        );
        assert!(flat.points.iter().all(|(_, db)| *db == 0.0));
        assert!(flat.marks.is_empty());
        assert_eq!(along(20.0), 0.0);
        assert_eq!(along(20_000.0), 1.0);
        assert!((along(632.5) - 0.5).abs() < 0.001);
        assert_eq!((along(1.0), along(96_000.0)), (0.0, 1.0));

        // The bands', with the bass on top, while the equalizer is off
        // too; neither the preamp nor the headroom moves it.
        let at = |response: &Response, hz: f64| {
            let place = along(hz);
            let nearest = response
                .points
                .iter()
                .min_by(|a, b| (a.0 - place).abs().total_cmp(&(b.0 - place).abs()));
            nearest.unwrap().1
        };
        equalizer.set_band(5, 60);
        equalizer.set_preamp(-50);
        let bands = response(&equalizer.shape());
        assert!(
            (at(&bands, 1_000.0) - 6.0).abs() < 0.1,
            "{}",
            at(&bands, 1_000.0)
        );
        assert!(at(&bands, 60.0).abs() < 0.2);
        equalizer.set_bass(60);
        assert!(at(&response(&equalizer.shape()), 60.0) > 4.0);
        equalizer.enable(true);
        assert_eq!(response(&equalizer.shape()).marks, []);

        // The filters', once they play: each that does is marked where it
        // sits, at the curve's height there, however narrow it is.
        equalizer.add_filter();
        equalizer.set_filter(0, filter(FilterKind::HighShelf, 2_000, -80, 707));
        equalizer.add_filter();
        equalizer.set_filter(1, filter(FilterKind::Peak, 7_777, 120, 20_000));
        equalizer.add_filter();
        assert_eq!(response(&equalizer.shape()).marks, []);
        equalizer.set_parametric(true);
        let filters = response(&equalizer.shape());
        assert!(at(&filters, 60.0).abs() < 0.1);
        assert_eq!(filters.marks.len(), 2);
        assert_eq!(filters.marks[0].0, along(2_000.0));
        assert!(
            (filters.marks[0].1 + 4.0).abs() < 0.1,
            "{:?}",
            filters.marks
        );
        // 12 dB on a shelf that is 8 dB down there.
        assert!(
            (filters.marks[1].1 - 4.0).abs() < 0.2,
            "{:?}",
            filters.marks
        );
        assert!(filters.points.iter().any(|point| {
            (point.0 - filters.marks[1].0).abs() < 1e-6
                && (point.1 - filters.marks[1].1).abs() < 1e-3
        }));
        assert!(filters.points.windows(2).all(|pair| pair[0].0 < pair[1].0));
        // Its highest point is what the headroom lowers by.
        let highest = filters
            .points
            .iter()
            .fold(0.0_f32, |highest, point| highest.max(point.1));
        assert!((highest * 10.0 - f32::from(equalizer.lowered())).abs() < 1.0);
    }

    #[test]
    fn the_bass_and_the_treble_shape_the_ends_and_the_balance_is_not_a_preset_s() {
        let mut equalizer = State::default();
        equalizer.enable(true);
        equalizer.set_headroom(false);
        assert!(equalizer.set_bass(60));
        assert!(!equalizer.set_bass(60));
        let curve = equalizer.curve();
        // All of it at the lowest band, half at 180 Hz, nothing up high.
        assert!((56..=60).contains(&curve.bands[0]), "{:?}", curve.bands);
        assert!((15..=25).contains(&curve.bands[3]), "{:?}", curve.bands);
        assert_eq!(curve.bands[9], 0);
        // The faders stay where they are, and the sound is the user's own.
        assert_eq!(equalizer.band(0), 0);
        assert_eq!(equalizer.preset(), None);

        assert!(equalizer.set_treble(-500));
        assert_eq!(equalizer.treble(), -MOST_GAIN);
        let curve = equalizer.curve();
        assert!((-120..=-105).contains(&curve.bands[9]), "{:?}", curve.bands);

        // With headroom, the level makes room for what the bass lifts.
        assert!(equalizer.set_headroom(true));
        assert!(equalizer.lowered() >= 55, "{}", equalizer.lowered());

        assert!(equalizer.set_balance(-120));
        assert_eq!(equalizer.balance(), -MOST_BALANCE);
        assert!(equalizer.set_limiter(false));
        assert!(!equalizer.set_limiter(false));
        let curve = equalizer.curve();
        assert_eq!((curve.balance, curve.limiter), (-MOST_BALANCE, false));

        // The compressor is in the curve while it is on, held to its range.
        assert_eq!(curve.compression, None);
        assert!(equalizer.set_compressor(true));
        assert_eq!(equalizer.curve().compression, Some(Compression::default()));
        assert!(equalizer.set_compression(Compression {
            threshold: 50,
            ratio: 1,
            attack: 0,
            release: 5_000,
        }));
        assert_eq!(
            equalizer.compression(),
            Compression {
                threshold: THRESHOLDS.1,
                ratio: RATIOS.0,
                attack: ATTACKS.0,
                release: RELEASES.1,
            }
        );
        assert!(!equalizer.set_compression(equalizer.compression()));

        // A preset is a sound: it leaves the balance, the limiter and
        // the compressor.
        assert!(equalizer.choose("Flat"));
        assert!(equalizer.compressor());
        assert_eq!((equalizer.bass(), equalizer.treble()), (0, 0));
        assert_eq!(equalizer.balance(), -MOST_BALANCE);
        assert!(!equalizer.limiter());
    }
}
