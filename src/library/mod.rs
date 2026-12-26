//! The music library: the folders the user made it of, the tracks found
//! under them, and the albums and artists those are of. UI-free; the app
//! drives it with [`LibraryCommand`]s and follows it by [`LibraryEvent`]s.
//!
//! It runs on a thread of its own ([`Library`]), which owns the database,
//! reads the tags and watches the folders, so that none of it holds the
//! UI thread.

mod analyser;
mod artwork;
mod cache;
mod catalog;
pub(crate) mod compare;
mod duplicates;
mod features;
mod filter;
mod identity;
mod leveling;
mod listens;
mod loudness;
/// The lyrics of a song that has none, as LRCLIB answers for them.
pub(crate) mod lrclib;
pub(crate) mod lyric_index;
#[allow(dead_code)]
mod lyric_search;
mod lyrics;
pub(crate) mod m3u;
mod metadata;
mod migrations;
/// What MusicBrainz knows of songs and albums, and what it would change.
pub(crate) mod musicbrainz;
mod opinion;
/// The day's mixes, made of the library, the listens and the analysis.
pub(crate) mod mixes;
mod query;
pub(crate) mod received;
pub(crate) mod rules;
#[cfg(test)]
pub(crate) mod scale;
mod scanner;
mod search;
mod service;
pub(crate) mod smart;
mod stats;
pub(crate) mod tag_writer;
mod track;
pub(crate) mod values;
mod watcher;
pub(crate) mod web;

use chrono::NaiveDate;
use std::path::PathBuf;

pub(crate) use analyser::{Activity, Progress, Scan};
pub(crate) use artwork::{data_uri_thumbnail, load_embedded_cover, load_embedded_data_uri};
#[cfg(not(target_os = "android"))]
pub(crate) use artwork::load_embedded_picture;
pub(crate) use artwork::{jpeg_data_uri, load_embedded_jpeg};
pub(crate) use catalog::{Album, Catalog};
pub(crate) use lyric_search::Phrase;
pub(crate) use lyrics::{Lyrics, MOST_LINE, MOST_LINES, load as load_lyrics, parse as parse_lyrics};
pub(crate) use filter::{
    SortColumn, SortDirection, album_track_indices, matching_in_order, matching_track_indices,
};
pub(crate) use duplicates::{
    Found as Duplicates, Group as DuplicateGroup, Merge, Merged, Refusal, Removal, Seen,
};
pub(crate) use identity::{Folded, MatchLevel, TrackIdentity, known_ms, stands_in};
pub(crate) use leveling::{Gain, Gains, Leveling};
pub(crate) use listens::{Listen, ListenEnd, Moment};
pub(crate) use scanner::{is_supported_audio, modified_ns};
pub(crate) use mixes::{Awaited, Mix, Mixes, Rule};
pub(crate) use opinion::{Opinion, Rating, Said};
pub(crate) use query::{
    FILTERS, Search, Typing, asked, quoted, rules as search_rules, typed, unfinished, unread,
    unread_filters,
};
pub(crate) use search::Words;
pub(crate) use service::Library;
pub(crate) use stats::{Bar, Entry, Period, Report};
pub(crate) use track::{MetadataState, ReplayGain, Track, TrackUpdate, VARIOUS_ARTISTS};

/// A folder the library is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Folder {
    pub(crate) id: i64,
    pub(crate) path: PathBuf,
    /// The folder is there: not on a drive that is unplugged, nor deleted.
    pub(crate) available: bool,
}

/// A list of tracks the user named, in the order they were added. A track
/// is in it once; one that goes absent stays in it, to be there again
/// when its file is back. One that fills itself ([`smart`]) holds what its
/// rules let through: the library keeps those alone and tells no tracks,
/// which the app works out where it shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Playlist {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) tracks: Vec<i64>,
    /// What it fills itself by; none of one that is filled by hand.
    pub(crate) smart: Option<smart::Kept>,
}

