//! The library's duplicates: the songs it has more than one file of, as
//! [`super::identity`] tells them, each with its copies from the best
//! down; and what is checked before one of them is removed. The grouping,
//! the order of the copies and the checks are plain functions of what
//! they are given: the library's thread (`super::service`) gives them the
//! database's tracks and the disk.
//!
//! The copy that is suggested to be kept is the first of
//! [`best_first`]:
//!
//! 1. a lossless file before a lossy one, then the deeper samples
//!    ([`Track::quality`]), then the higher sample rate, then the higher
//!    bitrate;
//! 2. between files that hold their sound alike, the one played more: it
//!    is the one the user goes to;
//! 3. then the larger file, which more often has the cover and the fuller
//!    tags;
//! 4. then the one the library has known longest (the lower id), so that
//!    the order is the same whenever it is worked out.
//!
//! Matches that are only possible ([`MatchLevel::Weak`]) are told apart
//! from the sure ones and never mixed with them: [`Found::possible`].
//!
//! A file the library has under two paths (a folder that is also there
//! through a link, a hard link) is one copy, whatever tracks it has: it
//! is told once ([`find`]), and never removed for the sake of itself
//! ([`checked`], [`Removal::stale`]), as that would remove the song.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::identity::{IdentityIndex, MatchLevel};
use super::track::{MetadataState, Track};

/// One song the library has more than one file of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    /// How sure it is that its copies are one song: the least sure match
    /// that holds them together.
    pub(crate) level: MatchLevel,
    /// Its copies, the best first ([`best_first`]): two at least.
    pub(crate) tracks: Vec<i64>,
}

impl Group {
    /// The copy that is suggested to be kept.
    pub(crate) fn suggested(&self) -> i64 {
        self.tracks[0]
    }

    /// The lowest id among its copies: what names it among the groups of
    /// its kind, as no track is in two of them.
    pub(crate) fn first(&self) -> i64 {
        self.tracks.iter().copied().min().unwrap_or_default()
    }
}

/// The duplicates of a library, as they were when it was asked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Found {
    /// The songs whose copies are the same recording or very likely the
    /// same: the surest first, then by title.
    pub(crate) sure: Vec<Group>,
    /// The songs whose copies are only possibly the same. A copy of a
    /// sure group may be in one of these as well, with what is less
    /// surely the same song.
    pub(crate) possible: Vec<Group>,
    /// How many groups the user said are not duplicates, and are left out.
    pub(crate) dismissed: usize,
    /// How many of the library's files have tags that are still to be
    /// read: until they are, what is found may be incomplete.
    pub(crate) unread: usize,
    /// How many files the library has.
    pub(crate) files: usize,
}

/// The sets of tracks the user said are not duplicates of each other.
///
/// A set is named by the ids of its tracks, which a track keeps through
/// every rescan, move and change of its tags. A group is dismissed while
/// all of its copies are in one set: when a copy goes it stays dismissed,
/// and when the library finds another copy of the song it comes back, as
/// that one was never judged.
#[derive(Debug, Clone, Default)]
pub(crate) struct Dismissed {
    /// Of each track, the sets it is in.
    sets_of: HashMap<i64, Vec<i64>>,
}

impl Dismissed {
    /// The sets told as `(set, track)`, in any order.
    pub(crate) fn of(rows: impl IntoIterator<Item = (i64, i64)>) -> Self {
        let mut sets_of: HashMap<i64, Vec<i64>> = HashMap::new();
        for (set, track) in rows {
            sets_of.entry(track).or_default().push(set);
        }
        Self { sets_of }
    }

    /// Whether all of `tracks` are in one set.
    pub(crate) fn covers(&self, tracks: &[i64]) -> bool {
        let Some((first, rest)) = tracks.split_first() else {
            return false;
        };
        let sets = |track: &i64| self.sets_of.get(track).map(Vec::as_slice).unwrap_or_default();
        sets(first)
            .iter()
            .any(|set| rest.iter().all(|track| sets(track).contains(set)))
    }
}

/// `ids` from the best copy to keep down, as the module tells. An id
/// `tracks` does not have is left out.
pub(crate) fn best_first(ids: &[i64], tracks: &HashMap<i64, Track>) -> Vec<i64> {
    let mut copies: Vec<&Track> = ids.iter().filter_map(|id| tracks.get(id)).collect();
    copies.sort_by_key(|track| {
        (
            Reverse(track.quality()),
            Reverse(track.sample_rate),
            Reverse(track.bitrate_kbps),
            Reverse(track.play_count),
            Reverse(track.size),
            track.id,
        )
    });
    copies.into_iter().map(|track| track.id).collect()
}

