//! Playlists as the app holds them: the library keeps them, and tells
//! them whole after every change ([`State::set`]). Which one the
//! Playlists tab shows, the artwork it shows of it, the prompt that names
//! one and what is told of a playlist file read or written are the app's
//! own.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nsh_core::prelude::SharedString;

use super::{Effect, Model};
use crate::library::m3u::{Imported, Lost};
use crate::library::{LibraryCommand, Playlist, Track};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// A playlist is to be made of a playlist file the user picks.
    ImportPressed,
    /// The file picked was read, or could not be: its name, then what it
    /// holds of the library or what went wrong.
    Imported {
        file: String,
        result: Result<Imported, String>,
    },
    /// The playlist of this id is to be written to a file.
    ExportPressed(i64),
    /// It was written, or could not be: to this file, where that is not
    /// the one the user named.
    Exported(Result<Option<PathBuf>, String>),
    /// What is told of a playlist file was read.
    NoticeClosed,
}

/// What is asked of the disk about playlist files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FileRequest {
    /// Shows the system's file dialog for a playlist file, reads the one
    /// picked and finds its songs in the library
    /// ([`Message::Imported`]).
    Import,
    /// Writes the playlist of this id to a file where the user says
    /// ([`Message::Exported`]).
    Export(i64),
}

/// What is told of a playlist file, over the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Notice {
    pub(super) title: &'static str,
    pub(super) said: String,
    /// Nothing came of it.
    pub(super) failed: bool,
    /// The songs of the file that were not found, by name.
    pub(super) lost: Arc<[Lost]>,
}

impl Notice {
    fn plain(title: &'static str, failed: bool, said: String) -> Self {
        Self {
            title,
            said,
            failed,
            lost: Arc::default(),
        }
    }

    /// What there is to tell of the import of `file`: nothing when the
    /// playlist is all the file is.
    fn of_import(file: &str, imported: &Imported) -> Option<Self> {
        let Imported {
            name,
            songs,
            tracks,
            repeats,
            unmatched,
            absent,
            lost,
        } = imported;
        let failed = tracks.is_empty();
        let mut said = match (songs, tracks.len()) {
            (0, _) => format!("No playlist was made: \u{201c}{file}\u{201d} names no songs."),
            (1, 0) => format!(
                "No playlist was made: the one song in \u{201c}{file}\u{201d} is not in the library."
            ),
            (_, 0) => format!(
                "No playlist was made: none of the {songs} songs in \u{201c}{file}\u{201d} are in \
                 the library."
            ),
            _ if repeats + unmatched + absent == 0 => return None,
            (_, made) => format!(
                "\u{201c}{name}\u{201d} was made with {made} of the {} in \u{201c}{file}\u{201d}.",
                counted(*songs, "song", "songs")
            ),
        };
        if !failed && *unmatched > 0 {
            let were = counted(
                *unmatched,
                "song that is not in the library was",
                "songs that are not in the library were",
            );
            said.push_str(&format!(" {were} left out."));
        }
        if *absent > 0 {
            let are = counted(*absent, "song is", "songs are");
            said.push_str(&format!(" {are} in the playlist, but not on the disk now."));
        }
        if *repeats > 0 {
            let were = counted(*repeats, "repeat was", "repeats were");
            said.push_str(&format!(" {were} dropped."));
        }
        if lost.len() < unmatched + absent {
            said.push_str(&format!(" The first {} not found are listed.", lost.len()));
        }
        Some(Self {
            title: IMPORT_TITLE,
            said,
            failed,
            lost: lost.as_slice().into(),
        })
    }
}

const IMPORT_TITLE: &str = "Import Playlist File";
const EXPORT_TITLE: &str = "Export Playlist";

/// `count` and what it is of: `one` of it, or `more`.
fn counted(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::ImportPressed => return vec![Effect::PlaylistFile(FileRequest::Import)],
        Message::Imported { file, result } => match result {
            Ok(imported) => {
                model.playlists.notice = Notice::of_import(&file, &imported);
                if !imported.tracks.is_empty() {
                    return vec![Effect::Library(LibraryCommand::CreatePlaylist {
                        name: imported.name,
                        tracks: imported.tracks,
                    })];
                }
            }
            Err(error) => {
                let said = format!("\u{201c}{file}\u{201d} could not be imported: {error}.");
                model.playlists.notice = Some(Notice::plain(IMPORT_TITLE, true, said));
            }
        },
        Message::ExportPressed(id) => {
            if model.playlists.find(id).is_some() {
                return vec![Effect::PlaylistFile(FileRequest::Export(id))];
            }
        }
        Message::Exported(Ok(None)) => {}
        Message::Exported(Ok(Some(path))) => {
            let said = format!("The playlist was saved to {}", path.display());
            model.playlists.notice = Some(Notice::plain(EXPORT_TITLE, false, said));
        }
        Message::Exported(Err(error)) => {
            let said = format!("The playlist could not be exported: {error}.");
            model.playlists.notice = Some(Notice::plain(EXPORT_TITLE, true, said));
        }
        Message::NoticeClosed => model.playlists.notice = None,
    }
    Vec::new()
}

