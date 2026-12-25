//! Playlists as the app holds them: the library keeps them, and tells
//! them whole after every change ([`State::set`]). Which one the
//! Playlists tab shows, the artwork it shows of it, the prompt that names
//! one and what is told of a playlist file read or written are the app's
//! own.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nsh_core::prelude::SharedString;

use super::{Effect, Model, smart};
use crate::library::m3u::{Imported, Told};
use crate::library::rules::Field;
use crate::library::smart::{Kept, Smart};
use crate::library::{LibraryCommand, Moment, Playlist, Track};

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
    /// The songs of the file there is something to tell of, by name.
    pub(super) told: Arc<[Told]>,
}

/// A playlist the library is to make of a file.
#[derive(Debug, Clone)]
struct Making {
    ticket: u64,
    name: String,
    file: String,
    /// What there is to tell once it is made.
    notice: Option<Notice>,
}

impl Notice {
    fn plain(title: &'static str, failed: bool, said: String) -> Self {
        Self {
            title,
            said,
            failed,
            told: Arc::default(),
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
            guesses,
            told,
            untold,
        } = imported;
        let failed = tracks.is_empty();
        let mut said = match (songs, tracks.len()) {
            (0, _) => format!("No playlist was made: \u{201c}{file}\u{201d} names no songs."),
            (1, 0) => format!(
                "No playlist was made: the one song in \u{201c}{file}\u{201d} was not found in the \
                 library."
            ),
            (_, 0) => format!(
                "No playlist was made: none of the {songs} songs in \u{201c}{file}\u{201d} were \
                 found in the library."
            ),
            _ if repeats + unmatched + absent + guesses == 0 => return None,
            (_, made) => format!(
                "\u{201c}{name}\u{201d} was made with {made} of the {} in \u{201c}{file}\u{201d}.",
                counted(*songs, "song", "songs")
            ),
        };
        if !failed && *unmatched > 0 {
            let were = counted(*unmatched, "song was", "songs were");
            said.push_str(&format!(" {were} not found in the library."));
        }
        if *guesses > 0 {
            let are = counted(*guesses, "song is a guess", "songs are guesses");
            said.push_str(&format!(" {are} by the name of the file: see that it is right."));
        }
        if *absent > 0 {
            let are = counted(*absent, "song is", "songs are");
            said.push_str(&format!(" {are} in the playlist, but not on the disk now."));
        }
        if *repeats > 0 {
            let were = counted(*repeats, "repeat was", "repeats were");
            said.push_str(&format!(" {were} dropped."));
        }
        if *untold {
            said.push_str(&format!(" The first {} of these are listed.", told.len()));
        }
        Some(Self {
            title: IMPORT_TITLE,
            said,
            failed,
            told: told.as_slice().into(),
        })
    }
}

const IMPORT_TITLE: &str = "Import Playlist File";
const EXPORT_TITLE: &str = "Export Playlist";
const SMART_TITLE: &str = "Smart Playlist";

