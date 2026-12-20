//! Whether a track of this player's library is the song another player
//! names, and may stand in for that player's file.
//!
//! A guest whose library has the song a room plays is sent no file of it:
//! it plays its own, where the host is in the track ([`copy`]). The host
//! does the same with what a guest asks it to queue ([`held`]).
//!
//! # How sure a guest must be
//!
//! A guest follows the host's place in the track, not its sound: nothing
//! of the host's file arrives that its own could be laid against, so a
//! copy that starts a moment later than the host's stays that moment
//! behind for the whole track, and nothing here can tell. What is taken
//! is therefore only what cannot be far off:
//!
//! - the two are the same recording ([`MatchLevel::Exact`]), or the same
//!   artist, title and album ([`MatchLevel::Strong`]); never less
//!   ([`MatchLevel::Weak`]);
//! - and both say how long they are, to within [`APART_MS`] of each
//!   other. The same recording with another lead-in, a remaster or a
//!   single's edit is as long as the lead-in or the cut makes it, and
//!   falls out here whatever its level; what is left differs by what an
//!   encoder pads a file with, tens of milliseconds.
//!
//! So a guest that plays its own copy is out of step by at most
//! [`APART_MS`] where its copy only begins or ends differently; one that
//! both begins later and ends sooner by the same time is not told apart,
//! and is as rare as it sounds. An album's copy and a compilation's grade
//! [`MatchLevel::Weak`] unless they share an identifier: the file is
//! sent, as before.
//!
//! A track whose tags are still to be read (after an update every file is
//! read once more) is not taken: what it shows may be what it was, and
//! the file is sent instead.
//!
//! # What a host queues of its own
//!
//! There the host's file is the one everybody hears, and nothing can be
//! out of step: [`MatchLevel::Strong`] is enough, as the library grades
//! it.
//!
//! Whether a guest plays its own copies at all is its user's choice in
//! Settings, kept beside the workspace as a line of text.

use std::fs;
use std::path::{Path, PathBuf};

use crate::library::{MatchLevel, MetadataState, Track, TrackIdentity};
use crate::platform::room::{Mine, Recording, Song};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-room-own-v1";

/// How far apart, at most, the lengths of a guest's copy and of the
/// host's file are for the guest to play its own.
pub(super) const APART_MS: u64 = 250;

/// What `track` is, to be told to the guests that may have it: nothing
/// while its tags are still to be read.
pub(super) fn named(track: &Track) -> Option<TrackIdentity> {
    let read = track.metadata_state == MetadataState::Ready;
    read.then(|| TrackIdentity::of(track))
}

/// What tells the recording `track` is of, to a host asked to queue it.
pub(super) fn recording(track: &Track) -> Recording {
    let read = track.metadata_state == MetadataState::Ready;
    Recording {
        isrc: track.isrc.clone().filter(|_| read),
        recording_id: track.recording_id.clone().filter(|_| read),
        duration_ms: track.duration_ms.filter(|_| read),
    }
}

/// Whether a guest plays a copy of its own that matches the room's track
/// at `level`, the two being `apart` milliseconds apart in length; none
/// when either does not say how long it is.
pub(super) fn plays(level: MatchLevel, apart: Option<u64>) -> bool {
    level >= MatchLevel::Strong && apart.is_some_and(|apart| apart <= APART_MS)
}

/// The track of `tracks` a guest plays in place of the file of `song`,
/// which the host of its room named: the surest of those that may be
/// ([`plays`]), and of those the nearest in length.
pub(super) fn copy<'a>(tracks: &'a [Track], song: &TrackIdentity) -> Option<&'a Track> {
    let apart = |track: &Track| Some(track.duration_ms?.abs_diff(song.duration_ms?));
    tracks
        .iter()
        // By its length first: the rest of the library is not looked at.
        .filter(|track| usable(track) && apart(track).is_some_and(|apart| apart <= APART_MS))
        .filter_map(|track| {
            let level = TrackIdentity::of(track).compare(song)?;
            plays(level, apart(track)).then_some((level, track))
        })
        .max_by_key(|(level, track)| (*level, std::cmp::Reverse((apart(track), track.id))))
        .map(|(_, track)| track)
}