/// What the app asks of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LibraryCommand {
    /// Makes the folder part of the library, and scans it.
    AddFolder(PathBuf),
    /// Takes the folder of this id out of the library. Its tracks go
    /// absent and keep their ids.
    RemoveFolder(i64),
    /// Makes a playlist of this name, holding these tracks.
    CreatePlaylist {
        name: String,
        tracks: Vec<i64>,
    },
    /// As [`Self::CreatePlaylist`], of a playlist file; whether it was made
    /// is told back as [`LibraryEvent::PlaylistImported`] under the same
    /// ticket.
    ImportPlaylist {
        ticket: u64,
        name: String,
        tracks: Vec<i64>,
    },
    /// Makes a playlist of this name that fills itself.
    CreateSmartPlaylist {
        name: String,
        smart: smart::Kept,
    },
    /// What the playlist, one that fills itself, fills itself by from now
    /// on.
    SetSmartPlaylist {
        playlist: i64,
        smart: smart::Kept,
    },
    RenamePlaylist {
        playlist: i64,
        name: String,
    },
    DeletePlaylist(i64),
    /// Adds the tracks to the end of the playlist, those it holds already
    /// left where they are. One that fills itself takes none.
    AddToPlaylist {
        playlist: i64,
        tracks: Vec<i64>,
    },
    RemoveFromPlaylist {
        playlist: i64,
        tracks: Vec<i64>,
    },
    /// What is known of a listen: while it is under way, and when it ends.
    /// The first word of it that says it counted counts a play of its
    /// track.
    RecordListen(Listen),
    /// Keeps these listens too, which another device had of songs that are
    /// here as well: one that is known already as far as more of it was
    /// heard. The tracks whose plays changed are told as
    /// [`LibraryEvent::Changed`].
    MergeListens(Vec<Listen>),
    /// Keeps what the user said of these tracks, each of the two (a
    /// favourite, the rating) where it is the later word.
    KeepOpinions(Vec<(i64, Opinion)>),
    /// Keeps what was said of these tracks on another device, as
    /// [`Self::KeepOpinions`] does what is said here, but that nothing on
    /// either counts as said later than now: a clock that is ahead must not
    /// win for good.
        SettleOpinions {
        said: Vec<(i64, Opinion)>,
        now_ms: i64,
    },
    /// Works out the listening stats of the period, told back as
    /// [`LibraryEvent::Stats`].
    Stats(Period),
    /// Writes the whole listening history as CSV to the file at this path,
    /// told back as [`LibraryEvent::Exported`].
    ExportListens(PathBuf),
    /// Scans every folder again: the app may read what it could not.
    Rescan,
    /// Tells, as [`LibraryEvent::Settled`] under the same ticket, once the
    /// library is read as it is on the disk: every folder again with
    /// `rescans`, else as far as it knew of by then. It is told whether
    /// anything was new or not. Without `rescans` it is told every listen,
    /// too.
    Settle { ticket: u64, rescans: bool },
    /// Finds the songs the library has more than one file of, told back
    /// as [`LibraryEvent::Duplicates`].
    FindDuplicates,
    /// These tracks are not duplicates of each other: the group of them
    /// is found no more. The duplicates are told again.
    DismissDuplicates(Vec<i64>),
    /// Forgets every group that was dismissed. The duplicates are told
    /// again.
    RestoreDismissedDuplicates,
    /// Gives what belongs to copies that are to go (their places in the
    /// playlists, their listens and their plays) to the copies that stay,
    /// for those whose files are still as they were scanned. Which may go
    /// is told back as [`LibraryEvent::DuplicatesMerged`]; removing their
    /// files is the app's.
    MergeDuplicates(Vec<Merge>),
    /// The files of these copies, merged before, were not removed after
    /// all: each is a track of its own again, and what is heard of it
    /// from here on is its own.
    DuplicatesLeft(Vec<i64>),
    /// Looks, for each of these songs another player names, for the track
    /// of the library that is queued in its place
    /// ([`identity::IdentityIndex::held`]); told back as [`LibraryEvent::Held`]
    /// under the same ticket.
    FindHeld {
        ticket: u64,
        songs: Vec<TrackIdentity>,
    },
    /// Makes the mixes of this day, told back as [`LibraryEvent::Mixes`].
    Mixes(NaiveDate),
    /// Pauses the analysis of the tracks, or lets it go on; kept for the
    /// next run.
    PauseAnalysis(bool),
    /// Analyses though the device would rather not (a phone that is not
    /// charging), until the app closes.
    AnalyseNow,
    /// Scans the songs without loudness tags for how loud they are, from
    /// now on and the ones that are added too, or stops: beside the
    /// analysis and by its rules. What is known of them all is told back
    /// as [`LibraryEvent::Loudness`] at once, and more of it as it is
    /// measured; how far it is, as [`LibraryEvent::Scan`].
    ScanLoudness(bool),
    /// These few tracks are to be measured before anything else, in their
    /// order, whether the library is scanned or not and though the analysis
    /// is paused or waits: they play now or next, here or for a room's
    /// guests. They stand in for the ones named before. What is known of
    /// them is told back as [`LibraryEvent::Loudness`] at once, and the
    /// rest once it is measured, about a second a song later.
    MeasureFirst(Vec<i64>),
    /// Writes tags into the files of these tracks, one after another, each
    /// whatever became of the one before, between whatever else is asked
    /// meanwhile: [`LibraryEvent::TagsWriting`] tells how far it is. Told
    /// back as [`LibraryEvent::TagsWritten`], after the tracks that were
    /// written are told as changed. Their tags are read again at once.
    /// What takes them back is kept until the next of these, or until it
    /// is forgotten.
    ///
    /// `whole`: the tracks are of one album, which is to stay one. When a
    /// file fails, those that were written are taken back, and all but it
    /// are written once more without what the library tells albums by
    /// ([`tag_writer::Edit::refiles`]): that goes into all of them or none.
    WriteTags {
        ticket: u64,
        edits: Vec<TagEdit>,
        whole: bool,
    },
    /// Gives the files the write `of` wrote back the tags they had, but
    /// for those of the tracks in `leave`: a write like any other, told
    /// back as one, under a ticket of its own. What the library tells albums
    /// by goes back into all files of an album or none: one that cannot be
    /// written now, `leave` among them, has the others stay too
    /// ([`tag_writer::WriteError::Together`]). One that is gone does not,
    /// and one that changed since only this time, as it never is taken back.
    UndoTags {
        ticket: u64,
        of: u64,
        leave: Vec<i64>,
    },
    /// What takes back this write is not asked for any more.
    ForgetTagUndo(u64),
    /// Looks for what was kept of looking up the lyrics of this track, told
    /// back as [`LibraryEvent::LyricsLookup`].
    FindLyricsLookup(i64),
    /// Keeps what came of looking up the lyrics of the track: words in an
    /// `.lrc` beside its file, or in the database when that cannot be made;
    /// that there are none, in the database.
    KeepLyricsLookup {
        track: i64,
        lookup: lrclib::Lookup,
    },
}

