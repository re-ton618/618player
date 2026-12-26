//! Two libraries beside each other: this device's and that of another of
//! the user's own, as it told it. What either has that the other lacks is
//! what a sync may send; nothing here, and nothing that follows from it,
//! takes anything away on either side.
//!
//! A song is one the other side has when the two are the same by
//! [`super::identity`], the rules a room and the duplicate finder go by, or
//! when they are the same file to all appearances: some files say nothing
//! to be matched by, and would be offered again after every sync. What a
//! side has is told of each song ([`There`]):
//!
//! - it lacks it: the song is there to be sent;
//! - it has it, in the same form;
//! - it has it in another version ([`There::Apart`]): in another format, on
//!   another album, or one that is not surely the same recording. Whether
//!   that is wanted as well is for the user to say, who is told both
//!   ([`Entry::format`]);
//! - it lacks it, but another copy of the same song goes already
//!   ([`There::Twice`]).
//!
//! An identifier in a file's tags counts for less here than elsewhere, as a
//! song that is wrongly taken for another is never offered, and its rating
//! goes to the other: one that a library has on songs of different names is
//! not counted at all, and any other only together with a second sign.
//!
//! Songs are told by their place in the list they came in, on either side:
//! an id is another device's word, and two may be the same.

pub(crate) mod opinions;
pub(crate) mod playlists;
#[allow(dead_code)]
pub(crate) mod plays;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use super::identity::{Folded, MatchLevel, TrackIdentity, DURATION_REJECT_MS};
use super::track::{MetadataState, Quality, Track};
use super::Opinion;

/// How much of the larger of two bitrates they may be apart to be one
/// format: a stream of a varying rate is told by its average.
const RATES_APART: u32 = 8;
/// The songs of a library that are compared, at most.
pub(crate) const MOST_SONGS: usize = 200_000;
/// Of the songs that share an identifier or a name with one, how many are
/// looked at, the nearest to it in length first: a library that has
/// thousands under one is either wrong or made to keep this device busy.
const MOST_ALIKE: usize = 64;

/// What a file is encoded as, as far as it says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Format {
    pub(crate) codec: Option<String>,
    pub(crate) bit_depth: Option<u8>,
    pub(crate) sample_rate: Option<u32>,
    pub(crate) bitrate_kbps: Option<u32>,
}

impl Format {
    fn of(track: &Track) -> Self {
        Self {
            codec: track.codec.clone(),
            bit_depth: track.bit_depth,
            sample_rate: track.sample_rate,
            bitrate_kbps: track.bitrate_kbps,
        }
    }

    /// Whether nothing tells the two apart. What either does not say is no
    /// difference.
    fn is_like(&self, other: &Self) -> bool {
        fn agree<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
            one.zip(other).is_none_or(|(one, other)| one == other)
        }
        if !agree(self.codec.as_deref(), other.codec.as_deref())
            || self.bit_depth.is_some() != other.bit_depth.is_some()
        {
            return false;
        }
        if self.bit_depth.is_some() {
            // A lossless stream's bitrate says how well it was packed.
            return self.bit_depth == other.bit_depth && agree(self.sample_rate, other.sample_rate);
        }
        self.bitrate_kbps.zip(other.bitrate_kbps).is_none_or(|(one, other)| {
            one.abs_diff(other) <= one.max(other) / RATES_APART
        })
    }

    /// How finely it holds the sound, to choose between two copies.
    fn fineness(&self) -> (Option<Quality>, Option<u32>) {
        let quality = self.bit_depth.map(Quality::Depth);
        (quality.or(self.bitrate_kbps.map(Quality::Bitrate)), self.sample_rate)
    }
}

/// A song of a library, as one device tells it to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Its track in the library it is of.
    pub(crate) id: i64,
    pub(crate) song: TrackIdentity,
    pub(crate) format: Format,
    /// The number its side knows its album by, equal for two songs of one;
    /// none for a song of no album.
    pub(crate) album: Option<u32>,
    /// Who its album is filed under, and its place there: the disc, then the
    /// number on it.
    pub(crate) album_artist: Option<String>,
    pub(crate) place: (Option<u32>, Option<u32>),
    /// The bytes of its file.
    pub(crate) size: u64,
    /// Its file is there to be sent. One on a drive that is unplugged is
    /// not, and is told of so that it is not sent here once more.
    pub(crate) can_go: bool,
    pub(crate) opinion: Opinion,
}

