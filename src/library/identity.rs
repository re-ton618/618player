//! Whether two files are the same song: what the duplicate finder groups
//! by, and what lets a room's guest play its own copy of the host's track.
//!
//! A track stands for its song as a [`TrackIdentity`]: its identifiers,
//! the tags it is matched by and its duration; no path and no row id, so
//! that one player can tell it to another. It holds the tags as they are
//! written, not folded: two builds that fold differently still agree on
//! what they were told. Two of them are graded once they are folded
//! ([`Folded::compare`]), which is most of the work: whoever compares one
//! song with many folds each once. An [`IdentityIndex`] answers for a
//! whole library, by lookup ([`IdentityIndex::matches`]) or as sets
//! ([`IdentityIndex::grouped`]).
//!
//! # The levels
//!
//! - [`MatchLevel::Exact`]: both carry the same ISRC, or the same
//!   MusicBrainz recording id. Nothing else is asked: another format,
//!   bit depth, album or spelling is still that recording.
//! - [`MatchLevel::Strong`]: the match keys agree, the durations are
//!   within [`DURATION_SUPPORT_MS`] of each other, and the albums agree
//!   or at least one track names none.
//! - [`MatchLevel::Weak`]: the match keys agree and nothing speaks
//!   against it, but something fails to speak for it: a duration is not
//!   known, the durations are further apart than a strong match allows,
//!   the albums differ (an album and a compilation, or a studio and a
//!   concert album whose titles do not say so), or the two carry
//!   different MusicBrainz recording ids.
//! - No match: the keys differ, either has none, or the durations are
//!   more than [`DURATION_REJECT_MS`] apart (an edit, or another take).
//!
//! Different ISRCs speak against nothing: a remaster and a reissue are
//! often given new ones. Different recording ids do, as MusicBrainz keeps
//! the remasters of one recording under one id and its mixes apart.
//!
//! # The match key
//!
//! The key is the primary artist and the title, each folded. A track
//! with no artist (nor an album artist to stand in), or whose title folds
//! to nothing, has no key and is only ever matched by its identifiers.
//!
//! Folded in both: case; Unicode's compatibility forms (full-width
//! letters, ligatures); the accents of Latin and Greek letters, and "ß",
//! "æ", "ø" and their like; the dots of an initialism ("R.E.M." is
//! "rem"); apostrophes; "&", to "and"; all other punctuation and space,
//! to one space. Letters of other scripts are kept as they are, marks
//! included (a Japanese voiced kana and a Cyrillic "й" are letters of
//! their own; only "ё" is read as "е"), and so are symbols and emoji. A
//! name that would fold to nothing ("!!!", "?") is kept as it is written.
//! Nothing is transliterated: "Кино" is not "Kino".
//!
//! Of the artist, only the first credited is kept: what is before the
//! first of `,` `;` `&` `/` `+` `×`, " and ", " x ", " vs " or a
//! "feat." / "ft." / "featuring"; and a leading "The" is dropped. A band
//! with one of those in its name is known by what is before it ("Simon &
//! Garfunkel" as "simon", "AC/DC" as "ac"), on both sides alike.
//!
//! Of the title:
//!
//! - a guest credit is dropped: "(feat. B)", "[ft. B]", and an
//!   unbracketed "feat. B" up to the next bracket or dash. The word is
//!   taken for a credit wherever a name follows it, so "A Feat of
//!   Strength" is known as "a", on both sides alike;
//! - a bracket, or what follows a spaced dash, that names a version (it
//!   has one of [`MARKERS`]) is taken out of the title and kept as a set
//!   of words beside it: "Song (Live)" and "Song - Live" are one key,
//!   and not the key of "Song";
//! - of those words, the ones that say nothing of the recording are
//!   dropped ([`NOISE`]: "remastered", "version", "album", "original",
//!   "mix", "stereo", "bonus track", ...), and beside a "remaster" its
//!   year too. A bracket left with no word is gone: "Song (Remastered
//!   2011)", "Song - 2011 Remaster" and "Song (Album Version)" are
//!   "Song";
//! - any other bracket is part of the title, where it stands: "(I Can't
//!   Get No) Satisfaction", "Song (Part 2)".
//!
//! Not folded, so never the studio version: "(Live)", "(Acoustic)",
//! "(Instrumental)", "(Demo)", "(Mono)", "(Radio Edit)", "(Single
//! Version)", "(Explicit)", "(Remix)" and a named remix, "(Live 1975)"
//! against "(Live 1982)". Nor is "(with B)", which credits a guest as
//! often as it names a version ("with orchestra"), nor a version only
//! words say, without a bracket or a dash ("Song Live"): that may as
//! well be its title. Only the words of [`NOISE`] are ever dropped, so a
//! version this module has no word for stays a song of its own.
//!
//! An album is folded like a title, with what tells its editions apart
//! dropped as well ("(Deluxe Edition)", "(25th Anniversary)", "(Disc
//! 2)", "- EP"), and agrees with another when both fold to the same.

use std::cmp::Reverse;
use std::collections::HashMap;

use icu_normalizer::DecomposingNormalizerBorrowed;

use super::track::{MetadataState, Track, VARIOUS_ARTISTS};

/// Durations no further apart than this speak for a match: the padding of
/// two encoders, and the silence two masterings leave around a song.
pub(crate) const DURATION_SUPPORT_MS: u64 = 3_000;

/// Durations further apart than this are of two recordings, whatever the
/// tags say: an edit, an extended cut, another take.
pub(crate) const DURATION_REJECT_MS: u64 = 10_000;

/// What makes a bracket, or what follows a dash, the name of a version
/// rather than a part of the title. A word that starts with "remaster"
/// does as well.
const MARKERS: &[&str] = &[
    "acapella",
    "acoustic",
    "alternate",
    "alternative",
    "bonus",
    "bootleg",
    "cappella",
    "clean",
    "cover",
    "deluxe",
    "demo",
    "dub",
    "edit",
    "edition",
    "explicit",
    "extended",
    "instrumental",
    "karaoke",
    "live",
    "mashup",
    "mix",
    "mono",
    "remix",
    "remixed",
    "reprise",
    "rework",
    "rmx",
    "session",
    "sessions",
    "stereo",
    "unplugged",
    "version",
];

/// The words of a version's name that say nothing of the recording. A
/// word that starts with "remaster" is one too.
const NOISE: &[&str] = &[
    "album",
    "bonus",
    "deluxe",
    "digital",
    "digitally",
    "edition",
    "mix",
    "original",
    "stereo",
    "the",
    "track",
    "version",
];

/// What names an edition of an album, beside [`MARKERS`]; all of it noise.
const ALBUM_MARKERS: &[&str] = &[
    "anniversary",
    "cd",
    "collectors",
    "disc",
    "disk",
    "ep",
    "expanded",
    "limited",
    "reissue",
    "single",
    "special",
    "super",
];

/// The words a guest credit starts with.
const CREDITS: &[&str] = &["feat", "featuring", "ft"];

/// The words that part the artists of a credit, beside its punctuation.
const ARTIST_JOINTS: &[&str] = &["and", "feat", "featuring", "ft", "vs", "x"];

/// How surely two tracks are the same song, the surest last: a caller
/// takes those `>=` the level it trusts. The module tells what each means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum MatchLevel {
    /// The match keys agree, with no support from duration or album.
    Weak,
    /// The match keys agree, and so do the durations and the albums.
    Strong,
    /// The same ISRC, or the same MusicBrainz recording id.
    Exact,
}

/// A track as a song, without its file: all that is asked whether another
/// track is the same. Plain text and numbers, to be told to another
/// player as they are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TrackIdentity {
    /// The recording's ISRC, as [`isrc`] writes it.
    pub(crate) isrc: Option<String>,
    /// The MusicBrainz recording id, as [`recording_id`] writes it.
    pub(crate) recording_id: Option<String>,
    /// The title, as tagged.
    pub(crate) title: String,
    /// The artist as tagged, every credit of it; the album artist for a
    /// track that names no artist of its own.
    pub(crate) artist: Option<String>,
    /// The album, as tagged.
    pub(crate) album: Option<String>,
    pub(crate) duration_ms: Option<u64>,
}

impl TrackIdentity {
    /// What `track` is, as a song.
    pub(crate) fn of(track: &Track) -> Self {
        Self {
            isrc: track.isrc.clone(),
            recording_id: track.recording_id.clone(),
            title: track.title.clone(),
            artist: credited_artist(track).map(str::to_owned),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
        }
    }

    /// The song ready to be compared, with many others for the work of
    /// folding it once.
    pub(crate) fn folded(&self) -> Folded {
        Folded::new(
            self.isrc.as_deref(),
            self.recording_id.as_deref(),
            self.artist.as_deref(),
            &self.title,
            self.album.as_deref(),
            self.duration_ms,
        )
    }
}

/// How long a track is, as far as it says: a file that tells no length
/// says 0, which is no length.
pub(crate) fn known_ms(duration_ms: Option<u64>) -> Option<u64> {
    duration_ms.filter(|&duration| duration > 0)
}