/// `count` and what it is of: `one` of it, or `more`.
fn counted(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::ImportPressed => return vec![Effect::PlaylistFile(FileRequest::Import)],
        Message::Imported { file, result } => match result {
            Ok(imported) => {
                let notice = Notice::of_import(&file, &imported);
                let state = &mut model.playlists;
                if imported.tracks.is_empty() {
                    state.notices.extend(notice);
                    return Vec::new();
                }
                // Told once the library made it.
                state.tickets += 1;
                state.making.push(Making {
                    ticket: state.tickets,
                    name: imported.name.clone(),
                    file,
                    notice,
                });
                return vec![Effect::Library(LibraryCommand::ImportPlaylist {
                    ticket: state.tickets,
                    name: imported.name,
                    tracks: imported.tracks,
                })];
            }
            Err(error) => {
                let said = format!("\u{201c}{file}\u{201d} could not be imported: {error}.");
                model.playlists.tell(IMPORT_TITLE, true, said);
            }
        },
        Message::ExportPressed(id) => {
            smart::fill(model, id);
            if model.playlists.find(id).is_some() {
                return vec![Effect::PlaylistFile(FileRequest::Export(id))];
            }
        }
        Message::Exported(Ok(None)) => {}
        Message::Exported(Ok(Some(path))) => {
            let said = format!("The playlist was saved to {}", path.display());
            model.playlists.tell(EXPORT_TITLE, false, said);
        }
        Message::Exported(Err(error)) => {
            let said = format!("The playlist could not be exported: {error}.");
            model.playlists.tell(EXPORT_TITLE, true, said);
        }
        Message::NoticeClosed => drop(model.playlists.notices.pop_front()),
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
    /// The editor of a playlist that fills itself, while it is open.
    pub(super) editor: Option<smart::Editor>,
    /// Those that fill themselves and may hold other songs by now than
    /// they were last filled with.
    behind: HashSet<i64>,
    /// How many times one was filled.
    fills: u64,
    /// What there is to tell of the playlist files read and written, the
    /// first first: each until it is closed.
    notices: VecDeque<Notice>,
    /// The playlists of files the library is asked to make, and the ticket
    /// the last of them was asked under.
    making: Vec<Making>,
    tickets: u64,
    /// The file the shown artwork is of, and the artwork once it is read.
    art_path: Option<PathBuf>,
    art: Option<SharedString>,
    art_request: u64,
}

impl State {
    /// What is told of a playlist file now.
    pub(super) fn notice(&self) -> Option<&Notice> {
        self.notices.front()
    }

    fn tell(&mut self, title: &'static str, failed: bool, said: String) {
        self.notices.push_back(Notice::plain(title, failed, said));
    }

    /// The library made the playlist it was asked for as `ticket`, or did
    /// not: only now is there one to tell of.
    pub(super) fn imported(&mut self, ticket: u64, made: Result<(), String>) {
        let Some(at) = self.making.iter().position(|making| making.ticket == ticket) else {
            return;
        };
        let Making { name, file, notice, .. } = self.making.remove(at);
        match made {
            Ok(()) => self.notices.extend(notice),
            Err(error) => {
                let said = format!(
                    "\u{201c}{name}\u{201d} could not be made of \u{201c}{file}\u{201d}: {error}."
                );
                self.tell(IMPORT_TITLE, true, said);
            }
        }
    }

    pub(super) fn list(&self) -> &[Playlist] {
        &self.list
    }

    /// Those that songs are put in by hand.
    pub(super) fn by_hand(&self) -> impl Iterator<Item = &Playlist> {
        self.list.iter().filter(|playlist| playlist.smart.is_none())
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
        let before = std::mem::replace(&mut self.list, list);
        self.loaded = true;
        // The library tells what fills one, not what it holds.
        self.behind.retain(|id| self.list.iter().any(|playlist| playlist.id == *id));
        for playlist in self.list.iter_mut().filter(|playlist| playlist.smart.is_some()) {
            let known = before.iter().find(|known| known.id == playlist.id);
            match known.filter(|known| known.smart == playlist.smart) {
                Some(known) => playlist.tracks.clone_from(&known.tracks),
                None => drop(self.behind.insert(playlist.id)),
            }
        }
        if made.is_some() {
            self.chosen = made;
        }
    }

    /// Those that fill themselves are behind where `changed` says so of
    /// what does.
    fn left_behind(&mut self, changed: impl Fn(&Smart) -> bool) {
        let behind = self.list.iter().filter(|playlist| {
            let smart = playlist.smart.as_ref().and_then(Kept::smart);
            smart.is_some_and(&changed)
        });
        self.behind.extend(behind.map(|playlist| playlist.id));
    }

    /// The library's tracks are others.
    pub(super) fn tracks_changed(&mut self) {
        self.left_behind(|_| true);
    }

    /// Something of `fields` changed of some tracks.
    pub(super) fn fields_changed(&mut self, fields: &[Field]) {
        self.left_behind(|smart| smart.follows(fields));
    }

    pub(super) fn day_passed(&mut self) {
        self.left_behind(Smart::follows_the_day);
    }