impl Entry {
    /// What there is to tell of `track`; none when its file is gone or
    /// yet to be read. `is_away` says that it is only out of reach, with the
    /// whole folder it is in.
    pub(crate) fn of(track: &Track, is_away: bool) -> Option<Self> {
        let is_told = (track.present || is_away)
            && track.size > 0
            && track.metadata_state != MetadataState::Pending;
        is_told.then(|| Self {
            id: track.id,
            song: TrackIdentity::of(track),
            format: Format::of(track),
            album: None,
            album_artist: track.album_artist.clone(),
            place: (track.disc_number, track.track_number),
            size: track.size,
            can_go: track.present,
            opinion: track.opinion,
        })
    }
}

/// What the other side has of a song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum There {
    Lacks,
    /// The song at this place of the other side's list, in the same form.
    Has(usize),
    /// Another version of it, at this place of the other side's list. It is
    /// `sure` when the two are one recording, as far as can be told.
    Apart { at: usize, sure: bool },
    /// Nothing, but the song at this place of its own side's list is a copy
    /// of it at least as good, and goes.
    Twice(usize),
}

impl There {
    /// Where the other side has the very song, in whatever version.
    pub(crate) fn same(self) -> Option<usize> {
        match self {
            Self::Has(at) | Self::Apart { at, sure: true } => Some(at),
            Self::Lacks | Self::Apart { sure: false, .. } | Self::Twice(_) => None,
        }
    }

    /// Whether it is to be sent unless the user says otherwise.
    pub(crate) fn is_wanted(self) -> bool {
        self == Self::Lacks
    }

    /// Whether the user may have it sent at all.
    pub(crate) fn may_go(self) -> bool {
        !matches!(self, Self::Has(_))
    }
}

/// What each side has of the other's songs, in the order of its list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Compared {
    /// What the other device has of this one's songs.
    pub(crate) ours: Vec<There>,
    /// What this device has of the other's.
    pub(crate) theirs: Vec<There>,
    /// The songs of both sides, theirs behind this device's own, in sets of
    /// the copies of one: of each the first of its set. Every two that are
    /// surely the same are in one, on one side as across the two, and not
    /// only the one that stands for a song on the other: two copies may be
    /// tied by a third alone, and one more that is sent must part none.
    set: Vec<usize>,
}

/// Where a song of one side is on the other once the sync is done: what a
/// playlist and an opinion are about there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Item {
    /// At this place of the other side's list, all along.
    There(usize),
    /// It is sent: the song at this place of its own side's list.
    Comes(usize),
}

impl Item {
    /// Where `song` is, of which the other side has `there`, when `goes`
    /// tells which songs are sent; none when it stays behind.
    fn of(song: usize, there: There, goes: impl Fn(usize) -> bool) -> Option<Self> {
        if let Some(at) = there.same() {
            return Some(Self::There(at));
        }
        let copy = match there {
            There::Twice(better) if !goes(song) => better,
            _ => song,
        };
        goes(copy).then_some(Self::Comes(copy))
    }
}

/// Compares this device's songs with the other's.
pub(crate) fn songs(ours: &[Entry], theirs: &[Entry]) -> Compared {
    let (us, them) = (Side::of(ours), Side::of(theirs));
    let mut set: Vec<usize> = (0..ours.len() + theirs.len()).collect();
    let sides = [(&us, 0), (&them, ours.len())];
    for (side, start) in sides {
        for (other, other_start) in sides {
            for at in 0..side.entries.len() {
                for copy in side.copies(at, other) {
                    join(&mut set, start + at, other_start + copy);
                }
            }
        }
    }
    Compared {
        ours: us.beside(&them),
        theirs: them.beside(&us),
        set: (0..set.len()).map(|at| root(&mut set, at)).collect(),
    }
}

/// The first of the set that the song at `at` is of. Each song of a `set`
/// leads to one before it, and the first to itself.
fn root(set: &mut [usize], mut at: usize) -> usize {
    while set[at] != at {
        set[at] = set[set[at]];
        at = set[at];
    }
    at
}