/// Whether `track` is one to stand in for another player's file of its
/// song at all: its file was there at the last scan, and its tags are
/// read.
pub(crate) fn stands_in(track: &Track) -> bool {
    track.present && track.size > 0 && track.metadata_state == MetadataState::Ready
}

/// A track of the library that matches what was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrackMatch {
    pub(crate) track_id: i64,
    pub(crate) level: MatchLevel,
}

/// Tracks of the library that are one song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MatchGroup {
    /// The surest level at which the whole set still holds together: every
    /// track of it is tied to the others by matches of this level or
    /// surer, though not each to each.
    pub(crate) level: MatchLevel,
    /// The ids of its tracks, two or more, in their order.
    pub(crate) tracks: Vec<i64>,
}

/// The library as sets of tracks that are one song, told twice from one
/// walk of it ([`IdentityIndex::grouped`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grouped {
    /// The sets tied by matches of [`MatchLevel::Strong`] at least.
    pub(crate) strong: Vec<MatchGroup>,
    /// The sets tied by any match: those of `strong`, grown and joined
    /// by the matches of [`MatchLevel::Weak`].
    pub(crate) weak: Vec<MatchGroup>,
}

/// The songs of a library, by what they are matched by: its present
/// tracks by ISRC, by recording id and by match key. Asking it takes as
/// long as the few tracks that share one of the three, not the library.
///
/// Made of the tracks once ([`Self::of`]), and kept true as they change
/// ([`Self::update`], [`Self::remove`]).
#[derive(Debug, Default)]
pub(crate) struct IdentityIndex {
    tracks: HashMap<i64, Folded>,
    by_isrc: HashMap<String, Vec<i64>>,
    by_recording: HashMap<String, Vec<i64>>,
    by_key: HashMap<String, Vec<i64>>,
}

impl IdentityIndex {
    /// The index of `tracks`. Absent tracks are left out: there is no
    /// file of theirs to play or to keep.
    pub(crate) fn of<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> Self {
        let mut index = Self::default();
        for track in tracks {
            index.insert(track);
        }
        index
    }

    /// Takes `track` as it is now: new, read again, gone absent or back.
    pub(crate) fn update(&mut self, track: &Track) {
        self.remove(track.id);
        self.insert(track);
    }

    /// Forgets the track of this id.
    pub(crate) fn remove(&mut self, id: i64) {
        let Some(folded) = self.tracks.remove(&id) else {
            return;
        };
        let forget = |map: &mut HashMap<String, Vec<i64>>, key: &Option<String>| {
            if let Some(key) = key
                && let Some(ids) = map.get_mut(key)
            {
                ids.retain(|&other| other != id);
                if ids.is_empty() {
                    map.remove(key);
                }
            }
        };
        forget(&mut self.by_isrc, &folded.isrc);
        forget(&mut self.by_recording, &folded.recording_id);
        forget(&mut self.by_key, &folded.key);
    }

    /// The library's tracks that are the song of `identity`, the surest
    /// first, and those of one level by id. Asked with the identity of one
    /// of its own tracks, that track is among them.
    pub(crate) fn matches(&self, identity: &TrackIdentity) -> Vec<TrackMatch> {
        let folded = identity.folded();
        let bucket = |map: &HashMap<String, Vec<i64>>, key: &Option<String>| {
            key.as_ref()
                .and_then(|key| map.get(key))
                .map(Vec::as_slice)
                .unwrap_or_default()
                .to_vec()
        };
        let mut candidates = bucket(&self.by_isrc, &folded.isrc);
        candidates.extend(bucket(&self.by_recording, &folded.recording_id));
        candidates.extend(bucket(&self.by_key, &folded.key));
        candidates.sort_unstable();
        candidates.dedup();
        let mut matches: Vec<TrackMatch> = candidates
            .into_iter()
            .filter_map(|track_id| {
                let level = folded.compare(&self.tracks[&track_id])?;
                Some(TrackMatch { track_id, level })
            })
            .collect();
        matches.sort_unstable_by_key(|found| (Reverse(found.level), found.track_id));
        matches
    }

    /// The track of the library, whose `tracks` these are, that a host
    /// queues in place of the file a guest would send for `asked`, the
    /// song it asked for: one that is surely that song
    /// ([`MatchLevel::Strong`] at least) and may stand in for a file
    /// ([`stands_in`]), whose file `there` says is as the library read
    /// it. Of several the surest, then the one known longest.
    ///
    /// Far from as long ([`DURATION_SUPPORT_MS`]), it is another take,
    /// whatever it is called; and where either does not say how long it
    /// is, only what `asked` has of identifiers tells.
    pub(crate) fn held(
        &self,
        asked: &TrackIdentity,
        tracks: &HashMap<i64, Track>,
        there: impl Fn(&Track) -> bool,
    ) -> Option<i64> {
        let length = known_ms(asked.duration_ms);
        let identified = asked.isrc.is_some() || asked.recording_id.is_some();
        let near = |track: &Track| match (known_ms(track.duration_ms), length) {
            (Some(own), Some(asked)) => own.abs_diff(asked) <= DURATION_SUPPORT_MS,
            _ => identified,
        };
        // The surest first, and of those the lowest id: the first that
        // will do is the one.
        self.matches(asked)
            .into_iter()
            .take_while(|found| found.level >= MatchLevel::Strong)
            .filter_map(|found| tracks.get(&found.track_id))
            .find(|track| stands_in(track) && near(track) && there(track))
            .map(|track| track.id)
    }

    /// The library as sets of tracks that are one song, tied by matches
    /// of [`MatchLevel::Strong`] at least and by any match, for one walk
    /// of it: the second are the first with the weak matches joined in.
    /// A track that matches no other is in no set, and the sets are in
    /// the order of their first tracks.
    ///
    /// A set is everything that is tied together, so among the weak a
    /// track with no duration ties every track of its key into one set,
    /// whatever their durations.
    pub(crate) fn grouped(&self) -> Grouped {
        let mut ties = self.ties();
        let strong = ties.groups();
        ties.join_weak();
        Grouped {
            strong,
            weak: ties.groups(),
        }
    }

    /// Ties the library's tracks by their identifiers and by their
    /// keys: the sure matches at once, the weak ones set aside.
    fn ties(&self) -> Ties {
        let mut ids: Vec<i64> = self.tracks.keys().copied().collect();
        ids.sort_unstable();
        let position: HashMap<i64, usize> = ids
            .iter()
            .enumerate()
            .map(|(position, &id)| (id, position))
            .collect();
        let mut sets = Sets::new(ids.len());

        // The surest ties first, so that a set is as sure as its weakest
        // tie that was needed.
        for bucket in self.by_isrc.values().chain(self.by_recording.values()) {
            for pair in bucket.windows(2) {
                sets.join(position[&pair[0]], position[&pair[1]], MatchLevel::Exact);
            }
        }
        let mut weak = Vec::new();
        for bucket in self.by_key.values().filter(|bucket| bucket.len() > 1) {
            // By duration, the unknown first: a track is only compared
            // with those close enough to match.
            let mut members: Vec<(Option<u64>, i64)> = bucket
                .iter()
                .map(|id| (self.tracks[id].duration_ms, *id))
                .collect();
            members.sort_unstable();
            for (index, &(duration, id)) in members.iter().enumerate() {
                for &(other_duration, other) in &members[index + 1..] {
                    if let (Some(duration), Some(other_duration)) = (duration, other_duration)
                        && other_duration - duration > DURATION_REJECT_MS
                    {
                        break;
                    }
                    let pair = (position[&id], position[&other]);
                    match self.tracks[&id].compare(&self.tracks[&other]) {
                        Some(MatchLevel::Weak) => weak.push(pair),
                        Some(level) => sets.join(pair.0, pair.1, level),
                        None => {}
                    }
                }
            }
        }
        Ties { ids, sets, weak }
    }

    fn insert(&mut self, track: &Track) {
        if !track.present {
            return;
        }
        let folded = Folded::of(track);
        if folded.isrc.is_none() && folded.recording_id.is_none() && folded.key.is_none() {
            return;
        }
        let note = |map: &mut HashMap<String, Vec<i64>>, key: &Option<String>| {
            if let Some(key) = key {
                map.entry(key.clone()).or_default().push(track.id);
            }
        };
        note(&mut self.by_isrc, &folded.isrc);
        note(&mut self.by_recording, &folded.recording_id);
        note(&mut self.by_key, &folded.key);
        self.tracks.insert(track.id, folded);
    }
}

/// The library's tracks as their matches tie them: the sure ones joined
/// into sets, the weak ones still to be.
struct Ties {
    /// The ids of the tracks, in their order: a track is its place here.
    ids: Vec<i64>,
    sets: Sets,
    /// The pairs that match at [`MatchLevel::Weak`].
    weak: Vec<(usize, usize)>,
}

impl Ties {
    /// Joins what only matches weakly as well.
    fn join_weak(&mut self) {
        for (left, right) in std::mem::take(&mut self.weak) {
            self.sets.join(left, right, MatchLevel::Weak);
        }
    }