/// The name and the tracks of the playlist of `id`, as a file of it has
/// them: those whose files are not there now among them.
pub(super) fn exported(model: &Model, id: i64) -> Option<(String, Vec<Track>)> {
    let playlist = model.playlists.find(id)?;
    let tracks = playlist
        .tracks
        .iter()
        .filter_map(|id| model.track_positions.get(id))
        .map(|&position| model.tracks[position].clone())
        .collect();
    Some((playlist.name.clone(), tracks))
}

/// Where the naming prompt's name goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Purpose {
    /// A new playlist, holding these tracks.
    Create(Vec<i64>),
    /// The playlist of this id, renamed.
    Rename(i64),
}

/// The prompt that asks for a playlist's name, and what is typed in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Prompt {
    pub(super) purpose: Purpose,
    pub(super) name: String,
}

impl Prompt {
    pub(super) const fn title(&self) -> &'static str {
        match self.purpose {
            Purpose::Create(_) => "New Playlist",
            Purpose::Rename(_) => "Rename Playlist",
        }
    }

    pub(super) const fn confirm_label(&self) -> &'static str {
        match self.purpose {
            Purpose::Create(_) => "Create",
            Purpose::Rename(_) => "Rename",
        }
    }
}

/// A read of the artwork of a playlist's first track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ArtworkRequest {
    pub(super) request_id: u64,
    pub(super) path: PathBuf,
}

/// What the Playlists tab's header tells of a playlist, of the tracks of
/// it that are there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) name: SharedString,
    pub(super) tracks: usize,
    /// Tracks of it whose files are not there.
    pub(super) missing: usize,
    /// The earliest and the latest year of its music.
    pub(super) years: Option<(u32, u32)>,
    pub(super) duration_ms: u64,
}

impl Summary {
    /// `track` tells of a track of the playlist: none when the library
    /// does not know it.
    pub(super) fn of<'a>(playlist: &Playlist, track: impl Fn(i64) -> Option<&'a Track>) -> Self {
        let mut summary = Self {
            name: playlist.name.clone().into(),
            tracks: 0,
            missing: 0,
            years: None,
            duration_ms: 0,
        };
        for track in playlist.tracks.iter().map(|&id| track(id)) {
            let Some(track) = track.filter(|track| track.present) else {
                summary.missing += 1;
                continue;
            };
            summary.tracks += 1;
            summary.duration_ms += track.duration_ms.unwrap_or(0);
            if let Some(year) = track.year {
                summary.years = Some(match summary.years {
                    Some((first, last)) => (first.min(year), last.max(year)),
                    None => (year, year),
                });
            }
        }
        summary
    }
}

#[derive(Clone, Default)]
pub(super) struct State {
    /// By name, as the library tells them.
    list: Vec<Playlist>,
    /// The library told them at least once.
    loaded: bool,
    /// The one the tab shows; while it is none or gone, the first.
    chosen: Option<i64>,
    pub(super) prompt: Option<Prompt>,
    /// What is told of the playlist file last read or written, until it is
    /// closed.
    pub(super) notice: Option<Notice>,
    /// The file the shown artwork is of, and the artwork once it is read.
    art_path: Option<PathBuf>,
    art: Option<SharedString>,
    art_request: u64,
}

impl State {
    pub(super) fn list(&self) -> &[Playlist] {
        &self.list
    }

    pub(super) fn find(&self, id: i64) -> Option<&Playlist> {
        self.list.iter().find(|playlist| playlist.id == id)
    }

    /// The playlist the tab shows.
    pub(super) fn chosen(&self) -> Option<&Playlist> {
        self.chosen
            .and_then(|id| self.find(id))
            .or_else(|| self.list.first())
    }

    /// Takes the playlists as the library has them now. One that is new
    /// since it last told them is the one the user just made: it is shown.
    pub(super) fn set(&mut self, list: Vec<Playlist>) {
        let made = self
            .loaded
            .then(|| {
                list.iter()
                    .find(|playlist| self.find(playlist.id).is_none())
                    .map(|playlist| playlist.id)
            })
            .flatten();
        self.list = list;
        self.loaded = true;
        if made.is_some() {
            self.chosen = made;
        }
    }