    /// Whether any fills itself with others the next day.
    pub(super) fn follow_the_day(&self) -> bool {
        let mut smart = self.list.iter().filter_map(|playlist| playlist.smart.as_ref()?.smart());
        smart.any(Smart::follows_the_day)
    }

    /// The one to be filled next: the one shown, then the others as they
    /// are listed. None when none is behind.
    pub(super) fn next_behind(&self) -> Option<i64> {
        let chosen = self.chosen().into_iter();
        let mut ids = chosen.chain(&self.list).map(|playlist| playlist.id);
        ids.find(|id| self.behind.contains(id))
    }

    /// Another number after each fill, while one is behind.
    pub(super) fn filling(&self) -> Option<u64> {
        self.next_behind().map(|_| self.fills)
    }

    /// Fills the playlist of `id`, where it is behind, with what it holds
    /// of `tracks` at `now`; whether it holds others than before.
    pub(super) fn fill(&mut self, id: i64, tracks: &[Track], now: Moment) -> bool {
        if !self.behind.remove(&id) {
            return false;
        }
        self.fills += 1;
        let Some(playlist) = self.list.iter_mut().find(|playlist| playlist.id == id) else {
            return false;
        };
        let Some(smart) = playlist.smart.as_ref().and_then(Kept::smart) else {
            return false;
        };
        let holds = smart.fill(tracks, now);
        let changed = holds != playlist.tracks;
        playlist.tracks = holds;
        changed
    }