    /// The sets as they are now, in the order of their first tracks; a
    /// track tied to no other is in none.
    fn groups(&mut self) -> Vec<MatchGroup> {
        let mut groups: HashMap<usize, MatchGroup> = HashMap::new();
        for (position, &id) in self.ids.iter().enumerate() {
            let root = self.sets.root(position);
            groups
                .entry(root)
                .or_insert_with(|| MatchGroup {
                    level: self.sets.level[root],
                    tracks: Vec::new(),
                })
                .tracks
                .push(id);
        }
        let mut groups: Vec<MatchGroup> = groups
            .into_values()
            .filter(|group| group.tracks.len() > 1)
            .collect();
        groups.sort_unstable_by_key(|group| group.tracks[0]);
        groups
    }
}

/// Sets of tracks that grow by joining, each as sure as the least sure
/// join that made it.
struct Sets {
    parent: Vec<usize>,
    level: Vec<MatchLevel>,
}

impl Sets {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            level: vec![MatchLevel::Exact; count],
        }
    }

    fn root(&mut self, mut member: usize) -> usize {
        while self.parent[member] != member {
            self.parent[member] = self.parent[self.parent[member]];
            member = self.parent[member];
        }
        member
    }

    /// Makes one set of the sets of `left` and `right`, which a match of
    /// `level` ties; nothing when they are one already.
    fn join(&mut self, left: usize, right: usize, level: MatchLevel) {
        let (left, right) = (self.root(left), self.root(right));
        if left == right {
            return;
        }
        // The lower index stays the root: no order of joining matters.
        let (root, child) = (left.min(right), left.max(right));
        self.parent[child] = root;
        self.level[root] = self.level[root].min(self.level[child]).min(level);
    }
}

/// An identity ready to be compared: its identifiers as they are
/// written, its key and its album folded. Made once of a song
/// ([`TrackIdentity::folded`]) or of a track ([`Self::of`]), it is
/// compared with as many others as there are for no more work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Folded {
    isrc: Option<String>,
    recording_id: Option<String>,
    key: Option<String>,
    album: Option<String>,
    duration_ms: Option<u64>,
}

impl Folded {
    /// What `track` is, as a song, ready to be compared:
    /// [`TrackIdentity::of`] it, folded.
    pub(crate) fn of(track: &Track) -> Self {
        Self::new(
            track.isrc.as_deref(),
            track.recording_id.as_deref(),
            credited_artist(track),
            &track.title,
            track.album.as_deref(),
            track.duration_ms,
        )
    }

    fn new(
        track_isrc: Option<&str>,
        track_recording_id: Option<&str>,
        artist: Option<&str>,
        title: &str,
        album: Option<&str>,
        duration_ms: Option<u64>,
    ) -> Self {
        Self {
            isrc: track_isrc.and_then(isrc),
            recording_id: track_recording_id.and_then(recording_id),
            key: match_key(artist, title),
            album: album.and_then(album_key),
            duration_ms: known_ms(duration_ms),
        }
    }

    /// What the song is matched by, for who looks many up: its
    /// identifiers, no two kinds of which are written alike, its key and
    /// its length.
    pub(super) fn identifiers(&self) -> impl Iterator<Item = &String> {
        self.isrc.iter().chain(&self.recording_id)
    }

    pub(super) fn key(&self) -> Option<&String> {
        self.key.as_ref()
    }

    pub(super) fn length(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Lets go of an identifier for which `is_wrong` holds.
    pub(super) fn drop_identifiers(&mut self, is_wrong: impl Fn(&str) -> bool) {
        self.isrc.take_if(|id| is_wrong(id));
        self.recording_id.take_if(|id| is_wrong(id));
    }

    /// Whether anything but an identifier says that the two are one: some
    /// albums have one ISRC on every song. Either their names do, or the two
    /// are as long as each other.
    pub(super) fn is_backed_by(&self, other: &Self) -> bool {
        let apart = self.duration_ms.zip(other.duration_ms).map(|(left, right)| left.abs_diff(right));
        self.key.is_some() && self.key == other.key
            || apart.is_some_and(|apart| apart <= DURATION_SUPPORT_MS)
    }

    /// Whether the two say that they are of different albums.
    pub(super) fn is_of_another_album(&self, other: &Self) -> bool {
        matches!((&self.album, &other.album), (Some(left), Some(right)) if left != right)
    }

    /// Whether the two may be one recording but for the album they are on:
    /// as long as each other, and no recording ids that say otherwise.
    pub(super) fn is_as_long(&self, other: &Self) -> bool {
        let apart = self.duration_ms.zip(other.duration_ms).map(|(left, right)| left.abs_diff(right));
        let ids = self.recording_id.as_ref().zip(other.recording_id.as_ref());
        apart.is_some_and(|apart| apart <= DURATION_SUPPORT_MS) && ids.is_none_or(|(left, right)| left == right)
    }

    /// How surely this and `other` are the same song; nothing when they
    /// are not, as far as can be told.
    pub(crate) fn compare(&self, other: &Self) -> Option<MatchLevel> {
        let same = |left: &Option<String>, right: &Option<String>| left.is_some() && left == right;
        let differ = |left: &Option<String>, right: &Option<String>| matches!((left, right), (Some(left), Some(right)) if left != right);
        if same(&self.isrc, &other.isrc) || same(&self.recording_id, &other.recording_id) {
            return Some(MatchLevel::Exact);
        }
        if !same(&self.key, &other.key) {
            return None;
        }
        let apart = match (self.duration_ms, other.duration_ms) {
            (Some(left), Some(right)) => Some(left.abs_diff(right)),
            _ => None,
        };
        if apart.is_some_and(|apart| apart > DURATION_REJECT_MS) {
            return None;
        }
        let supported = apart.is_some_and(|apart| apart <= DURATION_SUPPORT_MS)
            && !differ(&self.album, &other.album)
            && !differ(&self.recording_id, &other.recording_id);
        Some(if supported {
            MatchLevel::Strong
        } else {
            MatchLevel::Weak
        })
    }
}

/// The artist a track is matched by, every credit of it: its own, or its
/// album's when it names none and the album is of one artist.
fn credited_artist(track: &Track) -> Option<&str> {
    track.artist.as_deref().or_else(|| {
        track
            .album_artist
            .as_deref()
            .filter(|artist| !artist.eq_ignore_ascii_case(VARIOUS_ARTISTS))
    })
}

/// An ISRC as it is compared: twelve letters and digits, upper case, with
/// no hyphens ("USRC17607839"). The first of a tag that lists several;
/// nothing for a tag that holds none.
pub(super) fn isrc(text: &str) -> Option<String> {
    text.split([',', ';', '/', '\0']).find_map(|code| {
        let code: String = code
            .chars()
            .filter(|letter| !letter.is_whitespace() && *letter != '-')
            .map(|letter| letter.to_ascii_uppercase())
            .collect();
        let bytes = code.as_bytes();
        let valid = bytes.len() == 12
            && bytes[..2].iter().all(u8::is_ascii_uppercase)
            && bytes[2..5].iter().all(u8::is_ascii_alphanumeric)
            && bytes[5..].iter().all(u8::is_ascii_digit);
        valid.then_some(code)
    })
}

/// A MusicBrainz recording id as it is compared: a UUID in lower case.
/// The first of a tag that lists several; nothing for a tag that holds
/// none, or the nil id.
pub(super) fn recording_id(text: &str) -> Option<String> {
    text.split([',', ';', '/', '\0']).find_map(|id| {
        let id = id.trim().to_ascii_lowercase();
        let valid = id.len() == 36
            && id.bytes().enumerate().all(|(index, byte)| match index {
                8 | 13 | 18 | 23 => byte == b'-',
                _ => byte.is_ascii_hexdigit(),
            })
            && id.bytes().any(|byte| !matches!(byte, b'0' | b'-'));
        valid.then_some(id)
    })
}

/// The folded artist and title, on two lines; nothing without both.
fn match_key(artist: Option<&str>, title: &str) -> Option<String> {
    let artist = artist_key(artist?)?;
    let title = title_key(title)?;
    Some(format!("{artist}\n{title}"))
}

/// The first artist of a credit, folded.
pub(super) fn artist_key(artist: &str) -> Option<String> {
    let text = decomposed(artist);
    let first = text
        .split([',', ';', '&', '/', '+', '\0', '×', '、'])
        .find_map(|piece| {
            let folded = fold_text(piece);
            let mut words: Vec<&str> = folded.split(' ').filter(|word| !word.is_empty()).collect();
            // A joint with an artist on either side of it.
            let joint = (1..words.len().saturating_sub(1))
                .find(|&index| ARTIST_JOINTS.contains(&words[index]));
            if let Some(joint) = joint {
                words.truncate(joint);
            }
            if words.len() > 1 && words[0] == "the" {
                words.remove(0);
            }
            (!words.is_empty()).then(|| words.join(" "))
        });
    first.or_else(|| unfolded(&text))
}

/// A title folded: what it is called, and in brackets after it the words
/// of its version, in their order as words.
pub(super) fn title_key(title: &str) -> Option<String> {
    let text = decomposed(title);
    let (name, version) = name_and_version(&text, false);
    if !name.is_empty() {
        return Some(if version.is_empty() {
            name
        } else {
            format!("{name} ({})", version.join(" "))
        });
    }
    // All of it was a version or a credit ("(Demo)"), or punctuation
    // ("?"): it is called what it says.
    let whole = fold_text(&text);
    if whole.is_empty() {
        unfolded(&text)
    } else {
        Some(whole)
    }
}

/// An album folded, its editions alike; nothing for one of no name.
pub(super) fn album_key(album: &str) -> Option<String> {
    let text = decomposed(album);
    let (name, version) = name_and_version(&text, true);
    match (name.is_empty(), version.is_empty()) {
        (true, _) => {
            let whole = fold_text(&text);
            (!whole.is_empty()).then_some(whole)
        }
        (false, true) => Some(name),
        (false, false) => Some(format!("{name} ({})", version.join(" "))),
    }
}

/// What a decomposed title or album is called, folded, and the words
/// that tell its version, sorted and each once.
pub(super) fn name_and_version(text: &str, album: bool) -> (String, Vec<String>) {
    let marks = |word: &str| {
        word.starts_with("remaster")
            || MARKERS.contains(&word)
            || (album && ALBUM_MARKERS.contains(&word))
    };
    let mut name: Vec<String> = Vec::new();
    let mut version: Vec<String> = Vec::new();
    for (part, segment) in segments(text) {
        let folded = fold_text(&segment);
        let mut words: Vec<&str> = folded.split(' ').filter(|word| !word.is_empty()).collect();
        // A credit has a guest after it ("No Mean Feat" has none) and no
        // number before it ("6 Ft. Under"), and a title may start with
        // the word: "Ft. Worth Blues".
        let credit = (0..words.len().saturating_sub(1))
            .find(|&index| CREDITS.contains(&words[index]))
            .filter(|&index| !(part == Part::Name && index == 0 && name.is_empty()))
            .filter(|&index| index == 0 || !is_count(words[index - 1]));
        if let Some(credit) = credit {
            words.truncate(credit);
        }
        if part == Part::Name || !words.iter().any(|word| marks(word)) {
            name.extend(words.into_iter().map(str::to_owned));
            continue;
        }
        // A year or a count says which remaster or which edition, not
        // which recording; elsewhere ("Live 1975") it says which.
        let numbers_are_noise = album || words.iter().any(|word| word.starts_with("remaster"));
        version.extend(
            words
                .into_iter()
                .filter(|word| {
                    !(word.starts_with("remaster")
                        || NOISE.contains(word)
                        || (album && ALBUM_MARKERS.contains(word))
                        || (numbers_are_noise && is_count(word)))
                })
                .map(str::to_owned),
        );
    }
    version.sort_unstable();
    version.dedup();
    (name.join(" "), version)
}

/// "2011", "25th", and the "anniversary" and "bit" they count.
fn is_count(word: &str) -> bool {
    let digits = word.trim_end_matches(|letter: char| !letter.is_ascii_digit());
    let suffix = &word[digits.len()..];
    matches!(word, "anniversary" | "bit")
        || (!digits.is_empty()
            && digits.bytes().all(|byte| byte.is_ascii_digit())
            && matches!(suffix, "" | "st" | "nd" | "rd" | "th"))
}

/// Where a piece of a title stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// In the open, before any dash.
    Name,
    /// In the open, after a dash with space on both sides.
    Dash,
    /// Within brackets.
    Bracket,
}