/// `ids`, which are in their order, with each file told once: of the
/// tracks that are one file under several paths, the first. A track that
/// does not say which file it is is a file of its own.
fn files(ids: &[i64], tracks: &HashMap<i64, Track>) -> Vec<i64> {
    let mut told: HashSet<&str> = HashSet::new();
    let identity = |id: &i64| tracks.get(id)?.file_identity.as_deref();
    ids.iter()
        .copied()
        .filter(|id| identity(id).is_none_or(|identity| told.insert(identity)))
        .collect()
}

/// The duplicates among `tracks`, which `index` is the index of, without
/// the groups that are `dismissed`. A song whose tracks are all one file
/// has no duplicate.
pub(crate) fn find(
    index: &IdentityIndex,
    tracks: &HashMap<i64, Track>,
    dismissed: &Dismissed,
) -> Found {
    let mut found = Found::default();
    for track in tracks.values().filter(|track| track.present) {
        found.files += 1;
        found.unread += usize::from(track.metadata_state == MetadataState::Pending);
    }
    let mut ordered = |groups: Vec<super::identity::MatchGroup>, possible: bool| {
        let mut kept: Vec<Group> = Vec::new();
        for group in groups {
            // The possible ones are the sets a weak match was needed for.
            if possible != (group.level == MatchLevel::Weak) {
                continue;
            }
            let files = files(&group.tracks, tracks);
            if files.len() < 2 {
                continue;
            }
            if dismissed.covers(&files) {
                found.dismissed += 1;
                continue;
            }
            let copies = best_first(&files, tracks);
            if copies.len() > 1 {
                kept.push(Group {
                    level: group.level,
                    tracks: copies,
                });
            }
        }
        kept.sort_by_cached_key(|group| {
            let title = tracks
                .get(&group.suggested())
                .map(|track| track.title_key().to_owned())
                .unwrap_or_default();
            (Reverse(group.level), title, group.first())
        });
        kept
    };
    let sure = ordered(index.groups(MatchLevel::Strong), false);
    let possible = ordered(index.groups(MatchLevel::Weak), true);
    found.sure = sure;
    found.possible = possible;
    found
}

/// A copy as the user saw it when it was chosen: its file as the scan
/// that told of it found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Seen {
    pub(crate) id: i64,
    pub(crate) size: u64,
    pub(crate) modified_ns: i64,
}

impl Seen {
    pub(crate) fn of(track: &Track) -> Self {
        Self {
            id: track.id,
            size: track.size,
            modified_ns: track.modified_ns,
        }
    }
}

/// Copies of one song that are to go, and the copy that stays and takes
/// what was theirs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Merge {
    pub(crate) keep: Seen,
    pub(crate) remove: Vec<Seen>,
}

/// Why a copy was not removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Its file is not there any more.
    Gone,
    /// Its file is not the one that was scanned: it changed since.
    Changed,
    /// The file of the copy that was to be kept is not there any more:
    /// removing this one could remove the last.
    KeptGone,
    /// The file of the copy that was to be kept changed since it was
    /// scanned: it may not be what it was chosen for.
    KeptChanged,
    /// It is the copy that is kept, of this song or of another.
    Kept,
    /// It is the very file of the copy that was to be kept, found under
    /// another path (through a link, or a folder that is there twice):
    /// removing it would remove the only copy.
    SameFile,
}

impl Refusal {
    /// What the user is told of it.
    pub(crate) fn said(self) -> &'static str {
        match self {
            Self::Gone => "its file is no longer there",
            Self::Changed => "its file changed since it was scanned",
            Self::KeptGone => "the copy to keep is no longer there",
            Self::KeptChanged => "the copy to keep changed since it was scanned",
            Self::Kept => "it is the copy that is kept",
            Self::SameFile => "it is the same file as the copy to keep",
        }
    }
}

/// The copies that are left as they are, each with why.
pub(crate) type Refused = Vec<(i64, Refusal)>;

