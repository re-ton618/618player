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
//! Songs are told by their place in the list they came in, on either side:
//! an id is another device's word, and two may be the same.

pub(crate) mod opinions;
pub(crate) mod playlists;

use std::cmp::Reverse;
use std::collections::HashMap;

use super::identity::{Folded, IdentityIndex, MatchLevel, TrackIdentity};
use super::track::{MetadataState, Quality, Track};
use super::Opinion;

/// How much of the larger of two bitrates they may be apart to be one
/// format: a stream of a varying rate is told by its average.
const RATES_APART: u32 = 8;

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
    /// Who its album is by, as tagged, and its place there: the disc, then
    /// the number on it.
    pub(crate) album_artist: Option<String>,
    pub(crate) place: (Option<u32>, Option<u32>),
    /// The bytes of its file.
    pub(crate) size: u64,
    pub(crate) opinion: Opinion,
}

impl Entry {
    /// What there is to tell of `track`; none when it has no file to send,
    /// or is yet to be read.
    pub(crate) fn of(track: &Track) -> Option<Self> {
        let is_told =
            track.present && track.size > 0 && track.metadata_state != MetadataState::Pending;
        is_told.then(|| Self {
            id: track.id,
            song: TrackIdentity::of(track),
            format: Format::of(track),
            album_artist: track.album_artist.clone(),
            place: (track.disc_number, track.track_number),
            size: track.size,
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
    Compared {
        ours: us.beside(&them),
        theirs: them.beside(&us),
    }
}

/// One side's songs, each to be looked up by what it is.
struct Side<'a> {
    entries: &'a [Entry],
    folded: Vec<Folded>,
    /// The songs by their places.
    index: IdentityIndex,
    /// And by what their files are to all appearances.
    files: HashMap<(u64, &'a str), usize>,
}

impl<'a> Side<'a> {
    fn of(entries: &'a [Entry]) -> Self {
        let folded: Vec<Folded> = entries.iter().map(|entry| entry.song.folded()).collect();
        let mut index = IdentityIndex::default();
        for (at, folded) in (0..).zip(&folded) {
            index.note(at, folded.clone());
        }
        let files = entries.iter().enumerate().rev().map(|(at, entry)| (file(entry), at)).collect();
        Self {
            entries,
            folded,
            index,
            files,
        }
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
        if let Some(&same) = other.files.get(&file(entry))
            && other.entries[same].song == entry.song
        {
            return There::Has(same);
        }
        let mut apart: Option<(usize, bool)> = None;
        for found in other.index.matches_of(folded) {
            let Ok(place) = usize::try_from(found.track_id) else {
                continue;
            };
            let theirs = &other.folded[place];
            let is_strong = found.level >= MatchLevel::Strong;
            if is_strong
                && !folded.is_of_another_album(theirs)
                && entry.format.is_like(&other.entries[place].format)
            {
                return There::Has(place);
            }
            // The surest come first, but one that only differs by its album
            // is graded as low as one that may be another take.
            let sure = is_strong || folded.is_as_long(theirs);
            if apart.is_none_or(|(_, before)| sure && !before) {
                apart = Some((place, sure));
            }
        }
        apart.map_or(There::Lacks, |(at, sure)| There::Apart { at, sure })
    }

    /// Of several copies of one song that the other side lacks only the
    /// best goes. One on another album is no copy: both albums are to be
    /// whole there.
    fn mark_twice(&self, there: &mut [There]) {
        let mut lacking: Vec<usize> =
            (0..there.len()).filter(|&at| there[at] == There::Lacks).collect();
        lacking.sort_by_key(|&at| Reverse(self.entries[at].format.fineness()));
        for at in lacking {
            let folded = &self.folded[at];
            let is_copy = |place: usize| {
                place != at
                    && there[place] == There::Lacks
                    && !folded.is_of_another_album(&self.folded[place])
            };
            let copies = self.index.matches_of(folded).into_iter();
            let better = copies
                .take_while(|found| found.level >= MatchLevel::Strong)
                .filter_map(|found| usize::try_from(found.track_id).ok())
                .filter(|&place| is_copy(place))
                .find(|&place| self.is_better(place, at));
            if let Some(better) = better {
                there[at] = There::Twice(better);
            }
        }
    }

    /// Whether the copy at `one` goes rather than the one at `other`: the
    /// finer, and of two alike the first.
    fn is_better(&self, one: usize, other: usize) -> bool {
        let rank = |at: usize| (self.entries[at].format.fineness(), Reverse(at));
        rank(one) > rank(other)
    }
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
            size: 1_000 + id.unsigned_abs(),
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
        let theirs: Vec<Entry> = crate::library::test_library(400).iter().filter_map(Entry::of).collect();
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
    fn a_track_without_a_file_or_yet_to_be_read_is_not_told() {
        let mut track = crate::library::test_track(5, "/music/One.flac".into(), Some("Songs"));
        let told = Entry::of(&track).expect("a song");
        assert_eq!((told.id, told.song.title.as_str(), told.size), (5, "Track 005", 1));
        track.metadata_state = MetadataState::Pending;
        assert_eq!(Entry::of(&track), None);
        // One whose tags could not be read has a file all the same.
        track.metadata_state = MetadataState::Failed;
        assert!(Entry::of(&track).is_some());
        track.present = false;
        assert_eq!(Entry::of(&track), None);
    }

    #[test]
    #[ignore = "a measurement, not a check"]
    fn scale_of_two_libraries_of_50_000_songs() {
        let all: Vec<Entry> = crate::library::test_library(60_000).iter().filter_map(Entry::of).collect();
        let begun = std::time::Instant::now();
        let compared = songs(&all[..50_000], &all[10_000..]);
        println!("compared in {:?}", begun.elapsed());
        assert_eq!(compared.ours.iter().filter(|there| there.is_wanted()).count(), 10_000);
    }
}