    /// Shows the playlist of `id`; false when it already was, or is not.
    pub(super) fn choose(&mut self, id: i64) -> bool {
        if self.find(id).is_none() || self.chosen().map(|playlist| playlist.id) == Some(id) {
            return false;
        }
        self.chosen = Some(id);
        true
    }

    /// The artwork shown is to be of the file at `path` (or none): a read
    /// of it when it is another's.
    pub(super) fn show_art(&mut self, path: Option<&Path>) -> Option<ArtworkRequest> {
        if self.art_path.as_deref() == path {
            return None;
        }
        self.art_path = path.map(Path::to_path_buf);
        self.art = None;
        self.art_request += 1;
        self.art_path.clone().map(|path| ArtworkRequest {
            request_id: self.art_request,
            path,
        })
    }

    /// The artwork shown may be another now (its file was written): it is
    /// read again when it is next asked for.
    pub(super) fn forget_art(&mut self) {
        self.art_path = None;
    }

    /// A read came back; one asked before the last is of a file no longer
    /// shown.
    pub(super) fn art_loaded(
        &mut self,
        request_id: u64,
        result: Result<Option<SharedString>, String>,
    ) {
        if request_id != self.art_request {
            return;
        }
        match result {
            Ok(image) => self.art = image,
            Err(error) => eprintln!("Playlist artwork failed: {error}"),
        }
    }