/// What to change of the tags of one track's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagEdit {
    pub(crate) track: i64,
    pub(crate) edit: tag_writer::Edit,
    /// What the file said when the edit was made: it is not written once it
    /// says anything else. None of a file that is written whatever it says.
    pub(crate) expected: Option<Box<tag_writer::Tags>>,
}

/// What became of one [`TagEdit`], or of taking one back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagsWritten {
    pub(crate) track: i64,
    /// The album the library had it of before the edit
    /// ([`Track::album_identity`]): a cover kept an album was kept under
    /// it, whatever album the edit makes the track of.
    pub(crate) album: String,
    pub(crate) result: Result<tag_writer::Outcome, tag_writer::WriteError>,
    /// The edit named the cover: a cover that is kept of this file may be
    /// another now.
    pub(crate) cover_changed: bool,
}

/// What became of what the library tells an album by, in a write that names
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlbumTags {
    /// It went as the rest of the tags did.
    AsAsked,
    /// A file failed, and it was written into none.
    Withheld,
    /// Some of the files have it, or have it back, and some do not: the
    /// others could not be written.
    Apart,
}

#[derive(Debug, Clone)]
pub(crate) enum LibraryEvent {
    /// Every track the database has, as the last run left them: there at
    /// once, before any folder is looked at. Absent tracks are among them.
    Loaded(Vec<Track>),
    /// The library's folders, whenever one is added, removed, lost or back.
    Folders(Vec<Folder>),
    /// Tracks that are new, moved, changed, back or gone absent since.
    Changed(Vec<Track>),
    /// Tracks whose tags were just read.
    MetadataBatch(Vec<Track>),
    /// Everything of a [`LibraryCommand::Settle`] is told by now, and here
    /// is every listen, where it asked for no scan; none when they cannot be
    /// read, which is told as [`Self::Failed`].
    Settled { ticket: u64, listens: Vec<Listen> },
    /// What is thought of these tracks now, for another reason than the
    /// app having said it of them: copies of a song were merged.
    Opinions(Vec<(i64, Opinion)>),
    /// Every playlist, by name: at once, and whenever one changes.
    Playlists(Vec<Playlist>),
    /// The playlist of a [`LibraryCommand::ImportPlaylist`] was made, or why
    /// not.
    PlaylistImported {
        ticket: u64,
        made: Result<(), String>,
    },
    /// The library is as the disk is, and every tag is read; until the
    /// next change.
    Complete,
    /// The listening stats asked for.
    Stats(Box<Report>),
    /// The listening history was written to this file, or why not.
    Exported(Result<PathBuf, String>),
    /// The duplicates asked for.
    Duplicates(Box<Duplicates>),
    /// What came of merging duplicates: the copies whose files may go.
    DuplicatesMerged(Box<Merged>),
    /// What the library holds of the songs of a
    /// [`LibraryCommand::FindHeld`]: for each, in the order they were
    /// asked, its track of it whose file is there, or none.
    Held {
        ticket: u64,
        tracks: Vec<Option<i64>>,
    },
    /// How far the analysis of the tracks is.
    Analysis(Progress),
    /// What came of measuring how loud tracks are, by their ids: with
    /// `whole`, all that is known, and nothing of any other track.
    Loudness {
        whole: bool,
        gains: Vec<(i64, ReplayGain)>,
    },
    /// How far the scan for the songs' loudness is, while there is one.
    Scan(Scan),
    /// The mixes of the day that was asked for.
    Mixes(Box<Mixes>),
    /// How far a [`LibraryCommand::WriteTags`] or a
    /// [`LibraryCommand::UndoTags`] is, after each of its files: how many
    /// are done, of how many.
    TagsWriting {
        ticket: u64,
        done: usize,
        total: usize,
        /// A file failed, and the others are written once more.
        again: bool,
    },
    /// What became of every file of one of them, in the order they were
    /// written.
    TagsWritten {
        ticket: u64,
        written: Vec<TagsWritten>,
        /// All that was written can be taken back.
        undoable: bool,
        album: AlbumTags,
    },
    /// What was kept of looking up the lyrics of a track, or none.
    LyricsLookup {
        track: i64,
        lookup: Option<lrclib::Lookup>,
    },
    Failed(String),
}

/// A made-up library of `count` tagged tracks: albums of twelve, ten
/// albums an artist, every tenth album a compilation.
#[cfg(test)]
pub(crate) fn test_library(count: usize) -> Vec<Track> {
    (0..count).map(scale::generated_track).collect()
}

#[cfg(test)]
pub(crate) fn test_track(id: i64, path: PathBuf, album: Option<&str>) -> Track {
    Track::new(
        track::FileRecord {
            id,
            folder_id: Some(1),
            path: path.clone(),
            relative_path: path,
            size: 1,
            modified_ns: 1,
            file_identity: None,
            present: true,
        },
        track::Metadata {
            // Sorted by title, they are in the order of their ids.
            title: format!("Track {id:03}"),
            album: album.map(str::to_owned),
            ..track::Metadata::default()
        },
        track::MetadataState::Ready,
        None,
    )
}

/// The tags of track `id` read again, with `title` for its title.
#[cfg(test)]
pub(crate) fn test_update(id: i64, title: &str) -> TrackUpdate {
    TrackUpdate {
        id,
        metadata: track::Metadata {
            title: title.to_owned(),
            ..track::Metadata::default()
        },
        metadata_state: track::MetadataState::Ready,
        metadata_error: None,
    }
}