/// What may be done of `merges`, checked against the library's `tracks`
/// and the disk, which `on_disk` reads (the size of the file at a path
/// and when it was written, as a scan tells them; none when there is no
/// file): each copy to remove with the copy that takes what was its, and
/// each that is refused with why.
///
/// A copy goes only when its file and the file of the copy that stays
/// are both there, and both as they were scanned and as the user saw
/// them. No copy that stays is removed, whatever is asked: of the copies
/// named in a merge one always stays. Nor is a copy whose file is the
/// file of the copy that stays, under another path.
pub(crate) fn checked(
    merges: &[Merge],
    tracks: &HashMap<i64, Track>,
    on_disk: impl Fn(&Path) -> Option<(u64, i64)>,
) -> (Vec<(i64, i64)>, Refused) {
    // What is wrong with the file of `seen`: gone, or changed.
    let wrong = |seen: &Seen| -> Option<Refusal> {
        let Some(track) = tracks.get(&seen.id).filter(|track| track.present) else {
            return Some(Refusal::Gone);
        };
        if !track.matches_fingerprint(seen.size, seen.modified_ns) {
            return Some(Refusal::Changed);
        }
        match on_disk(&track.path) {
            None => Some(Refusal::Gone),
            Some((size, modified_ns)) if !track.matches_fingerprint(size, modified_ns) => {
                Some(Refusal::Changed)
            }
            Some(_) => None,
        }
    };
    // Which file a track is, as its scan told.
    let file = |seen: &Seen| tracks.get(&seen.id)?.file_identity.as_deref();
    let kept: HashSet<i64> = merges.iter().map(|merge| merge.keep.id).collect();
    let mut removed: HashSet<i64> = HashSet::new();
    let (mut allowed, mut refused) = (Vec::new(), Vec::new());
    for merge in merges {
        let keep = wrong(&merge.keep).map(|wrong| match wrong {
            Refusal::Changed => Refusal::KeptChanged,
            _ => Refusal::KeptGone,
        });
        for seen in &merge.remove {
            if kept.contains(&seen.id) {
                refused.push((seen.id, Refusal::Kept));
            } else if let Some(why) = keep.or_else(|| wrong(seen)) {
                refused.push((seen.id, why));
            } else if file(seen).is_some_and(|seen| Some(seen) == file(&merge.keep)) {
                refused.push((seen.id, Refusal::SameFile));
            } else if removed.insert(seen.id) {
                allowed.push((seen.id, merge.keep.id));
            }
        }
    }
    (allowed, refused)
}

/// A copy that may go: what was its is the kept copy's by now, and its
/// file is still to be removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Removal {
    pub(crate) track: i64,
    /// The copy that stays, which took its playlists and its listens.
    pub(crate) into: i64,
    /// Its file, and the file of the copy that stays, each with what the
    /// scan found it as.
    pub(crate) file: (PathBuf, u64, i64),
    pub(crate) kept_file: (PathBuf, u64, i64),
}

impl Removal {
    /// Why its file is not to be removed after all, read from the disk
    /// right before it would be: either file went or changed meanwhile,
    /// or the two are one file, whatever the library took them for.
    pub(crate) fn stale(&self) -> Option<Refusal> {
        let wrong = |(path, size, modified_ns): &(PathBuf, u64, i64)| {
            match super::scanner::fingerprint(path) {
                None => Some(Refusal::Gone),
                Some(found) if found != (*size, *modified_ns) => Some(Refusal::Changed),
                Some(_) => None,
            }
        };
        match wrong(&self.kept_file) {
            Some(Refusal::Changed) => Some(Refusal::KeptChanged),
            Some(_) => Some(Refusal::KeptGone),
            None => wrong(&self.file).or_else(|| {
                same_file(&self.file.0, &self.kept_file.0).then_some(Refusal::SameFile)
            }),
        }
    }
}

/// Whether the two paths are one file on the disk, as it is now: one
/// path once the links on the way are followed, or one file under two
/// names, where the platform tells files apart.
fn same_file(left: &Path, right: &Path) -> bool {
    fn same<T: PartialEq>(left: Option<T>, right: Option<T>) -> bool {
        left.is_some() && left == right
    }
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let identity = |path: &Path| {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        super::scanner::file_identity(path, &metadata)
    };
    same(real(left), real(right)) || same(identity(left), identity(right))
}