/// A decomposed title in pieces, in their order: what is in each pair of
/// brackets, and what is outside them before and after each spaced dash.
/// A bracket that is never closed is punctuation like any other.
fn segments(text: &str) -> Vec<(Part, String)> {
    let letters: Vec<char> = text.chars().collect();
    let mut segments = Vec::new();
    let mut push = |part: Part, segment: &mut String| {
        if !segment.trim().is_empty() {
            segments.push((part, std::mem::take(segment)));
        }
        segment.clear();
    };
    let (mut outside, mut current) = (Part::Name, String::new());
    let mut index = 0;
    while index < letters.len() {
        let letter = letters[index];
        if let Some(end) = closing_of(&letters, index) {
            push(outside, &mut current);
            let mut inside: String = letters[index + 1..end].iter().collect();
            push(Part::Bracket, &mut inside);
            index = end + 1;
            continue;
        }
        let spaced = |at: Option<&char>| at.is_some_and(|letter| letter.is_whitespace());
        let is_dash = matches!(letter, '-' | '\u{2010}'..='\u{2015}' | '\u{2212}');
        if is_dash && index > 0 && spaced(letters.get(index - 1)) && spaced(letters.get(index + 1))
        {
            push(outside, &mut current);
            outside = Part::Dash;
        } else {
            current.push(letter);
        }
        index += 1;
    }
    push(outside, &mut current);
    segments
}