/// Makes the sets that the two are of one.
fn join(set: &mut [usize], one: usize, other: usize) {
    let (one, other) = (root(set, one), root(set, other));
    set[one.max(other)] = one.min(other);
}

/// One side's songs, each to be looked up by what it is.
struct Side<'a> {
    entries: &'a [Entry],
    folded: Vec<Folded>,
    /// The songs by their places, under their identifiers and under their
    /// names; those of one name the shortest first, after those that do not
    /// say how long they are.
    by_identifier: HashMap<String, Vec<usize>>,
    by_key: HashMap<String, Vec<(Option<u64>, usize)>>,
    /// And by what their files are to all appearances.
    files: HashMap<(u64, &'a str), usize>,
}

impl<'a> Side<'a> {
    fn of(entries: &'a [Entry]) -> Self {
        let mut folded: Vec<Folded> = entries.iter().map(|entry| entry.song.folded()).collect();
        let shared = shared_identifiers(&folded);
        if !shared.is_empty() {
            for folded in &mut folded {
                folded.drop_identifiers(|id| shared.contains(id));
            }
        }
        let mut by_identifier: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_key: HashMap<String, Vec<(Option<u64>, usize)>> = HashMap::new();
        for (at, folded) in folded.iter().enumerate() {
            for id in folded.identifiers() {
                by_identifier.entry(id.clone()).or_default().push(at);
            }
            if let Some(key) = folded.key() {
                by_key.entry(key.clone()).or_default().push((folded.length(), at));
            }
        }
        by_key.values_mut().for_each(|songs| songs.sort_unstable());
        let files = entries.iter().enumerate().rev().map(|(at, entry)| (file(entry), at)).collect();
        Self {
            entries,
            folded,
            by_identifier,
            by_key,
            files,
        }
    }

    /// The songs of this side that may be the one of `folded`, the surest
    /// first, of a bounded number that are looked at.
    fn matches(&self, folded: &Folded) -> Vec<(MatchLevel, usize)> {
        let mut places: Vec<usize> = Vec::new();
        for id in folded.identifiers() {
            places.extend(self.by_identifier.get(id).into_iter().flatten().take(MOST_ALIKE));
        }
        if let Some(songs) = folded.key().and_then(|key| self.by_key.get(key)) {
            let (untimed, timed) = songs.split_at(songs.partition_point(|(length, _)| length.is_none()));
            places.extend(untimed.iter().take(MOST_ALIKE).map(|(_, at)| at));
            places.extend(nearest(timed, folded.length()).map(|(_, at)| at));
        }
        places.sort_unstable();
        places.dedup();
        let mut matches: Vec<(MatchLevel, usize)> = places
            .into_iter()
            .filter_map(|at| {
                let other = &self.folded[at];
                let level = folded.compare(other)?;
                (level < MatchLevel::Exact || folded.is_backed_by(other)).then_some((level, at))
            })
            .collect();
        matches.sort_unstable_by_key(|&(level, at)| (Reverse(level), at));
        matches
    }

    /// What `other` has of this side's songs.
    fn beside(&self, other: &Self) -> Vec<There> {
        let mut there: Vec<There> =
            (0..self.entries.len()).map(|at| self.found(at, other)).collect();
        self.mark_twice(&mut there);
        there
    }

    fn found(&self, at: usize, other: &Self) -> There {
        let (entry, folded) = (&self.entries[at], &self.folded[at]);
        if let Some(same) = other.same_file(entry) {
            return There::Has(same);
        }
        let mut apart: Option<(usize, bool)> = None;
        for (level, place) in other.matches(folded) {
            let theirs = &other.folded[place];
            let is_strong = level >= MatchLevel::Strong;
            if is_strong
                && !folded.is_of_another_album(theirs)
                && entry.format.is_like(&other.entries[place].format)
            {
                return There::Has(place);
            }
            // The surest come first, but one that only differs by its album
            // is graded as low as one that may be another take.
            let sure = is_sure(level, folded, theirs);
            if apart.is_none_or(|(_, before)| sure && !before) {
                apart = Some((place, sure));
            }
        }
        apart.map_or(There::Lacks, |(at, sure)| There::Apart { at, sure })
    }