    pub(super) fn art(&self) -> Option<&SharedString> {
        self.art.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::{update as app_update, Message as AppMessage};
    use crate::library::{test_track, LibraryEvent};

    /// Tracks 1 to 3, and the playlist 7 "Mix" of 3, 1 and one that is
    /// gone.
    fn app() -> Model {
        let mut app = Model::default();
        let track = |id| test_track(id, PathBuf::from(format!("/{id}.flac")), None);
        let _ = app.set_tracks((1..=3).map(track).collect());
        let lists = LibraryEvent::Playlists(vec![playlist(7, "Mix", &[3, 1, 99])]);
        let _ = app_update(&mut app, AppMessage::LibraryEvent(lists));
        app
    }

    fn press(app: &mut Model, message: Message) -> Vec<Effect> {
        let mut effects = app_update(app, AppMessage::Playlists(message));
        effects.retain(|effect| matches!(effect, Effect::Library(_) | Effect::PlaylistFile(_)));
        effects
    }

    fn imported(result: Result<Imported, String>) -> Message {
        Message::Imported {
            file: "mix.m3u".to_owned(),
            result,
        }
    }

    fn lost(name: &str) -> Lost {
        Lost {
            name: name.to_owned(),
            path: format!("{name}.mp3"),
            kept: false,
        }
    }

    #[test]
    fn a_playlist_file_makes_a_playlist_and_what_it_lacks_is_told() {
        let mut app = app();
        assert_eq!(
            press(&mut app, Message::ImportPressed),
            [Effect::PlaylistFile(FileRequest::Import)]
        );
        let made = |tracks: &[i64]| {
            [Effect::Library(LibraryCommand::CreatePlaylist {
                name: "Road".to_owned(),
                tracks: tracks.to_vec(),
            })]
        };
        // All of it found: the playlist says it.
        let mut read = Imported {
            name: "Road".to_owned(),
            songs: 2,
            tracks: vec![2, 1],
            ..Imported::default()
        };
        assert_eq!(press(&mut app, imported(Ok(read.clone()))), made(&[2, 1]));
        assert_eq!(app.playlists.notice, None);

        read.songs = 5;
        read.repeats = 1;
        read.unmatched = 2;
        read.lost = vec![lost("Gone"), lost("Lost")];
        assert_eq!(press(&mut app, imported(Ok(read.clone()))), made(&[2, 1]));
        let notice = app.playlists.notice.clone().unwrap();
        assert!(!notice.failed);
        assert_eq!(notice.lost[..], read.lost[..]);
        assert_eq!(
            notice.said,
            "\u{201c}Road\u{201d} was made with 2 of the 5 songs in \u{201c}mix.m3u\u{201d}. \
             2 songs that are not in the library were left out. 1 repeat was dropped."
        );
        let _ = press(&mut app, Message::NoticeClosed);
        assert_eq!(app.playlists.notice, None);
    }

    #[test]
    fn a_file_with_nothing_of_the_library_makes_no_playlist_and_says_so() {
        let mut app = app();
        let read = Imported {
            name: "Road".to_owned(),
            songs: 2,
            unmatched: 2,
            lost: vec![lost("Gone"), lost("Lost")],
            ..Imported::default()
        };
        assert!(press(&mut app, imported(Ok(read))).is_empty());
        let notice = app.playlists.notice.clone().unwrap();
        assert!(notice.failed && notice.lost.len() == 2);
        assert_eq!(
            notice.said,
            "No playlist was made: none of the 2 songs in \u{201c}mix.m3u\u{201d} are in the library."
        );

        assert!(press(&mut app, imported(Ok(Imported::default()))).is_empty());
        let said = |app: &Model| app.playlists.notice.clone().unwrap().said;
        assert!(said(&app).ends_with("names no songs."));
        assert!(press(&mut app, imported(Err("it is not a file".to_owned()))).is_empty());
        assert!(said(&app).ends_with("could not be imported: it is not a file."));
    }

    #[test]
    fn a_playlist_is_exported_with_the_tracks_the_library_knows_in_its_order() {
        let mut app = app();
        assert!(press(&mut app, Message::ExportPressed(8)).is_empty());
        assert_eq!(
            press(&mut app, Message::ExportPressed(7)),
            [Effect::PlaylistFile(FileRequest::Export(7))]
        );
        let (name, tracks) = exported(&app, 7).unwrap();
        let ids: Vec<i64> = tracks.iter().map(|track| track.id).collect();
        assert_eq!((name.as_str(), ids), ("Mix", vec![3, 1]));

        // Where the user said: nothing to tell.
        let _ = press(&mut app, Message::Exported(Ok(None)));
        assert_eq!(app.playlists.notice, None);
        let _ = press(&mut app, Message::Exported(Ok(Some("/Download/Mix.m3u8".into()))));
        assert!(app.playlists.notice.clone().is_some_and(|notice| {
            !notice.failed && notice.said.ends_with("Mix.m3u8")
        }));
        let _ = press(&mut app, Message::Exported(Err("the disk is full".to_owned())));
        assert!(app.playlists.notice.is_some_and(|notice| notice.failed));
    }

    fn playlist(id: i64, name: &str, tracks: &[i64]) -> Playlist {
        Playlist {
            id,
            name: name.to_owned(),
            tracks: tracks.to_vec(),
        }
    }

    #[test]
    fn the_first_is_shown_until_one_is_chosen_and_a_new_one_is_shown_once_made() {
        let mut state = State::default();
        assert!(state.chosen().is_none());
        state.set(vec![playlist(1, "A", &[]), playlist(2, "B", &[])]);
        assert_eq!(state.chosen().map(|p| p.id), Some(1));
        assert!(!state.choose(1));
        assert!(!state.choose(9));
        assert!(state.choose(2));

        state.set(vec![
            playlist(3, "0 New", &[]),
            playlist(1, "A", &[]),
            playlist(2, "B", &[]),
        ]);
        assert_eq!(state.chosen().map(|p| p.id), Some(3));
        // The chosen one deleted: the first again.
        state.set(vec![playlist(1, "A", &[]), playlist(2, "B", &[])]);
        assert_eq!(state.chosen().map(|p| p.id), Some(1));
    }

    #[test]
    fn artwork_is_read_once_per_file_and_an_older_read_is_dropped() {
        let mut state = State::default();
        let first = state.show_art(Some(Path::new("/a.flac"))).unwrap();
        assert!(state.show_art(Some(Path::new("/a.flac"))).is_none());
        let second = state.show_art(Some(Path::new("/b.flac"))).unwrap();
        state.art_loaded(first.request_id, Ok(Some("old".into())));
        assert!(state.art().is_none());
        state.art_loaded(second.request_id, Ok(Some("new".into())));
        assert_eq!(state.art().map(|art| art.as_ref()), Some("new"));
        assert!(state.show_art(None).is_none());
        assert!(state.art().is_none());
    }

    #[test]
    fn a_summary_counts_what_is_there_and_spans_its_years() {
        let mut tracks: Vec<Track> = (1..=4)
            .map(|id| test_track(id, PathBuf::from(format!("/{id}.flac")), None))
            .collect();
        for (track, (year, duration)) in tracks.iter_mut().zip([
            (Some(2001), 60_000),
            (None, 30_000),
            (Some(1994), 90_000),
            (Some(2020), 1),
        ]) {
            track.year = year;
            track.duration_ms = Some(duration);
        }
        tracks[3].present = false;
        let summary = Summary::of(&playlist(1, "Mix", &[1, 2, 3, 4, 99]), |id| {
            tracks.iter().find(|track| track.id == id)
        });
        assert_eq!(
            summary,
            Summary {
                name: "Mix".into(),
                tracks: 3,
                missing: 2,
                years: Some((1994, 2001)),
                duration_ms: 180_000,
            }
        );
    }
}