    /// Whether the playlist of `id` fills itself, and says so: it takes no
    /// songs by hand, and none is taken out of it.
    pub(super) fn refuses(&mut self, id: i64) -> bool {
        let Some(playlist) = self.find(id).filter(|playlist| playlist.smart.is_some()) else {
            return false;
        };
        let said = format!(
            "\u{201c}{}\u{201d} fills itself by its rules: songs are not added to it or removed \
             from it by hand. Edit Rules in its menu changes what it holds.",
            playlist.name
        );
        self.tell(SMART_TITLE, true, said);
        true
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
    use crate::library::m3u::Why;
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

    fn missing(name: &str) -> Told {
        Told {
            name: name.to_owned(),
            path: format!("{name}.mp3"),
            why: Why::Missing,
        }
    }

    /// The library answers that it made the playlist of `ticket`, or not.
    fn answer(app: &mut Model, ticket: u64, made: Result<(), String>) {
        let event = LibraryEvent::PlaylistImported { ticket, made };
        let _ = app_update(app, AppMessage::LibraryEvent(event));
    }

    fn said(app: &Model) -> Option<&str> {
        app.playlists.notice().map(|notice| notice.said.as_str())
    }

    /// A file of `songs` songs, tracks 2 and 1 and one that is missing.
    fn road(songs: usize) -> Imported {
        Imported {
            name: "Road".to_owned(),
            songs,
            tracks: vec![2, 1],
            unmatched: 1,
            told: vec![missing("Gone")],
            ..Imported::default()
        }
    }

    #[test]
    fn a_playlist_file_makes_a_playlist_and_what_it_lacks_is_told() {
        let mut app = app();
        assert_eq!(
            press(&mut app, Message::ImportPressed),
            [Effect::PlaylistFile(FileRequest::Import)]
        );
        let made = |ticket| {
            [Effect::Library(LibraryCommand::ImportPlaylist {
                ticket,
                name: "Road".to_owned(),
                tracks: vec![2, 1],
            })]
        };
        // All of it found: the playlist says it.
        let whole = Imported {
            songs: 2,
            unmatched: 0,
            told: Vec::new(),
            ..road(2)
        };
        assert_eq!(press(&mut app, imported(Ok(whole.clone()))), made(1));
        answer(&mut app, 1, Ok(()));
        assert_eq!(said(&app), None);

        let read = Imported {
            repeats: 1,
            unmatched: 2,
            told: vec![missing("Gone"), missing("Lost")],
            ..road(5)
        };
        assert_eq!(press(&mut app, imported(Ok(read.clone()))), made(2));
        answer(&mut app, 2, Ok(()));
        let notice = app.playlists.notice().unwrap();
        assert!(!notice.failed);
        assert_eq!(notice.told[..], read.told[..]);
        assert_eq!(
            notice.said,
            "\u{201c}Road\u{201d} was made with 2 of the 5 songs in \u{201c}mix.m3u\u{201d}. \
             2 songs were not found in the library. 1 repeat was dropped."
        );
        let _ = press(&mut app, Message::NoticeClosed);
        assert_eq!(said(&app), None);

        // Every song found, one of them by a guess: that is told.
        let guessed = Imported { guesses: 1, ..whole };
        let _ = press(&mut app, imported(Ok(guessed)));
        answer(&mut app, 3, Ok(()));
        assert!(said(&app).unwrap().contains("1 song is a guess"));
    }

    #[test]
    fn a_playlist_is_told_made_once_it_was_and_a_failure_says_it_was_not() {
        let mut app = app();
        let _ = press(&mut app, imported(Ok(road(3))));
        assert_eq!(said(&app), None);
        answer(&mut app, 1, Err("the disk is full".to_owned()));
        assert_eq!(
            said(&app),
            Some("\u{201c}Road\u{201d} could not be made of \u{201c}mix.m3u\u{201d}: the disk is full.")
        );
        assert!(app.playlists.notice().unwrap().failed);
    }

    #[test]
    fn what_is_told_of_one_file_waits_until_that_of_the_one_before_is_closed() {
        let mut app = app();
        let _ = press(&mut app, imported(Ok(road(3))));
        let _ = press(&mut app, imported(Ok(road(4))));
        let whole = Imported {
            unmatched: 0,
            told: Vec::new(),
            ..road(2)
        };
        let _ = press(&mut app, imported(Ok(whole)));
        for ticket in [1, 2, 3] {
            answer(&mut app, ticket, Ok(()));
        }
        assert!(said(&app).unwrap().contains("of the 3 songs"));
        let _ = press(&mut app, Message::NoticeClosed);
        assert!(said(&app).unwrap().contains("of the 4 songs"));
        let _ = press(&mut app, Message::NoticeClosed);
        assert_eq!(said(&app), None);
    }

    #[test]
    fn a_file_with_nothing_of_the_library_makes_no_playlist_and_says_so() {
        let mut app = app();
        let read = Imported {
            tracks: Vec::new(),
            unmatched: 2,
            told: vec![missing("Gone"), missing("Lost")],
            ..road(2)
        };
        assert!(press(&mut app, imported(Ok(read))).is_empty());
        let notice = app.playlists.notice().unwrap();
        assert!(notice.failed && notice.told.len() == 2);
        assert_eq!(
            notice.said,
            "No playlist was made: none of the 2 songs in \u{201c}mix.m3u\u{201d} were found in the library."
        );
        let _ = press(&mut app, Message::NoticeClosed);

        assert!(press(&mut app, imported(Ok(Imported::default()))).is_empty());
        assert!(said(&app).unwrap().ends_with("names no songs."));
        let _ = press(&mut app, Message::NoticeClosed);
        assert!(press(&mut app, imported(Err("it is not a file".to_owned()))).is_empty());
        assert!(said(&app).unwrap().ends_with("could not be imported: it is not a file."));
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
        assert_eq!(said(&app), None);
        let _ = press(&mut app, Message::Exported(Ok(Some("/Download/Mix.m3u8".into()))));
        assert!(app.playlists.notice().is_some_and(|notice| {
            !notice.failed && notice.said.ends_with("Mix.m3u8")
        }));
        let _ = press(&mut app, Message::NoticeClosed);
        let _ = press(&mut app, Message::Exported(Err("the disk is full".to_owned())));
        assert!(app.playlists.notice().is_some_and(|notice| notice.failed));
    }

    fn playlist(id: i64, name: &str, tracks: &[i64]) -> Playlist {
        Playlist {
            id,
            name: name.to_owned(),
            tracks: tracks.to_vec(),
            smart: None,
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