    /// The songs of `other` that are surely the one at `at`, in whatever
    /// version.
    fn copies(&self, at: usize, other: &Self) -> impl Iterator<Item = usize> {
        let folded = &self.folded[at];
        let is_copy = move |&(level, place): &(MatchLevel, usize)| is_sure(level, folded, &other.folded[place]);
        let copies = other.matches(folded).into_iter().filter(is_copy).map(|(_, place)| place);
        copies.chain(other.same_file(&self.entries[at]))
    }

    /// The song of this side that is the file of `entry` to all appearances.
    fn same_file(&self, entry: &Entry) -> Option<usize> {
        let same = *self.files.get(&file(entry))?;
        (self.entries[same].song == entry.song).then_some(same)
    }

    /// Of several copies of one song that the other side lacks only the
    /// best goes. One on another album is no copy: both albums are to be
    /// whole there.
    fn mark_twice(&self, there: &mut [There]) {
        let mut lacking: Vec<usize> =
            (0..there.len()).filter(|&at| self.goes(at, there)).collect();
        lacking.sort_by_key(|&at| Reverse(self.entries[at].format.fineness()));
        for at in lacking {
            let folded = &self.folded[at];
            let is_copy = |place: usize| {
                place != at
                    && self.goes(place, there)
                    && !folded.is_of_another_album(&self.folded[place])
            };
            let copies = self.matches(folded).into_iter();
            let better = copies
                .take_while(|(level, _)| *level >= MatchLevel::Strong)
                .map(|(_, place)| place)
                .filter(|&place| is_copy(place))
                .find(|&place| self.is_better(place, at));
            if let Some(better) = better {
                there[at] = There::Twice(better);
            }
        }
    }

    /// Whether the song at `at` is one to be sent, before the user has a say.
    fn goes(&self, at: usize, there: &[There]) -> bool {
        there[at].is_wanted() && self.entries[at].can_go
    }

    /// Whether the copy at `one` goes rather than the one at `other`: the
    /// finer, and of two alike the first.
    fn is_better(&self, one: usize, other: usize) -> bool {
        let rank = |at: usize| (self.entries[at].format.fineness(), Reverse(at));
        rank(one) > rank(other)
    }
}

/// Whether two that match at `level` are one recording, as far as can be told.
fn is_sure(level: MatchLevel, one: &Folded, other: &Folded) -> bool {
    level >= MatchLevel::Strong || one.is_as_long(other)
}

/// The identifiers that songs of different names have in common, which say
/// nothing of any of them.
fn shared_identifiers(folded: &[Folded]) -> HashSet<String> {
    let mut names: HashMap<&String, &String> = HashMap::new();
    let mut shared = HashSet::new();
    for folded in folded {
        let Some(key) = folded.key() else {
            continue;
        };
        for id in folded.identifiers() {
            if *names.entry(id).or_insert(key) != key {
                shared.insert(id.clone());
            }
        }
    }
    shared
}

/// Of `songs`, the shortest first, those nearest to `length` and not too far
/// from it to be the same; where it is not known, the first.
fn nearest(songs: &[(Option<u64>, usize)], length: Option<u64>) -> impl Iterator<Item = &(Option<u64>, usize)> {
    let start = length.map_or(0, |length| songs.partition_point(|(own, _)| *own < Some(length)));
    let far = move |song: Option<&(Option<u64>, usize)>| match (song?.0, length) {
        (Some(own), Some(length)) => Some(own.abs_diff(length)).filter(|far| *far <= DURATION_REJECT_MS),
        _ => Some(0),
    };
    let (mut before, mut after) = (start, start);
    std::iter::from_fn(move || {
        let down = far(before.checked_sub(1).and_then(|at| songs.get(at)));
        let up = far(songs.get(after));
        if up.is_some_and(|up| down.is_none_or(|down| up <= down)) {
            after += 1;
            Some(&songs[after - 1])
        } else {
            down?;
            before -= 1;
            Some(&songs[before])
        }
    })
    .take(MOST_ALIKE)
}