/// The track of `tracks` a host queues in place of the file a guest
/// would send for what it asked for, `song` and `recording`: one it
/// holds, whose file is there as the library read it.
pub(super) fn held<'a>(tracks: &'a [Track], song: &Song, recording: &Recording) -> Option<&'a Track> {
    let named = |name: &str| Some(name.to_owned()).filter(|name| !name.trim().is_empty());
    let asked = TrackIdentity {
        isrc: recording.isrc.clone(),
        recording_id: recording.recording_id.clone(),
        title: song.title.clone(),
        artist: named(&song.artist),
        album: named(&song.album),
        duration_ms: recording.duration_ms,
    };
    // Far from as long, it is another take, whatever it is called; and
    // without a length, only its identifiers tell.
    let near = |track: &Track| match (track.duration_ms, asked.duration_ms) {
        (Some(own), Some(asked)) => own.abs_diff(asked) <= crate::library::DURATION_SUPPORT_MS,
        _ => asked.isrc.is_some() || asked.recording_id.is_some(),
    };
    tracks
        .iter()
        .filter(|track| usable(track) && near(track))
        .filter_map(|track| {
            let level = TrackIdentity::of(track).compare(&asked)?;
            (level >= MatchLevel::Strong).then_some((level, track))
        })
        .filter(|(_, track)| mine(track).is_there())
        .max_by_key(|(level, track)| (*level, std::cmp::Reverse(track.id)))
        .map(|(_, track)| track)
}

/// The file of `track`, as the library read it.
pub(super) fn mine(track: &Track) -> Mine {
    Mine {
        path: track.path.clone(),
        size: track.size,
        modified_ns: track.modified_ns,
    }
}

/// Whether `track` is one to stand in for another player's file at all:
/// its file was there at the last scan, and its tags are read.
fn usable(track: &Track) -> bool {
    track.present && track.size > 0 && track.metadata_state == MetadataState::Ready
}

/// What the user chose last; at first, that its own copies are played.
pub(super) fn saved() -> bool {
    match load_from(&own_path()) {
        Ok(own) => own.unwrap_or(true),
        Err(error) => {
            eprintln!("Room own copies restore failed: {error}");
            true
        }
    }
}

/// Keeps the choice for the next launch.
pub(super) fn save(own: bool) {
    if let Err(error) = save_to(&own_path(), own) {
        eprintln!("Room own copies save failed: {error}");
    }
}

fn own_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/room-own-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<bool>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<bool> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown room own copies header".into());
    }
    match lines.next().and_then(|line| line.strip_prefix("plays=")) {
        Some("own") => Ok(true),
        Some("host") => Ok(false),
        _ => Err("missing plays line".into()),
    }
}