/// Where the bracket that opens at `start` closes, when one opens there
/// and is closed.
fn closing_of(letters: &[char], start: usize) -> Option<usize> {
    let open = letters[start];
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '【' => '】',
        '〔' => '〕',
        _ => return None,
    };
    let mut depth = 0_usize;
    for (index, &letter) in letters.iter().enumerate().skip(start) {
        if letter == open {
            depth += 1;
        } else if letter == close {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// Text in Unicode's compatibility decomposition (NFKD), in lower case:
/// an accented letter as the letter and its accent, a full-width letter
/// or a ligature as the plain letters.
pub(super) fn decomposed(text: &str) -> String {
    // An acute accent on its own is an apostrophe badly typed; decomposed
    // it would be a space and an accent.
    let letters = text
        .chars()
        .map(|letter| if letter == '\u{b4}' { '\'' } else { letter });
    DecomposingNormalizerBorrowed::new_nfkd()
        .normalize_iter(letters)
        .flat_map(char::to_lowercase)
        .collect()
}

/// `text` as words with one space between them, folded as titles are: what
/// says the same in other letters says the same here.
pub(super) fn words(text: &str) -> String {
    fold_text(&decomposed(text)).trim().to_owned()
}

/// Decomposed text as it is when folding leaves nothing of it ("!!!",
/// "?"): itself, without its space.
fn unfolded(text: &str) -> Option<String> {
    let text: String = text
        .chars()
        .filter(|letter| !letter.is_whitespace() && !letter.is_control())
        .collect();
    (!text.is_empty()).then_some(text)
}

/// Decomposed text as words with one space between them: the module
/// tells what is folded away.
pub(super) fn fold_text(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    // How many letters the word has so far, to tell an initialism's dot.
    let mut run = 0_usize;
    // The letter before takes its accents off: a Latin or Greek one, or
    // the Cyrillic "е".
    let mut bare = false;
    let mut last = ' ';
    let part = |folded: &mut String| {
        if !folded.is_empty() && !folded.ends_with(' ') {
            folded.push(' ');
        }
    };
    for letter in text.chars() {
        match letter {
            // An accent to take off, or one with no letter to be on.
            '\u{0300}'..='\u{036f}' if bare || run == 0 => {}
            letter if is_unseen(letter) => {}
            // Apostrophes join: "Don't" is "dont".
            letter if is_apostrophe(letter) => {}
            // "R.E.M." is "rem"; "Mr. X" is "mr x".
            '.' if run == 1 && last.is_alphabetic() => run = 0,
            '&' => {
                part(&mut folded);
                folded.push_str("and ");
                (run, bare) = (0, false);
            }
            letter if is_separator(letter) => {
                part(&mut folded);
                (run, bare) = (0, false);
            }
            '\u{0300}'..='\u{036f}' => folded.push(letter),
            letter => {
                match plain_letters(letter) {
                    Some(plain) => folded.push_str(plain),
                    None => folded.push(letter),
                }
                run += 1;
                last = letter;
                bare = takes_accents_off(letter);
            }
        }
    }
    folded.truncate(folded.trim_end().len());
    folded
}

/// What `letter`, decomposed and in lower case, is folded to, when that
/// is not itself: those no decomposition takes apart.
pub(super) fn plain_letters(letter: char) -> Option<&'static str> {
    Some(match letter {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ł' => "l",
        'ħ' => "h",
        'ı' => "i",
        'ς' => "σ",
        _ => return None,
    })
}

/// Whether `letter` is the same letter without the accents after it: a
/// Latin or Greek one, or the Cyrillic "е".
pub(super) fn takes_accents_off(letter: char) -> bool {
    letter == 'е'
        || letter.is_ascii_alphabetic()
        || matches!(
            letter,
            '\u{c0}'..='\u{24f}' | '\u{370}'..='\u{3ff}' | '\u{1e00}'..='\u{1eff}'
        )
}

/// Variation selectors, and what is there without being seen.
pub(super) fn is_unseen(letter: char) -> bool {
    matches!(
        letter,
        '\u{fe00}'..='\u{fe0f}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{ad}'
    )
}

/// An apostrophe, or what is typed for one.
pub(super) fn is_apostrophe(letter: char) -> bool {
    matches!(letter, '\'' | '`' | '\u{2bc}' | '\u{2018}' | '\u{2019}' | '\u{2032}')
}

/// Space and punctuation, of the scripts tags are written in: what parts
/// two words and is no part of either. Everything else is kept, so that
/// letters, marks, symbols and emoji of any script are.
pub(super) fn is_separator(letter: char) -> bool {
    letter.is_whitespace()
        || letter.is_control()
        || letter.is_ascii_punctuation()
        || matches!(
            letter,
            // Latin-1's: "¡", "¦", "§", "«", "¶", "·", "»", "¿", and "×".
            '\u{a1}' | '\u{a6}' | '\u{a7}' | '\u{ab}' | '\u{b6}' | '\u{b7}' | '\u{bb}'
            | '\u{bf}' | '\u{d7}'
            // Arabic's comma, semicolon and question mark; the danda.
            | '\u{60c}' | '\u{61b}' | '\u{61f}' | '\u{964}' | '\u{965}'
            // Dashes, quotes, dots and bullets; the minus sign.
            | '\u{2000}'..='\u{206f}' | '\u{2212}' | '\u{2e00}'..='\u{2e7f}'
            // CJK's stops, quotes and brackets, but not its letters there
            // ("々", "〆", "〇"); the katakana double hyphen and middle dot.
            | '\u{3000}'..='\u{3004}' | '\u{3008}'..='\u{3020}' | '\u{3030}'
            | '\u{303d}'..='\u{303f}' | '\u{30a0}' | '\u{30fb}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::track::Metadata;
    use crate::library::track::tests::track_at;

    fn song(artist: &str, title: &str) -> TrackIdentity {
        TrackIdentity {
            title: title.to_owned(),
            artist: Some(artist.to_owned()),
            ..TrackIdentity::default()
        }
    }

    fn timed(artist: &str, title: &str, album: Option<&str>, seconds: u64) -> TrackIdentity {
        TrackIdentity {
            album: album.map(str::to_owned),
            duration_ms: Some(seconds * 1_000),
            ..song(artist, title)
        }
    }

    fn key(artist: &str, title: &str) -> String {
        song(artist, title)
            .folded()
            .key
            .unwrap_or_else(|| panic!("{artist} / {title} has a key"))
    }

    fn track(id: i64, change: impl FnOnce(&mut Metadata)) -> Track {
        let mut metadata = Metadata {
            title: "Song".into(),
            artist: Some("Artist".into()),
            duration_ms: Some(200_000),
            ..Metadata::default()
        };
        change(&mut metadata);
        track_at(id, &format!("{id}.flac"), metadata)
    }

    fn ids(matches: &[TrackMatch]) -> Vec<(i64, MatchLevel)> {
        matches
            .iter()
            .map(|found| (found.track_id, found.level))
            .collect()
    }

    use MatchLevel::{Exact, Strong, Weak};

    #[test]
    fn titles_that_name_one_song_fold_to_one_key() {
        // Each row is one song, however it is written.
        let same: &[&[&str]] = &[
            // Case, space and punctuation.
            &[
                "Bohemian Rhapsody",
                "BOHEMIAN RHAPSODY",
                "  bohemian   rhapsody ",
                "Bohemian Rhapsody!",
                "Bohemian-Rhapsody",
                "Bohemian_Rhapsody",
            ],
            // Apostrophes of every kind, and none.
            &[
                "Don't Stop Me Now",
                "Don’t Stop Me Now",
                "Dont Stop Me Now",
                "Don`t Stop Me Now",
                "Don´t Stop Me Now",
            ],
            // Accents, composed (NFC) and decomposed (NFD), and without.
            &["Déjà Vu", "De\u{301}ja\u{300} Vu", "Deja Vu", "DÉJÀ VU"],
            &["Für Elise", "Fur Elise"],
            &["Señorita", "Senorita"],
            &["Οδός", "ΟΔΟΣ", "οδος"],
            &["Smørrebrød", "Smorrebrod"],
            &["Straße", "Strasse", "STRASSE"],
            &["Encyclopædia", "Encyclopaedia"],
            &["Tiếng Việt", "Tieng Viet"],
            // Compatibility forms: full-width letters, a ligature.
            &[
                "Ｆｉｎａｌ　Ｆａｎｔａｓｙ",
                "Final Fantasy",
                "ﬁnal fantasy",
            ],
            // An ampersand is the word.
            &["Rock & Roll", "Rock and Roll", "Rock&Roll"],
            // Initialisms.
            &["T.N.T.", "TNT", "T.N.T"],
            &["S.O.S", "SOS", "S.O.S."],
            &["Mr. Brightside", "Mr Brightside"],
            &["Symphony No. 5", "Symphony No.5", "Symphony No 5"],
            // Guest credits, wherever they are written.
            &[
                "Umbrella",
                "Umbrella (feat. Jay-Z)",
                "Umbrella (Feat. JAY Z)",
                "Umbrella [ft. Jay-Z]",
                "Umbrella (featuring Jay-Z)",
                "Umbrella feat. Jay-Z",
                "Umbrella ft Jay-Z",
                "Umbrella Featuring Jay-Z",
                "Umbrella - feat. Jay-Z",
            ],
            // Remasters, and the other names of the version it is anyway.
            &[
                "Heroes",
                "Heroes (Remastered)",
                "Heroes (Remastered 2011)",
                "Heroes (2011 Remaster)",
                "Heroes - 2011 Remaster",
                "Heroes - Remastered 2011",
                "Heroes – Remastered",
                "Heroes [2011 Remastered Version]",
                "Heroes (2011 Digital Remaster)",
                "Heroes (Digitally Remastered)",
                "Heroes (24-Bit Remaster)",
                "Heroes (40th Anniversary Remaster)",
                "Heroes (Album Version)",
                "Heroes (Original Version)",
                "Heroes (Original Mix)",
                "Heroes (Stereo)",
                "Heroes (Bonus Track)",
                "Heroes （Remastered 2011）",
                "Heroes (Remasterizado 2011)",
                "Heroes (feat. Eno) [2017 Remaster]",
                "Heroes feat. Eno - 2017 Remaster",
            ],
            // A version is the same in brackets, after a dash, and
            // whatever else its name says of the remaster.
            &[
                "Hotel California (Live)",
                "Hotel California - Live",
                "Hotel California [Live]",
                "Hotel California (Live Version)",
                "Hotel California (Live) [Remastered]",
                "Hotel California (Live - 2013 Remaster)",
                "Hotel California - Live - 2013 Remaster",
                "Hotel California (feat. Guest) (Live)",
                "Hotel California (Live) feat. Guest",
            ],
            &[
                "Layla (Acoustic)",
                "Layla - Acoustic Version",
                "Layla [Acoustic]",
            ],
            &[
                "Blue Monday (Hardfloor Remix)",
                "Blue Monday - Hardfloor Remix",
                "Blue Monday [Hardfloor Remix] (2016 Remaster)",
            ],
            // A bracket that names no version is part of the title.
            &[
                "(I Can't Get No) Satisfaction",
                "I Can't Get No Satisfaction",
                "[I Can't Get No] Satisfaction",
            ],
            // A dash that names no version too.
            &["Intro - The Beginning", "Intro: The Beginning"],
            // Other scripts, in their compatibility forms.
            &["残酷な天使のテーゼ", "残酷な天使のテーゼ (Remastered)"],
            &["ｶﾞｰﾈｯﾄ", "ガーネット"],
            &["Кино", "КИНО", "кино"],
            &["Всё идёт по плану", "Все идет по плану"],
            &["사랑해", "사랑해 (feat. 아이유)"],
        ];
        for row in same {
            for title in &row[1..] {
                assert_eq!(key("Artist", title), key("Artist", row[0]), "{title}");
            }
        }
    }

    #[test]
    fn titles_that_name_other_recordings_keep_keys_of_their_own() {
        // No two of a row are one recording.
        let apart: &[&[&str]] = &[
            &[
                "Hotel California",
                "Hotel California (Live)",
                "Hotel California (Acoustic)",
                "Hotel California (Instrumental)",
                "Hotel California (Remix)",
                "Hotel California (Demo)",
                "Hotel California (Mono)",
                "Hotel California (Radio Edit)",
                "Hotel California (Single Version)",
                "Hotel California (Extended Mix)",
                "Hotel California (Karaoke Version)",
                "Hotel California (Explicit)",
                "Hotel California (Clean)",
                "Hotel California (A Cappella)",
                "Hotel California (Unplugged)",
                "Hotel California (Reprise)",
                "Hotel California (Take 2)",
                "Hotel California (Skrillex Remix)",
                "Hotel California (Tiësto Remix)",
                "Hotel California (Live at the Forum)",
                "Hotel California (Live 1976)",
                "Hotel California (Live 1994)",
                "Hotel California (Live Acoustic)",
                "Hotel California (2013 Mix)",
                "Hotel California (Taylor's Version)",
                "Hotel California (Ao Vivo)",
                "Hotel California (Part 2)",
                "Hotel California (with Orchestra)",
                "Hotel California (Alternative Version)",
                "Hotel California II",
                "Hotel California Live",
            ],
            // After a dash as well.
            &[
                "Creep",
                "Creep - Live",
                "Creep - Acoustic",
                "Creep - Instrumental",
                "Creep - Radio Edit",
                "Creep - Demo",
                "Creep - Mono",
                "Creep - Jacques Lu Cont Remix",
            ],
            // A remaster of a version is that version, not the studio one.
            &[
                "Creep (Remastered)",
                "Creep (Live) [Remastered]",
                "Creep (Mono; 2009 Remaster)",
            ],
            // Words fold, songs do not.
            &["Help", "Helps", "Help Me", "Yelp"],
            &["Song 2", "Song", "Song 3"],
            &["1979", "1980"],
            // Other scripts stay themselves: a voiced kana is a letter.
            &["かき", "がき", "かぎ", "柿"],
            &["Кино", "Вино", "Kino"],
            &["мой", "мои"],
            &["사랑", "사람"],
            &["?", "!", "...", "♥", "🔥"],
            &["C♯ Minor", "C Minor", "C♭ Minor"],
        ];
        for row in apart {
            for (index, left) in row.iter().enumerate() {
                for right in &row[index + 1..] {
                    assert_ne!(
                        key("Artist", left),
                        key("Artist", right),
                        "{left} / {right}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_credit_is_reduced_to_its_first_artist() {
        let same: &[&[&str]] = &[
            &[
                "Rihanna",
                "RIHANNA",
                "Rihanna, Jay-Z",
                "Rihanna & Jay-Z",
                "Rihanna; Jay-Z",
                "Rihanna/Jay-Z",
                "Rihanna / Jay-Z",
                "Rihanna + Jay-Z",
                "Rihanna feat. Jay-Z",
                "Rihanna ft. Jay-Z",
                "Rihanna Ft Jay-Z",
                "Rihanna featuring Jay-Z",
                "Rihanna (feat. Jay-Z)",
                "Rihanna x Jay-Z",
                "Rihanna × Jay-Z",
                "Rihanna vs. Jay-Z",
                "Rihanna and Jay-Z",
                "Rihanna\0Jay-Z",
                "Rihanna, Jay-Z & Kanye West feat. Others",
            ],
            &["The Beatles", "Beatles", "the beatles", "BEATLES, THE"],
            &["Beyoncé", "Beyonce", "BEYONCÉ", "Beyonce\u{301}"],
            &["Sigur Rós", "Sigur Ros"],
            &["Motörhead", "Motorhead"],
            &[
                "Simon & Garfunkel",
                "Simon and Garfunkel",
                "Simon And Garfunkel",
            ],
            &[
                "Florence + the Machine",
                "Florence and the Machine",
                "Florence & The Machine",
            ],
            &["R.E.M.", "REM", "R.E.M"],
            &["AC/DC", "ac/dc"],
            &["Guns N' Roses", "Guns N’ Roses", "Guns N Roses"],
            &[
                "坂本龍一",
                "坂本龍一, 大貫妙子",
                "坂本龍一、大貫妙子",
                "坂本龍一 feat. 大貫妙子",
            ],
            &["Кино", "КИНО"],
            &["!!!", " !!! "],
        ];
        for row in same {
            for artist in &row[1..] {
                assert_eq!(key(artist, "Song"), key(row[0], "Song"), "{artist}");
            }
        }

        let apart: &[&str] = &[
            "Rihanna",
            "Jay-Z",
            "The The",
            "Beatles",
            "Beat",
            "Kino",
            "Кино",
            "坂本龍一",
            "!!!",
            "???",
            "Lil Nas X",
            "X",
            "And One",
            "Them",
        ];
        for (index, left) in apart.iter().enumerate() {
            for right in &apart[index + 1..] {
                assert_ne!(key(left, "Song"), key(right, "Song"), "{left} / {right}");
            }
        }
        // A joint is only one between two artists.
        assert_eq!(key("Lil Nas X", "Song"), "lil nas x\nsong");
        assert_eq!(key("And One", "Song"), "and one\nsong");
        assert_eq!(key("The The", "Song"), "the\nsong");
        assert_eq!(key("+44", "Song"), "44\nsong");
    }

    #[test]
    fn a_key_is_readable_and_never_empty() {
        assert_eq!(
            key("The Eagles", "Hotel California"),
            "eagles\nhotel california"
        );
        assert_eq!(
            key(
                "Eagles",
                "Hotel California (Live at the Forum) [2013 Remaster]"
            ),
            "eagles\nhotel california (at forum live)"
        );
        // A title that is all version, credit or punctuation is called
        // what it says rather than nothing.
        assert_eq!(key("Artist", "(Live)"), "artist\nlive");
        assert_eq!(key("Artist", "Remastered"), "artist\nremastered");
        assert_eq!(key("Artist", "(feat. Guest)"), "artist\nfeat guest");
        assert_eq!(key("Artist", "Ft. Worth Blues"), "artist\nft worth blues");
        assert_eq!(key("Artist", "Featuring You"), "artist\nfeaturing you");
        assert_eq!(key("Artist", "No Mean Feat"), "artist\nno mean feat");
        assert_eq!(key("Artist", "6 Ft. Under"), "artist\n6 ft under");
        assert_eq!(key("Artist", "Song (Take 2)"), "artist\nsong take 2");
        assert_eq!(key("Artist", "÷"), "artist\n÷");
        assert_eq!(key("Artist", "×"), "artist\n×");
        assert_eq!(key("Artist", "?"), "artist\n?");
        assert_eq!(key("Artist", "(...)"), "artist\n(...)");
        // An open bracket that never closes is punctuation.
        assert_eq!(key("Artist", "Song (Live"), "artist\nsong live");
        assert_eq!(key("Artist", "Sunn O)))"), "artist\nsunn o");

        // Without a title or an artist there is no key, and so no match.
        for (artist, title) in [
            (Some("Artist"), ""),
            (Some("Artist"), "  \t "),
            (Some(""), "Song"),
        ] {
            let identity = TrackIdentity {
                title: title.to_owned(),
                artist: artist.map(str::to_owned),
                duration_ms: Some(1_000),
                ..TrackIdentity::default()
            };
            let folded = identity.folded();
            assert_eq!(folded.key, None, "{artist:?} / {title:?}");
            assert_eq!(folded.compare(&folded), None);
        }
        let untagged = TrackIdentity {
            title: "Song".into(),
            duration_ms: Some(1_000),
            ..TrackIdentity::default()
        };
        let untagged = untagged.folded();
        assert_eq!(untagged.key, None);
        assert_eq!(untagged.compare(&untagged), None);
    }

    #[test]
    fn identifiers_are_read_however_they_are_written() {
        for written in [
            "USRC17607839",
            "usrc17607839",
            "US-RC1-76-07839",
            " US RC1 76 07839 ",
            "USRC17607839; GBAYE0601498",
            "n/a, USRC17607839",
        ] {
            assert_eq!(isrc(written).as_deref(), Some("USRC17607839"), "{written}");
        }
        for written in [
            "",
            "0",
            "n/a",
            "USRC1760783",
            "USRC176078390",
            "12RC17607839",
            "USRC1760783X",
        ] {
            assert_eq!(isrc(written), None, "{written}");
        }

        let id = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";
        for written in [
            id.to_owned(),
            id.to_uppercase(),
            format!("  {id}\n"),
            format!("{id}/c0ffee00-d987-4042-ae91-78d6a3267d69"),
        ] {
            assert_eq!(recording_id(&written).as_deref(), Some(id), "{written}");
        }
        for written in [
            "",
            "b1a9c0e9d9874042ae9178d6a3267d69",
            "b1a9c0e9-d987-4042-ae91-78d6a3267d6",
            "g1a9c0e9-d987-4042-ae91-78d6a3267d69",
            "00000000-0000-0000-0000-000000000000",
        ] {
            assert_eq!(recording_id(written), None, "{written}");
        }
    }

    #[test]
    fn an_identifier_in_common_is_an_exact_match_whatever_else_differs() {
        let recording = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";
        let flac = TrackIdentity {
            isrc: Some("USRC17607839".into()),
            recording_id: Some(recording.into()),
            ..timed("Eagles", "Hotel California", Some("Hotel California"), 391)
        };
        // Another spelling, album and length, and the ISRC as a tagger
        // wrote it.
        let by_isrc = TrackIdentity {
            isrc: Some("us-rc1-76-07839".into()),
            ..timed(
                "The Eagles",
                "Hotel California - Remaster",
                Some("Hits"),
                360,
            )
        };
        assert_eq!(flac.folded().compare(&by_isrc.folded()), Some(Exact));
        assert_eq!(by_isrc.folded().compare(&flac.folded()), Some(Exact));
        let by_recording = TrackIdentity {
            isrc: Some("GBAYE0601498".into()),
            recording_id: Some(recording.to_uppercase()),
            ..song("Someone", "Else")
        };
        assert_eq!(flac.folded().compare(&by_recording.folded()), Some(Exact));

        // An identifier one side lacks says nothing; one that is no
        // identifier matches nothing.
        let junk = |isrc: &str| TrackIdentity {
            isrc: Some(isrc.into()),
            ..TrackIdentity::default()
        };
        assert_eq!(junk("0").folded().compare(&junk("0").folded()), None);
        assert_eq!(flac.folded().compare(&junk("GBAYE0601498").folded()), None);
    }

    #[test]
    fn a_key_match_is_graded_by_duration_and_album() {
        let base = timed("Eagles", "Hotel California", Some("Hotel California"), 391);
        let other = |album: Option<&str>, milliseconds: Option<u64>| TrackIdentity {
            album: album.map(str::to_owned),
            duration_ms: milliseconds,
            ..song("The Eagles", "Hotel California (2013 Remaster)")
        };
        let same_album = Some("Hotel California");
        for (album, duration, level) in [
            // Within the tolerance, on the album or an edition of it, or
            // with one side naming none.
            (same_album, Some(391_000), Some(Strong)),
            (
                same_album,
                Some(391_000 + DURATION_SUPPORT_MS),
                Some(Strong),
            ),
            (
                same_album,
                Some(391_000 - DURATION_SUPPORT_MS),
                Some(Strong),
            ),
            (
                Some("Hotel California (Remastered)"),
                Some(390_500),
                Some(Strong),
            ),
            (
                Some("Hotel California (40th Anniversary Expanded Edition)"),
                Some(392_000),
                Some(Strong),
            ),
            (
                Some("HOTEL CALIFORNIA [Disc 1]"),
                Some(391_000),
                Some(Strong),
            ),
            (None, Some(392_500), Some(Strong)),
            // No support: a duration a little off or not known, or
            // another album.
            (
                same_album,
                Some(391_000 + DURATION_SUPPORT_MS + 1),
                Some(Weak),
            ),
            (same_album, Some(391_000 + DURATION_REJECT_MS), Some(Weak)),
            (same_album, None, Some(Weak)),
            (same_album, Some(0), Some(Weak)),
            (Some("The Very Best Of"), Some(391_000), Some(Weak)),
            (Some("Hell Freezes Over"), None, Some(Weak)),
            (Some("Hotel California (Live)"), Some(391_000), Some(Weak)),
            // Clearly another length: not the same recording.
            (same_album, Some(391_000 + DURATION_REJECT_MS + 1), None),
            (same_album, Some(391_000 - DURATION_REJECT_MS - 1), None),
            (None, Some(200_000), None),
        ] {
            let (base, other) = (base.folded(), other(album, duration).folded());
            assert_eq!(base.compare(&other), level, "{album:?} {duration:?}");
            assert_eq!(other.compare(&base), level, "{album:?} {duration:?}");
        }

        // Neither names an album: nothing speaks against it.
        let loose = |seconds| timed("Eagles", "Hotel California", None, seconds);
        assert_eq!(loose(391).folded().compare(&loose(392).folded()), Some(Strong));
        // Another version is no match at any length.
        let live = timed(
            "Eagles",
            "Hotel California (Live)",
            Some("Hotel California"),
            391,
        );
        assert_eq!(base.folded().compare(&live.folded()), None);
        // Nor is another artist's song of that title.
        let cover = timed(
            "Gipsy Kings",
            "Hotel California",
            Some("Hotel California"),
            391,
        );
        assert_eq!(base.folded().compare(&cover.folded()), None);
    }

    #[test]
    fn other_recording_ids_weaken_a_match_and_other_isrcs_do_not() {
        let tagged = |isrc: Option<&str>, recording: Option<&str>| {
            TrackIdentity {
                isrc: isrc.map(str::to_owned),
                recording_id: recording.map(str::to_owned),
                ..timed("Artist", "Song", Some("Album"), 200)
            }
            .folded()
        };
        let (mono, stereo) = (
            "b1a9c0e9-d987-4042-ae91-78d6a3267d69",
            "c0ffee00-d987-4042-ae91-78d6a3267d69",
        );
        // A reissue with an ISRC of its own is still the song.
        assert_eq!(
            tagged(Some("USRC17607839"), None).compare(&tagged(Some("GBAYE0601498"), None)),
            Some(Strong)
        );
        // Two recordings MusicBrainz tells apart are not surely one.
        assert_eq!(
            tagged(None, Some(mono)).compare(&tagged(None, Some(stereo))),
            Some(Weak)
        );
        assert_eq!(
            tagged(None, Some(mono)).compare(&tagged(None, None)),
            Some(Strong)
        );
        // The ISRC they share settles it.
        assert_eq!(
            tagged(Some("USRC17607839"), Some(mono))
                .compare(&tagged(Some("USRC17607839"), Some(stereo))),
            Some(Exact)
        );
    }

    #[test]
    fn an_identity_is_made_of_a_track_and_carries_nothing_of_its_file() {
        let tagged = track(7, |tags| {
            tags.album = Some("Album".into());
            tags.isrc = Some("USRC17607839".into());
            tags.recording_id = Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69".into());
        });
        assert_eq!(
            TrackIdentity::of(&tagged),
            TrackIdentity {
                isrc: Some("USRC17607839".into()),
                recording_id: Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69".into()),
                title: "Song".into(),
                artist: Some("Artist".into()),
                album: Some("Album".into()),
                duration_ms: Some(200_000),
            }
        );

        // The album's artist stands in for a track that names none,
        // unless the album is of many.
        let by_album_artist = |artist: &str| {
            TrackIdentity::of(&track(1, |tags| {
                tags.artist = None;
                tags.album_artist = Some(artist.into());
            }))
        };
        assert_eq!(by_album_artist("Artist").artist.as_deref(), Some("Artist"));
        assert_eq!(by_album_artist("Various Artists").artist, None);
        assert_eq!(by_album_artist("Various Artists").folded().key, None);
    }

    #[test]
    fn the_index_finds_a_song_by_identifier_and_by_key_surest_first() {
        let recording = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";
        let mut tracks = vec![
            // The song as a 24-bit FLAC and as an MP3, by ISRC.
            track(1, |tags| {
                tags.isrc = Some("USRC17607839".into());
                tags.bit_depth = Some(24);
            }),
            track(2, |tags| {
                tags.title = "Song (2011 Remaster)".into();
                tags.isrc = Some("USRC17607839".into());
                tags.bitrate_kbps = Some(320);
                tags.duration_ms = Some(230_000);
            }),
            // By recording id, under another spelling.
            track(3, |tags| {
                tags.title = "Zong".into();
                tags.recording_id = Some(recording.into());
            }),
            // By key: on the album, on a compilation, of unknown length.
            track(4, |tags| tags.album = Some("Album".into())),
            track(5, |tags| {
                tags.album = Some("Greatest Hits".into());
                tags.duration_ms = Some(201_000);
            }),
            track(6, |tags| tags.duration_ms = None),
            // Not the song: a live take, an edit, another artist's, and
            // one that is absent.
            track(7, |tags| tags.title = "Song (Live)".into()),
            track(8, |tags| tags.duration_ms = Some(150_000)),
            track(9, |tags| tags.artist = Some("Other".into())),
            track(10, |_| {}),
        ];
        tracks[9].present = false;
        let index = IdentityIndex::of(&tracks);

        let asked = TrackIdentity {
            isrc: Some("US-RC1-76-07839".into()),
            recording_id: Some(recording.to_uppercase()),
            ..timed("ARTIST", "Song", Some("Album"), 200)
        };
        assert_eq!(
            ids(&index.matches(&asked)),
            [
                (1, Exact),
                (2, Exact),
                (3, Exact),
                (4, Strong),
                (5, Weak),
                (6, Weak)
            ]
        );
        // Asked without identifiers, the tagged copies are found by key:
        // the remaster is another length, and so is not.
        let plain = timed("Artist", "Song", None, 200);
        assert_eq!(
            ids(&index.matches(&plain)),
            [(1, Strong), (4, Strong), (5, Strong), (6, Weak)]
        );
        // What the room asks: the copies it can trust.
        let trusted: Vec<i64> = index
            .matches(&plain)
            .into_iter()
            .filter(|found| found.level >= Strong)
            .map(|found| found.track_id)
            .collect();
        assert_eq!(trusted, [1, 4, 5]);

        // A song the library has not, and one that names nothing.
        assert!(
            index
                .matches(&timed("Artist", "Unheard", None, 200))
                .is_empty()
        );
        assert!(index.matches(&TrackIdentity::default()).is_empty());
        let nameless = TrackIdentity {
            duration_ms: Some(200_000),
            ..TrackIdentity::default()
        };
        assert!(index.matches(&nameless).is_empty());

        // Asked with one of its own tracks, that track is among them;
        // one that is absent is not.
        let own = |id: usize| ids(&index.matches(&TrackIdentity::of(&tracks[id - 1])));
        assert_eq!(own(4), [(1, Strong), (4, Strong), (5, Weak), (6, Weak)]);
        assert_eq!(own(7), [(7, Strong)]);
        assert_eq!(own(10), [(1, Strong), (4, Strong), (5, Strong), (6, Weak)]);
    }

    #[test]
    fn a_host_holds_what_is_asked_for_when_a_sure_copy_of_it_is_there_as_read() {
        let by_id = |tracks: &[Track]| -> HashMap<i64, Track> {
            tracks.iter().map(|track| (track.id, track.clone())).collect()
        };
        let held = |tracks: &[Track], asked: &TrackIdentity| {
            IdentityIndex::of(tracks).held(asked, &by_id(tracks), |_| true)
        };
        let own = track(2, |tags| {
            tags.album = Some("Album".into());
            tags.duration_ms = Some(202_000);
        });
        let asked = timed("Artist", "Song", Some("Album"), 200);
        let unsaid = TrackIdentity {
            duration_ms: None,
            ..asked.clone()
        };
        let coded = |identity: &TrackIdentity| TrackIdentity {
            isrc: Some("USRC17607839".into()),
            ..identity.clone()
        };

        // The same song about as long is enough: its file is what the
        // room hears.
        assert_eq!(held(std::slice::from_ref(&own), &asked), Some(2));
        // Not another take of it, far from as long, though it is the
        // same recording by its identifier.
        let far = timed("Artist", "Song", Some("Album"), 206);
        assert_eq!(held(std::slice::from_ref(&own), &far), None);
        let mut same = own.clone();
        same.isrc = Some("USRC17607839".into());
        assert_eq!(held(std::slice::from_ref(&same), &coded(&far)), None);
        // Nor by its names alone when either does not say how long it
        // is, be it with a 0: only by a recording's identifier.
        let zero = TrackIdentity {
            duration_ms: Some(0),
            ..asked.clone()
        };
        for asked in [&unsaid, &zero] {
            assert_eq!(held(std::slice::from_ref(&own), asked), None);
            assert_eq!(held(std::slice::from_ref(&same), &coded(asked)), Some(2));
        }
        let mut unmeasured = same.clone();
        unmeasured.duration_ms = Some(0);
        assert_eq!(held(std::slice::from_ref(&unmeasured), &asked), None);
        assert_eq!(held(std::slice::from_ref(&unmeasured), &coded(&asked)), Some(2));
        // An identifier the library's track does not share tells nothing.
        assert_eq!(held(std::slice::from_ref(&own), &coded(&unsaid)), None);

        // A compilation's copy is weak, one not read yet is not relied
        // on, and one with no file is none.
        let mut compiled = own.clone();
        compiled.album = Some("Greatest Hits".into());
        assert_eq!(held(&[compiled], &asked), None);
        for state in [MetadataState::Pending, MetadataState::Fallback, MetadataState::Failed] {
            let mut unread = own.clone();
            unread.metadata_state = state;
            assert_eq!(held(&[unread], &asked), None, "{state:?}");
        }
        let mut empty = own.clone();
        empty.size = 0;
        assert_eq!(held(&[empty], &asked), None);
        let mut absent = own.clone();
        absent.present = false;
        assert_eq!(held(&[absent], &asked), None);

        // Of several the surest, then the one known longest, among those
        // whose files are there as the library read them.
        let mut later = own.clone();
        later.id = 5;
        let mut surest = same.clone();
        surest.id = 9;
        let tracks = [later, own.clone(), surest];
        let index = IdentityIndex::of(&tracks);
        let there = |gone: &'static [i64]| move |track: &Track| !gone.contains(&track.id);
        let of = |asked: &TrackIdentity, gone| index.held(asked, &by_id(&tracks), there(gone));
        assert_eq!(of(&asked, &[]), Some(2));
        assert_eq!(of(&coded(&asked), &[]), Some(9));
        assert_eq!(of(&coded(&asked), &[9]), Some(2));
        assert_eq!(of(&asked, &[2]), Some(5));
        assert_eq!(of(&asked, &[2, 5, 9]), None);
    }

    #[test]
    fn the_index_follows_the_library_as_it_changes() {
        let tracks = [track(1, |_| {}), track(2, |_| {})];
        let mut index = IdentityIndex::of(&tracks);
        // The first track's song, as the index has it: itself, and its
        // copies.
        let first = TrackIdentity::of(&tracks[0]);
        let copies = |index: &IdentityIndex| ids(&index.matches(&first));
        assert_eq!(copies(&index), [(1, Strong), (2, Strong)]);

        // Read again as another song, with an ISRC.
        let retagged = track(2, |tags| {
            tags.title = "Other".into();
            tags.isrc = Some("USRC17607839".into());
        });
        index.update(&retagged);
        assert_eq!(copies(&index), [(1, Strong)]);
        let asked = TrackIdentity {
            isrc: Some("USRC17607839".into()),
            ..TrackIdentity::default()
        };
        assert_eq!(ids(&index.matches(&asked)), [(2, Exact)]);

        // New, then gone absent, then back, then forgotten.
        let mut added = track(3, |_| {});
        index.update(&added);
        assert_eq!(copies(&index), [(1, Strong), (3, Strong)]);
        added.present = false;
        index.update(&added);
        assert_eq!(copies(&index), [(1, Strong)]);
        added.present = true;
        index.update(&added);
        assert_eq!(copies(&index), [(1, Strong), (3, Strong)]);
        index.remove(3);
        index.remove(3);
        assert_eq!(copies(&index), [(1, Strong)]);
        index.remove(2);
        assert!(index.matches(&asked).is_empty());
        assert!(index.by_isrc.is_empty() && index.by_key.len() == 1);
    }

    #[test]
    fn the_library_is_grouped_into_songs_by_sure_matches_and_by_any() {
        let titled = |id: i64, title: &str, seconds: Option<u64>, album: Option<&str>| {
            track(id, |tags| {
                tags.title = title.into();
                tags.duration_ms = seconds.map(|seconds| seconds * 1_000);
                tags.album = album.map(str::to_owned);
            })
        };
        let with_isrc = |id: i64, title: &str, isrc: &str| {
            track(id, |tags| {
                tags.title = title.into();
                tags.isrc = Some(isrc.into());
            })
        };
        let mut tracks = vec![
            // One recording in two formats, by ISRC alone.
            with_isrc(1, "Alpha", "USRC17607839"),
            with_isrc(2, "Alpha (Mislabelled)", "USRC17607839"),
            // A song three times: two that agree, one on a compilation.
            titled(3, "Beta", Some(200), Some("Album")),
            titled(4, "Beta (Remastered)", Some(201), Some("Album (Deluxe)")),
            titled(5, "Beta", Some(200), Some("Hits")),
            // Its live take, twice, is a song of its own.
            titled(6, "Beta (Live)", Some(200), None),
            titled(7, "Beta - Live", Some(202), None),
            // Lengths that chain: each within reach of the next only.
            titled(8, "Gamma", Some(100), None),
            titled(9, "Gamma", Some(108), None),
            titled(10, "Gamma", Some(116), None),
            // Too far apart to be one.
            titled(11, "Delta", Some(100), None),
            titled(12, "Delta", Some(300), None),
            // Alone, and absent.
            titled(13, "Epsilon", Some(100), None),
            titled(14, "Epsilon", Some(100), None),
            // Tied by an ISRC to one and by its key to another.
            with_isrc(15, "Zeta", "GBAYE0601498"),
            with_isrc(16, "Zeta Zeta", "GBAYE0601498"),
            titled(17, "Zeta Zeta", Some(200), None),
        ];
        tracks[13].present = false;
        let index = IdentityIndex::of(&tracks);
        let grouped = index.grouped();
        let told = |groups: &[MatchGroup]| -> Vec<(MatchLevel, Vec<i64>)> {
            groups
                .iter()
                .map(|group| (group.level, group.tracks.clone()))
                .collect()
        };

        assert_eq!(
            told(&grouped.strong),
            [
                (Exact, vec![1, 2]),
                (Strong, vec![3, 4]),
                (Strong, vec![6, 7]),
                (Strong, vec![15, 16, 17]),
            ]
        );
        assert_eq!(
            told(&grouped.weak),
            [
                (Exact, vec![1, 2]),
                (Weak, vec![3, 4, 5]),
                (Strong, vec![6, 7]),
                (Weak, vec![8, 9, 10]),
                (Strong, vec![15, 16, 17]),
            ]
        );
        // What a lookup finds for a track of a group is in the group,
        // and nothing else is.
        for group in &grouped.weak {
            for track in tracks.iter().filter(|track| group.tracks.contains(&track.id)) {
                assert!(
                    index
                        .matches(&TrackIdentity::of(track))
                        .iter()
                        .all(|found| group.tracks.contains(&found.track_id)),
                    "{}",
                    track.id
                );
            }
        }
        let nothing = IdentityIndex::default().grouped();
        assert!(nothing.strong.is_empty() && nothing.weak.is_empty());
    }

    #[test]
    fn a_library_of_no_duplicates_has_no_groups() {
        let tracks = crate::library::test_library(2_000);
        let index = IdentityIndex::of(&tracks);
        assert!(index.grouped().weak.is_empty());
        for track in tracks.iter().step_by(97) {
            let found = index.matches(&TrackIdentity::of(track));
            assert_eq!(ids(&found), [(track.id, Strong)]);
        }
    }
}