/// What came of merging duplicates ([`Merge`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Merged {
    /// The copies whose files may be removed now.
    pub(crate) removals: Vec<Removal>,
    /// The copies that are left as they are, each with why.
    pub(crate) refused: Vec<(i64, Refusal)>,
    /// How many plays each track whose plays changed has now: those of a
    /// copy that goes are the copy's that stays.
    pub(crate) plays: Vec<(i64, u32)>,
    /// Why nothing was merged, when the database did not take it.
    pub(crate) failed: Option<String>,
}

/// The playlist `order` with every track that is merged (`into` tells
/// into which) replaced by the copy that stays, where it was; where the
/// playlist has that copy already it stays where it is, once.
pub(crate) fn merged_playlist(order: &[i64], into: &HashMap<i64, i64>) -> Vec<i64> {
    let held: HashSet<i64> = order.iter().copied().collect();
    let mut placed: HashSet<i64> = HashSet::new();
    let mut merged = Vec::with_capacity(order.len());
    for &track in order {
        let track = match into.get(&track) {
            // The copy that stays has a place of its own.
            Some(keep) if held.contains(keep) => continue,
            Some(&keep) => keep,
            None => track,
        };
        if placed.insert(track) {
            merged.push(track);
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::track::tests::track_at;
    use crate::library::track::Metadata;

    /// A copy of "Song" by "Artist", four minutes long, at
    /// "/music/{id}.{extension}".
    fn copy(id: i64, extension: &str, change: impl FnOnce(&mut Metadata)) -> Track {
        let mut metadata = Metadata {
            title: "Song".into(),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            duration_ms: Some(240_000),
            ..Metadata::default()
        };
        change(&mut metadata);
        track_at(id, &format!("{id}.{extension}"), metadata)
    }

    fn flac(id: i64, bits: u8, hertz: u32) -> Track {
        copy(id, "flac", |metadata| {
            metadata.codec = Some("FLAC".into());
            metadata.bit_depth = Some(bits);
            metadata.sample_rate = Some(hertz);
            metadata.bitrate_kbps = Some(900);
        })
    }

    fn mp3(id: i64, kbps: u32) -> Track {
        copy(id, "mp3", |metadata| {
            metadata.codec = Some("MP3".into());
            metadata.sample_rate = Some(44_100);
            metadata.bitrate_kbps = Some(kbps);
        })
    }

    fn library(tracks: Vec<Track>) -> HashMap<i64, Track> {
        tracks.into_iter().map(|track| (track.id, track)).collect()
    }

    fn found(tracks: &HashMap<i64, Track>, dismissed: &Dismissed) -> Found {
        find(&IdentityIndex::of(tracks.values()), tracks, dismissed)
    }

    fn copies(groups: &[Group]) -> Vec<Vec<i64>> {
        groups.iter().map(|group| group.tracks.clone()).collect()
    }

    #[test]
    fn the_copy_to_keep_is_lossless_then_deeper_then_faster_then_of_more_bits() {
        let tracks = library(vec![
            mp3(1, 128),
            mp3(2, 320),
            flac(3, 16, 44_100),
            flac(4, 24, 48_000),
            flac(5, 24, 96_000),
            // No stream told: the least known is the last.
            copy(6, "ogg", |_| {}),
        ]);
        assert_eq!(
            best_first(&[1, 2, 3, 4, 5, 6], &tracks),
            [5, 4, 3, 2, 1, 6]
        );
        // A lossy file of more bits a second than a lossless one is lossy.
        let mut tracks = library(vec![flac(1, 16, 44_100), mp3(2, 320)]);
        tracks.get_mut(&1).unwrap().bitrate_kbps = Some(300);
        assert_eq!(best_first(&[2, 1], &tracks), [1, 2]);
        // Two lossless files alike but for the bits a second.
        let mut tracks = library(vec![flac(1, 16, 44_100), flac(2, 16, 44_100)]);
        tracks.get_mut(&2).unwrap().bitrate_kbps = Some(1_000);
        assert_eq!(best_first(&[1, 2], &tracks), [2, 1]);
    }

    #[test]
    fn copies_that_sound_alike_are_told_apart_by_plays_then_size_then_age() {
        let mut tracks = library(vec![mp3(1, 320), mp3(2, 320), mp3(3, 320), mp3(4, 320)]);
        assert_eq!(best_first(&[4, 3, 2, 1], &tracks), [1, 2, 3, 4]);
        tracks.get_mut(&3).unwrap().size = 9;
        assert_eq!(best_first(&[4, 3, 2, 1], &tracks), [3, 1, 2, 4]);
        tracks.get_mut(&4).unwrap().play_count = 2;
        assert_eq!(best_first(&[4, 3, 2, 1], &tracks), [4, 3, 1, 2]);
        // What sounds better is kept however much the other was played.
        tracks.insert(5, flac(5, 16, 44_100));
        assert_eq!(best_first(&[4, 5], &tracks), [5, 4]);
        // A track the library does not have is not a copy.
        assert_eq!(best_first(&[4, 99], &tracks), [4]);
    }

    #[test]
    fn sure_groups_come_first_and_possible_ones_apart() {
        let tracks = library(vec![
            // "Song": two files of one recording, told by its ISRC.
            copy(1, "mp3", |metadata| metadata.isrc = Some("USRC17607839".into())),
            copy(2, "flac", |metadata| {
                metadata.isrc = Some("USRC17607839".into());
                metadata.bit_depth = Some(16);
            }),
            // "Another": the same tags and length.
            copy(3, "mp3", |metadata| metadata.title = "Another".into()),
            copy(4, "mp3", |metadata| metadata.title = "Another".into()),
            // "Third": on an album and on a compilation.
            copy(5, "mp3", |metadata| metadata.title = "Third".into()),
            copy(6, "mp3", |metadata| {
                metadata.title = "Third".into();
                metadata.album = Some("Hits".into());
            }),
            // Nothing else is like it.
            copy(7, "mp3", |metadata| metadata.title = "Alone".into()),
        ]);
        let found = found(&tracks, &Dismissed::default());
        assert_eq!(
            found
                .sure
                .iter()
                .map(|group| (group.level, group.tracks.clone()))
                .collect::<Vec<_>>(),
            [
                (MatchLevel::Exact, vec![2, 1]),
                (MatchLevel::Strong, vec![3, 4])
            ]
        );
        assert_eq!(found.sure[0].suggested(), 2);
        assert_eq!(found.sure[0].first(), 1);
        assert_eq!(copies(&found.possible), [[5, 6]]);
        assert!(found.possible.iter().all(|group| group.level == MatchLevel::Weak));
        assert_eq!((found.files, found.unread, found.dismissed), (7, 0, 0));
    }

    #[test]
    fn groups_of_a_level_are_by_title_and_unread_files_are_counted() {
        let titled = |id: i64, title: &str| copy(id, "mp3", |metadata| metadata.title = title.into());
        let mut tracks = library(vec![
            titled(1, "Zebra"),
            titled(2, "Zebra"),
            titled(3, "apple"),
            titled(4, "Apple"),
            titled(5, "Mango"),
            titled(6, "Mango"),
        ]);
        tracks.get_mut(&5).unwrap().metadata_state = MetadataState::Pending;
        tracks.get_mut(&6).unwrap().present = false;
        let found = found(&tracks, &Dismissed::default());
        // The absent copy of "Mango" is no file to keep or to remove.
        assert_eq!(copies(&found.sure), [[3, 4], [1, 2]]);
        assert_eq!((found.files, found.unread), (5, 1));
    }

    #[test]
    fn a_dismissed_group_stays_away_until_another_copy_is_found() {
        let mut tracks = library(vec![mp3(1, 320), mp3(2, 320), mp3(3, 128)]);
        let dismissed = Dismissed::of([(7, 1), (7, 2), (7, 3), (8, 1)]);
        assert!(dismissed.covers(&[2, 1]));
        assert!(!dismissed.covers(&[1, 4]));
        assert!(!dismissed.covers(&[]));
        let none = found(&tracks, &dismissed);
        assert_eq!((none.sure.len(), none.dismissed), (0, 1));

        // A copy goes: the two that are left were judged.
        tracks.get_mut(&3).unwrap().present = false;
        assert_eq!(found(&tracks, &dismissed).sure.len(), 0);

        // Another comes: it was not.
        tracks.insert(4, mp3(4, 256));
        let back = found(&tracks, &dismissed);
        assert_eq!(copies(&back.sure), [[1, 2, 4]]);
        assert_eq!(back.dismissed, 0);
        // Two sets that hold the group between them do not dismiss it.
        assert!(!Dismissed::of([(1, 1), (1, 2), (2, 2), (2, 4)]).covers(&[1, 2, 4]));
    }

    /// The disk as the scan of `tracks` found it, but for `differing`.
    fn disk<'a>(
        tracks: &'a HashMap<i64, Track>,
        differing: &'a [(i64, Option<(u64, i64)>)],
    ) -> impl Fn(&Path) -> Option<(u64, i64)> + 'a {
        move |path: &Path| {
            let track = tracks.values().find(|track| track.path == path)?;
            match differing.iter().find(|(id, _)| *id == track.id) {
                Some((_, file)) => *file,
                None => Some((track.size, track.modified_ns)),
            }
        }
    }

    fn merge(tracks: &HashMap<i64, Track>, keep: i64, remove: &[i64]) -> Merge {
        Merge {
            keep: Seen::of(&tracks[&keep]),
            remove: remove.iter().map(|id| Seen::of(&tracks[id])).collect(),
        }
    }

    #[test]
    fn a_copy_goes_only_while_it_and_the_copy_that_stays_are_as_scanned() {
        let tracks = library(vec![mp3(1, 320), mp3(2, 320), mp3(3, 128)]);
        let asked = [merge(&tracks, 1, &[2, 3])];
        assert_eq!(
            checked(&asked, &tracks, disk(&tracks, &[])),
            (vec![(2, 1), (3, 1)], vec![])
        );

        // A copy that was deleted, and one that was written since.
        assert_eq!(
            checked(&asked, &tracks, disk(&tracks, &[(2, None), (3, Some((1, 2)))])),
            (vec![], vec![(2, Refusal::Gone), (3, Refusal::Changed)])
        );
        // The copy that stays is gone or changed: nothing goes.
        assert_eq!(
            checked(&asked, &tracks, disk(&tracks, &[(1, None)])),
            (vec![], vec![(2, Refusal::KeptGone), (3, Refusal::KeptGone)])
        );
        assert_eq!(
            checked(&asked, &tracks, disk(&tracks, &[(1, Some((5, 1)))])),
            (vec![], vec![(2, Refusal::KeptChanged), (3, Refusal::KeptChanged)])
        );

        // The library scanned the file again since the user saw it.
        let mut rescanned = tracks.clone();
        rescanned.get_mut(&2).unwrap().size = 77;
        assert_eq!(
            checked(&asked, &rescanned, disk(&rescanned, &[])),
            (vec![(3, 1)], vec![(2, Refusal::Changed)])
        );
        // A track the library has no file of, or does not have.
        let mut absent = tracks.clone();
        absent.get_mut(&3).unwrap().present = false;
        absent.remove(&2);
        assert_eq!(
            checked(&asked, &absent, disk(&absent, &[])),
            (vec![], vec![(2, Refusal::Gone), (3, Refusal::Gone)])
        );
    }

    #[test]
    fn no_merge_removes_every_copy_whatever_is_asked() {
        let tracks = library(vec![mp3(1, 320), mp3(2, 320), mp3(3, 128)]);
        // The copy that stays, named among those that go.
        assert_eq!(
            checked(&[merge(&tracks, 1, &[1, 2])], &tracks, disk(&tracks, &[])),
            (vec![(2, 1)], vec![(1, Refusal::Kept)])
        );
        assert_eq!(
            checked(&[merge(&tracks, 1, &[1])], &tracks, disk(&tracks, &[])),
            (vec![], vec![(1, Refusal::Kept)])
        );
        // Kept for one group and removed for another: it stays, and so
        // one copy of each is left.
        let asked = [merge(&tracks, 1, &[2]), merge(&tracks, 3, &[1])];
        assert_eq!(
            checked(&asked, &tracks, disk(&tracks, &[])),
            (vec![(2, 1)], vec![(1, Refusal::Kept)])
        );
        // Asked to go twice, it goes once.
        let asked = [merge(&tracks, 1, &[2, 2]), merge(&tracks, 3, &[2])];
        assert_eq!(checked(&asked, &tracks, disk(&tracks, &[])), (vec![(2, 1)], vec![]));
    }

    /// `tracks` with those of `ids` being one file, found under as many
    /// paths.
    fn one_file(tracks: &mut HashMap<i64, Track>, ids: &[i64]) {
        for id in ids {
            tracks.get_mut(id).unwrap().file_identity = Some(format!("device:{}", ids[0]));
        }
    }

    #[test]
    fn a_file_found_under_two_paths_is_one_copy_and_no_duplicate_of_itself() {
        let mut tracks = library(vec![mp3(1, 320), mp3(2, 320), mp3(3, 128)]);
        one_file(&mut tracks, &[1, 2]);
        one_file(&mut tracks, &[3]);
        // The file that is there twice is told once, beside its true copy.
        let told = found(&tracks, &Dismissed::default());
        assert_eq!(copies(&told.sure), [[1, 3]]);
        assert!(told.possible.is_empty());
        // What the user said of the group as it was shown still holds.
        let dismissed = Dismissed::of([(7, 1), (7, 3)]);
        assert_eq!(found(&tracks, &dismissed).dismissed, 1);

        // Alone, it is a song the library has one file of.
        tracks.remove(&3);
        let told = found(&tracks, &Dismissed::default());
        assert!(told.sure.is_empty() && told.possible.is_empty());
        assert_eq!((told.files, told.dismissed), (2, 0));
        // Files that do not say which they are are each their own.
        for track in tracks.values_mut() {
            track.file_identity = None;
        }
        assert_eq!(copies(&found(&tracks, &Dismissed::default()).sure), [[1, 2]]);
    }

    #[test]
    fn the_file_of_the_copy_that_stays_is_not_removed_under_another_path() {
        let mut tracks = library(vec![mp3(1, 320), mp3(2, 320), mp3(3, 128)]);
        one_file(&mut tracks, &[1, 2]);
        one_file(&mut tracks, &[3]);
        // Both paths are there and as they were scanned: nothing but
        // their being one file speaks against it.
        assert_eq!(
            checked(&[merge(&tracks, 1, &[2, 3])], &tracks, disk(&tracks, &[])),
            (vec![(3, 1)], vec![(2, Refusal::SameFile)])
        );
        assert_eq!(
            checked(&[merge(&tracks, 2, &[1])], &tracks, disk(&tracks, &[])),
            (vec![], vec![(1, Refusal::SameFile)])
        );
        // A copy that does not say which file it is goes as ever.
        tracks.get_mut(&2).unwrap().file_identity = None;
        assert_eq!(
            checked(&[merge(&tracks, 1, &[2])], &tracks, disk(&tracks, &[])),
            (vec![(2, 1)], vec![])
        );
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_hard_link_to_the_copy_that_stays_is_not_removed_whatever_the_library_knew() {
        let folder = tempfile::tempdir().unwrap();
        let [kept, link, copy] = ["kept.flac", "link.flac", "copy.flac"].map(|name| folder.path().join(name));
        std::fs::write(&kept, [7; 64]).unwrap();
        std::fs::hard_link(&kept, &link).unwrap();
        std::fs::copy(&kept, &copy).unwrap();
        let file = |path: &Path| {
            let (size, modified_ns) = crate::library::scanner::fingerprint(path).unwrap();
            (path.to_path_buf(), size, modified_ns)
        };
        let removal = |path: &Path| Removal {
            track: 2,
            into: 1,
            file: file(path),
            kept_file: file(&kept),
        };

        // Two names of one file: removing either leaves the other, but
        // the library would have given the song up for a copy of it.
        assert_eq!(removal(&link).stale(), Some(Refusal::SameFile));
        assert_eq!(removal(&kept).stale(), Some(Refusal::SameFile));
        // A file of its own that holds the same goes.
        assert_eq!(removal(&copy).stale(), None);
        assert_eq!(std::fs::read(&kept).unwrap(), std::fs::read(&link).unwrap());
    }

    #[test]
    fn a_playlist_takes_the_copy_that_stays_where_the_other_was_and_once() {
        let into = HashMap::from([(2, 1), (5, 4)]);
        // In place of the copy that goes.
        assert_eq!(merged_playlist(&[9, 2, 8], &into), [9, 1, 8]);
        // The playlist has the copy that stays: it is not there twice.
        assert_eq!(merged_playlist(&[2, 9, 1], &into), [9, 1]);
        assert_eq!(merged_playlist(&[1, 9, 2], &into), [1, 9]);
        // Two songs at once, and a playlist of neither.
        assert_eq!(merged_playlist(&[5, 2, 4], &into), [1, 4]);
        assert_eq!(merged_playlist(&[7, 8], &into), [7, 8]);
        // Two copies that go into one that stays.
        let into = HashMap::from([(2, 1), (3, 1)]);
        assert_eq!(merged_playlist(&[3, 9, 2], &into), [1, 9]);
    }
}