fn save_to(path: &Path, own: bool) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let plays = if own { "own" } else { "host" };
    fs::write(path, format!("{HEADER}\nplays={plays}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::test_track;

    /// A track of the song "One" by Someone on "Songs", three minutes
    /// and thirty-five seconds of it, its tags read.
    fn one(id: i64) -> Track {
        let mut track = test_track(id, format!("/music/{id}.flac").into(), Some("Songs"));
        track.title = "One".to_owned();
        track.artist = Some("Someone".to_owned());
        track.duration_ms = Some(215_000);
        track
    }

    /// The track at a file that is there, as a library that read it
    /// just now has it.
    fn there(mut track: Track, folder: &Path) -> Track {
        track.path = folder.join(format!("{}.flac", track.id));
        fs::write(&track.path, [7; 64]).unwrap();
        let metadata = fs::metadata(&track.path).unwrap();
        track.size = metadata.len();
        track.modified_ns = crate::library::modified_ns(&metadata);
        track
    }

    #[test]
    fn a_guest_plays_its_own_copy_of_the_same_song_only_when_it_is_as_long() {
        // The level alone: never a weak one, and never without both
        // saying how long they are.
        assert!(plays(MatchLevel::Exact, Some(0)));
        assert!(plays(MatchLevel::Strong, Some(APART_MS)));
        assert!(!plays(MatchLevel::Weak, Some(0)));
        assert!(!plays(MatchLevel::Exact, Some(APART_MS + 1)));
        assert!(!plays(MatchLevel::Strong, Some(APART_MS + 1)));
        assert!(!plays(MatchLevel::Exact, None));

        let named = TrackIdentity::of(&one(1));
        let copy_of = |track: Track| copy(&[track], &named).map(|track| track.id);

        // The same names and album, as long: strong, and played.
        assert_eq!(one(2).level(&named), Some(MatchLevel::Strong));
        assert_eq!(copy_of(one(2)), Some(2));
        // What an encoder pads a file with is nothing.
        let mut padded = one(2);
        padded.duration_ms = Some(215_000 + APART_MS);
        assert_eq!(copy_of(padded), Some(2));

        // Another master or lead-in of it, two seconds longer: still
        // strong as the library grades it, and not played. The same with
        // the very recording, by its ISRC.
        let mut remaster = one(2);
        remaster.duration_ms = Some(217_000);
        assert_eq!(remaster.level(&named), Some(MatchLevel::Strong));
        assert_eq!(copy_of(remaster.clone()), None);
        let mut coded = TrackIdentity::of(&one(1));
        coded.isrc = Some("USRC17607839".to_owned());
        remaster.isrc = coded.isrc.clone();
        assert_eq!(remaster.level(&coded), Some(MatchLevel::Exact));
        assert!(copy(&[remaster], &coded).is_none());

        // A compilation's copy with no identifier shared is weak: never.
        let mut compiled = one(2);
        compiled.album = Some("Hits of the Year".to_owned());
        assert_eq!(compiled.level(&named), Some(MatchLevel::Weak));
        assert_eq!(copy_of(compiled.clone()), None);
        // With the recording's identifier it is the same recording.
        compiled.isrc = coded.isrc.clone();
        assert_eq!(copy(&[compiled], &coded).map(|track| track.id), Some(2));

        // One that does not say how long it is, or a host that does not.
        let mut unmeasured = one(2);
        unmeasured.duration_ms = None;
        assert_eq!(copy_of(unmeasured), None);
        let mut unsaid = named.clone();
        unsaid.duration_ms = None;
        assert!(copy(&[one(2)], &unsaid).is_none());

        // Another song.
        let mut other = one(2);
        other.title = "Two".to_owned();
        assert_eq!(copy_of(other), None);
    }

    #[test]
    fn a_guest_plays_no_copy_its_library_has_not_read_or_has_no_file_of() {
        let named = TrackIdentity::of(&one(1));
        // After an update every file is read once more: until this one
        // is, what it shows is not relied on.
        for state in [MetadataState::Pending, MetadataState::Fallback, MetadataState::Failed] {
            let mut unread = one(2);
            unread.metadata_state = state;
            assert!(copy(&[unread], &named).is_none(), "{state:?}");
        }
        let mut absent = one(2);
        absent.present = false;
        assert!(copy(&[absent], &named).is_none());
        let mut empty = one(2);
        empty.size = 0;
        assert!(copy(&[empty], &named).is_none());
        assert!(copy(&[], &named).is_none());

        // Nor does a host name what it has not read, or tell a guest's
        // recording by it.
        let mut unread = one(1);
        unread.isrc = Some("USRC17607839".to_owned());
        assert_eq!(self::named(&unread), Some(TrackIdentity::of(&unread)));
        assert_eq!(recording(&unread).isrc, unread.isrc);
        assert_eq!(recording(&unread).duration_ms, Some(215_000));
        unread.metadata_state = MetadataState::Pending;
        assert_eq!(self::named(&unread), None);
        assert_eq!(recording(&unread), Recording::default());
    }

    #[test]
    fn of_several_copies_the_surest_is_played_then_the_nearest_in_length() {
        let mut named = TrackIdentity::of(&one(1));
        named.isrc = Some("USRC17607839".to_owned());
        let mut near = one(2);
        near.duration_ms = Some(215_010);
        let mut nearer = one(3);
        nearer.duration_ms = Some(215_001);
        let mut twin = nearer.clone();
        twin.id = 4;
        let mut same = one(5);
        same.duration_ms = Some(215_200);
        same.isrc = named.isrc.clone();

        let of = |tracks: &[Track]| copy(tracks, &named).map(|track| track.id);
        assert_eq!(of(&[near.clone(), nearer.clone(), twin.clone()]), Some(3));
        assert_eq!(of(&[twin.clone(), near.clone(), nearer.clone()]), Some(3));
        assert_eq!(of(&[near, nearer, twin, same]), Some(5));
    }

    #[test]
    fn a_host_queues_its_own_track_of_what_is_asked_when_its_file_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: "Songs".to_owned(),
            year: None,
        };
        let long = |duration_ms| Recording {
            duration_ms,
            ..Recording::default()
        };
        let held_of = |track: &Track, recording: &Recording| {
            held(std::slice::from_ref(track), &song, recording).map(|track| track.id)
        };

        // Its file is what the room hears: the same song about as long is
        // enough, here.
        let mut own = there(one(2), folder.path());
        own.duration_ms = Some(217_000);
        assert_eq!(held_of(&own, &long(Some(215_000))), Some(2));
        // Not another take of it, far from as long.
        assert_eq!(held_of(&own, &long(Some(225_000))), None);
        // Nor by its names alone when the guest does not say how long,
        // as one of 0.1.14 does not: only by a recording's identifier.
        assert_eq!(held_of(&own, &Recording::default()), None);
        own.isrc = Some("USRC17607839".to_owned());
        let coded = Recording {
            isrc: own.isrc.clone(),
            ..Recording::default()
        };
        assert_eq!(held_of(&own, &coded), Some(2));
        own.isrc = None;

        // A compilation's copy is weak: fetched.
        let mut compiled = own.clone();
        compiled.album = Some("Hits of the Year".to_owned());
        assert_eq!(held_of(&compiled, &long(Some(217_000))), None);
        // One not read yet: fetched.
        let mut unread = own.clone();
        unread.metadata_state = MetadataState::Pending;
        assert_eq!(held_of(&unread, &long(Some(217_000))), None);

        // And its file is there as the library read it: not changed
        // since, and not gone.
        assert!(mine(&own).is_there());
        let mut changed = own.clone();
        changed.modified_ns -= 1_000_000_000;
        assert_eq!(held_of(&changed, &long(Some(217_000))), None);
        let mut resized = own.clone();
        resized.size += 1;
        assert_eq!(held_of(&resized, &long(Some(217_000))), None);
        fs::remove_file(&own.path).unwrap();
        assert!(!mine(&own).is_there());
        assert_eq!(held_of(&own, &long(Some(217_000))), None);
    }

    #[test]
    fn the_choice_round_trips_and_a_new_file_plays_own_copies() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nested/own.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        for own in [false, true] {
            save_to(&path, own).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(own));
        }
        assert!(parse("618player-room-own-v9\nplays=own\n").is_err());
        assert!(parse(&format!("{HEADER}\nplays=all\n")).is_err());
        assert!(parse(&format!("{HEADER}\n")).is_err());
    }

    trait Level {
        fn level(&self, song: &TrackIdentity) -> Option<MatchLevel>;
    }

    impl Level for Track {
        fn level(&self, song: &TrackIdentity) -> Option<MatchLevel> {
            TrackIdentity::of(self).compare(song)
        }
    }
}