/// What a file is looked up by when its looks are to tell it: two as long
/// to the byte that say the very same of their song are one.
fn file(entry: &Entry) -> (u64, &str) {
    (entry.size, &entry.song.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A song of an album, four minutes long, as a file of `format` has it.
    pub(super) fn entry(id: i64, title: &str, format: Format) -> Entry {
        Entry {
            id,
            song: TrackIdentity {
                title: title.to_owned(),
                artist: Some("Someone".to_owned()),
                album: Some("Songs".to_owned()),
                duration_ms: Some(240_000),
                ..TrackIdentity::default()
            },
            format,
            album: None,
            album_artist: None,
            place: (None, None),
            size: 1_000 + id.unsigned_abs(),
            can_go: true,
            opinion: Opinion::default(),
        }
    }

    pub(super) fn flac() -> Format {
        Format {
            codec: Some("FLAC".to_owned()),
            bit_depth: Some(16),
            sample_rate: Some(44_100),
            bitrate_kbps: Some(900),
        }
    }

    pub(super) fn mp3(kbps: u32) -> Format {
        Format {
            codec: Some("MP3".to_owned()),
            bit_depth: None,
            sample_rate: Some(44_100),
            bitrate_kbps: Some(kbps),
        }
    }

    fn with(entry: Entry, change: impl FnOnce(&mut TrackIdentity)) -> Entry {
        let mut entry = entry;
        change(&mut entry.song);
        entry
    }

    /// What a side with `there` alone has of `here`, told by both.
    fn beside(here: &Entry, there: &Entry) -> There {
        let compared = songs(std::slice::from_ref(here), std::slice::from_ref(there));
        assert_eq!(compared.ours, compared.theirs, "the two sides differ");
        compared.ours[0]
    }

    #[test]
    fn each_side_lacks_what_only_the_other_has() {
        let ours = [entry(1, "One", flac()), entry(2, "Two", flac()), entry(3, "Three", mp3(320))];
        let theirs = [entry(7, "Three", mp3(320)), entry(8, "Four", flac()), entry(9, "One", flac())];
        let compared = songs(&ours, &theirs);
        assert_eq!(compared.ours, [There::Has(2), There::Lacks, There::Has(0)]);
        assert_eq!(compared.theirs, [There::Has(2), There::Lacks, There::Has(0)]);
        assert!(There::Lacks.is_wanted() && !There::Has(0).may_go());
        assert_eq!(songs(&[], &theirs).theirs, [There::Lacks; 3]);
        assert_eq!(songs(&[], &[]), Compared::default());
    }

    #[test]
    fn another_format_of_a_song_is_told_apart_and_is_not_wanted() {
        let apart = There::Apart { at: 0, sure: true };
        let one = |format| entry(1, "One", format);
        let other = |format| entry(2, "One", format);
        assert_eq!(beside(&one(flac()), &other(mp3(320))), apart);
        assert!(!apart.is_wanted() && apart.may_go());
        assert_eq!(apart.same(), Some(0));
        assert_eq!(beside(&one(mp3(128)), &other(mp3(320))), apart);
        let fine = Format { bit_depth: Some(24), sample_rate: Some(96_000), ..flac() };
        assert_eq!(beside(&one(fine), &other(flac())), apart);

        // How well a lossless file is packed, the average of a varying rate
        // and what a file does not say are no difference.
        let packed = Format { bitrate_kbps: Some(500), ..flac() };
        assert_eq!(beside(&one(packed), &other(flac())), There::Has(0));
        assert_eq!(beside(&one(mp3(245)), &other(mp3(256))), There::Has(0));
        assert_eq!(beside(&one(Format::default()), &other(mp3(320))), There::Has(0));
    }

    #[test]
    fn a_song_on_another_album_or_of_another_length_is_not_taken_for_granted() {
        let one = entry(1, "One", flac());
        let hits = |entry: Entry| with(entry, |song| song.album = Some("Greatest Hits".to_owned()));
        let same = There::Apart { at: 0, sure: true };
        let maybe = There::Apart { at: 0, sure: false };
        assert_eq!(beside(&one, &hits(entry(2, "One", flac()))), same);
        // By its ISRC it is the same recording, and yet the album lacks it.
        let isrc = |entry| with(entry, |song| song.isrc = Some("USRC17607839".to_owned()));
        assert_eq!(beside(&isrc(one.clone()), &hits(isrc(entry(2, "One", flac())))), same);

        let longer = |ms: u64| with(entry(2, "One", flac()), |song| song.duration_ms = Some(240_000 + ms));
        assert_eq!(beside(&one, &longer(3_000)), There::Has(0));
        assert_eq!(beside(&one, &longer(8_000)), maybe);
        assert_eq!(beside(&one, &longer(20_000)), There::Lacks);
        assert_eq!(maybe.same(), None);
        let untimed = with(entry(2, "One", flac()), |song| song.duration_ms = None);
        assert_eq!(beside(&one, &untimed), maybe);
        assert_eq!(beside(&one, &entry(2, "One (Live)", flac())), There::Lacks);
    }

    #[test]
    fn of_several_that_match_the_one_in_the_same_form_counts() {
        let theirs = [
            with(entry(1, "One", flac()), |song| song.album = Some("Hits".to_owned())),
            entry(2, "One", mp3(320)),
            entry(3, "One", flac()),
        ];
        assert_eq!(songs(&[entry(9, "One", flac())], &theirs).ours, [There::Has(2)]);
        // Else the surest: the album's own before the one of another.
        let ours = [entry(9, "One", mp3(128))];
        assert_eq!(songs(&ours, &theirs).ours, [There::Apart { at: 1, sure: true }]);
        // One sure to be the song before one that may be another take, which
        // comes first by the album it says.
        let doubtful = with(entry(1, "One", flac()), |song| song.duration_ms = Some(247_000));
        let theirs = [doubtful, theirs[0].clone()];
        assert_eq!(songs(&[entry(9, "One", flac())], &theirs).ours, [There::Apart { at: 1, sure: true }]);
    }

    #[test]
    fn a_file_that_says_nothing_is_known_again_by_its_looks() {
        let nameless = |id: i64, size: u64| {
            let mut entry = with(entry(id, "Recording 3", mp3(192)), |song| {
                song.artist = None;
                song.album = None;
            });
            entry.size = size;
            entry
        };
        assert_eq!(beside(&nameless(1, 5_000), &nameless(2, 5_000)), There::Has(0));
        assert_eq!(beside(&nameless(1, 5_000), &nameless(2, 5_001)), There::Lacks);
        let other = with(nameless(2, 5_000), |song| song.duration_ms = Some(1_000));
        assert_eq!(beside(&nameless(1, 5_000), &other), There::Lacks);
    }

    #[test]
    fn of_copies_the_other_side_lacks_the_best_goes_and_each_album_is_whole() {
        let ours = [
            entry(1, "One", mp3(320)),
            entry(2, "One", flac()),
            entry(3, "One", flac()),
            with(entry(4, "One", mp3(128)), |song| song.album = Some("Hits".to_owned())),
        ];
        let expected = [There::Twice(1), There::Lacks, There::Twice(1), There::Lacks];
        assert_eq!(songs(&ours, &[]).ours, expected);
        assert!(!There::Twice(1).is_wanted() && There::Twice(1).may_go());
        // Once it is there, the rest are other versions of it, or the same.
        let there = songs(&ours, &[ours[1].clone()]).ours;
        let apart = There::Apart { at: 0, sure: true };
        assert_eq!(there, [apart, There::Has(0), There::Has(0), apart]);
    }

    #[test]
    fn after_a_sync_nothing_is_wanted_any_more() {
        let theirs: Vec<Entry> = crate::library::test_library(400).iter().filter_map(|track| Entry::of(track, false)).collect();
        let ours = &theirs[..150];
        let compared = songs(ours, &theirs);
        assert_eq!(compared.ours.iter().filter(|there| there.is_wanted()).count(), 0);
        let came = theirs.iter().zip(&compared.theirs).filter(|(_, there)| there.is_wanted());
        let ours: Vec<Entry> = ours.iter().chain(came.map(|(entry, _)| entry)).cloned().collect();
        assert_eq!(ours.len(), 400);
        let compared = songs(&ours, &theirs);
        for there in compared.ours.iter().chain(&compared.theirs) {
            assert!(!there.is_wanted());
        }
    }

    #[test]
    fn a_song_out_of_reach_is_told_of_and_never_sent() {
        let mut track = crate::library::test_track(5, "/music/One.flac".into(), Some("Songs"));
        let told = Entry::of(&track, false).expect("a song");
        assert_eq!((told.id, told.song.title.as_str(), told.size), (5, "Track 005", 1));
        assert!(told.can_go);
        track.metadata_state = MetadataState::Pending;
        assert_eq!(Entry::of(&track, false), None);
        // One whose tags could not be read has a file all the same.
        track.metadata_state = MetadataState::Failed;
        assert!(Entry::of(&track, false).is_some());
        // A file that is gone is no song; one on an unplugged drive is.
        track.present = false;
        assert_eq!(Entry::of(&track, false), None);
        assert!(!Entry::of(&track, true).unwrap().can_go);

        // What is there under it is not asked for, nor does a copy of it
        // that is within reach stay behind for it.
        let away = |entry: Entry| Entry { can_go: false, ..entry };
        let ours = [away(entry(1, "One", flac())), entry(2, "One", mp3(320))];
        let compared = songs(&ours, &[entry(7, "One", flac())]);
        assert_eq!(compared.theirs, [There::Has(0)]);
        assert_eq!(songs(&ours, &[]).ours[1], There::Lacks);
    }

    #[test]
    fn an_isrc_alone_makes_two_songs_one_only_with_a_second_sign() {
        let isrc = |id: i64, title: &str, ms: u64| {
            with(entry(id, title, flac()), |song| {
                song.isrc = Some("USRC17607839".to_owned());
                song.duration_ms = Some(ms);
            })
        };
        // Written another way and as long, it is the recording it says.
        assert_eq!(beside(&isrc(1, "One", 240_000), &isrc(2, "Eins", 241_000)), There::Has(0));
        assert_eq!(beside(&isrc(1, "One", 240_000), &isrc(2, "Two", 247_000)), There::Lacks);
        // An album that has it on every song says nothing by it, however
        // long they are.
        let titles = ["One", "Two", "Three", "Four"];
        let album: Vec<Entry> = (1..).zip(titles).map(|(id, title)| isrc(id, title, 240_000)).collect();
        assert_eq!(songs(&album, &[]).ours, [There::Lacks; 4]);
        assert_eq!(songs(&album, &album[1..2]).ours, [There::Lacks, There::Has(0), There::Lacks, There::Lacks]);
    }

    #[test]
    fn thousands_of_songs_of_one_name_keep_nobody_busy() {
        let alike = |id: i64| {
            with(entry(id, "Untitled", flac()), |song| {
                song.isrc = Some("USRC17607839".to_owned());
                song.duration_ms = (id % 3 != 0).then_some(200_000 + id.unsigned_abs());
            })
        };
        let many: Vec<Entry> = (0..20_000).map(alike).collect();
        let side = Side::of(&many);
        assert!(side.folded.iter().all(|folded| side.matches(folded).len() <= 3 * MOST_ALIKE));
        assert_eq!(songs(&many, &many[..1]).ours.len(), 20_000);

        // An honest one of them is still found, by its length.
        let named = |id: i64| {
            with(entry(id, "Untitled", flac()), |song| song.duration_ms = Some(60_000 * id.unsigned_abs()))
        };
        let all: Vec<Entry> = (1..300).map(named).collect();
        let compared = songs(&all[200..201], &all);
        assert_eq!(compared.ours, [There::Has(200)]);
        let near: Vec<usize> = nearest(&[(Some(1), 0), (Some(9), 1), (Some(12), 2)], Some(10)).map(|(_, at)| *at).collect();
        assert_eq!(near, [1, 2, 0]);
    }

    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_two_libraries_of_50_000_songs() {
        let all: Vec<Entry> = crate::library::test_library(60_000).iter().filter_map(|track| Entry::of(track, false)).collect();
        let begun = std::time::Instant::now();
        let compared = songs(&all[..50_000], &all[10_000..]);
        println!("compared in {:?}", begun.elapsed());
        assert_eq!(compared.ours.iter().filter(|there| there.is_wanted()).count(), 10_000);
    }
}
