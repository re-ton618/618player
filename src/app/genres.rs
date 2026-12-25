//! The Genres tab: every genre the library's tracks are tagged with, as a
//! grid of covers, and the one of them that is open over the window with
//! every song of it. A song of several genres is in each of them, and the
//! songs of none are together in a tile of their own, the last. The grid
//! and the open genre are shown as the user chose for the Artists tab's
//! ([`artists::Preferences`]).

use std::collections::HashMap;

use nsh_core::prelude::SharedString;

use super::artists::{self, Credited, Summary, Tile, commonest, sort_songs, tiles};
use super::listing::Listing;
use super::{Effect, Model, tabs};
use crate::library::Track;
use crate::library::rules::Field;

/// What names the songs of no genre: what no genre is called.
const UNTAGGED: &str = "";
const UNTAGGED_NAME: &str = "No genre";

/// A genre is named by its key: its name, lowercased ([`Tile::key`]).
#[derive(Debug, Clone)]
pub(super) enum Message {
    /// Opens the genre over the window.
    Pressed(SharedString),
    Closed,
    /// Plays the genre's songs from the first, as the queue.
    PlayPressed(SharedString),
    /// Queues them right after the current track, or at the end.
    QueuePressed { genre: SharedString, next: bool },
}

#[derive(Clone, Default)]
pub(super) struct State {
    /// The genres the tab shows: those the search finds. None while they
    /// are behind.
    tiles: Vec<Tile>,
    /// The tiles are behind the tracks, the search or the order: they are
    /// made when the tab shows ([`sync`]).
    stale: bool,
    /// The genre that is open over the window, by its key.
    opened: Option<SharedString>,
    /// What the open genre's header tells, once it is worked out.
    summary: Option<Summary>,
    /// The summary is behind the tracks, or of another genre.
    stale_summary: bool,
}

impl State {
    pub(super) fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub(super) fn opened(&self) -> Option<&SharedString> {
        self.opened.as_ref()
    }

    pub(super) fn summary(&self) -> Option<&Summary> {
        self.summary.as_ref()
    }

    /// The search or the order differs from what the tiles were made of.
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
        self.tiles = Vec::new();
    }

    /// The tracks differ from what the tiles and the summary were made of.
    pub(super) fn tracks_changed(&mut self) {
        self.mark_stale();
        self.stale_summary = self.opened.is_some();
    }

    /// Opens the genre `key` names; false when it already was.
    fn open(&mut self, key: SharedString) -> bool {
        if self.opened.as_ref() == Some(&key) {
            return false;
        }
        self.opened = Some(key);
        self.summary = None;
        self.stale_summary = true;
        true
    }

    /// Closes the open genre; false when none was.
    fn close(&mut self) -> bool {
        self.summary = None;
        self.stale_summary = false;
        self.opened.take().is_some()
    }

    /// Makes the tiles of the genres of the present tracks among `tracks`
    /// that `query` finds, by any of their songs, in `order`.
    fn list(&mut self, tracks: &[Track], query: &str, order: artists::Order) {
        self.tiles = tiles(Field::Genre, &grouped(tracks), tracks, query, order);
        // No genre is none to be in the order of the others.
        if let Some(at) = self.tiles.iter().position(|tile| tile.key == UNTAGGED) {
            self.tiles[at..].rotate_left(1);
        }
        self.stale = false;
    }

    /// Works out what the open genre's header tells, from `tracks`; one
    /// that no present track is of any longer closes. True when it closed.
    fn summarize(&mut self, tracks: &[Track]) -> bool {
        self.stale_summary = false;
        let Some(key) = &self.opened else {
            return false;
        };
        let mut name = None;
        let songs: Vec<&Track> = tracks
            .iter()
            .filter(|track| track.present)
            .filter(|track| match name_in(track, key) {
                Some(named) => {
                    name.get_or_insert(named);
                    true
                }
                None => false,
            })
            .collect();
        let Some(name) = name else {
            return self.close();
        };
        let about = commonest(songs.iter().flat_map(|track| track.artists()));
        self.summary = Some(Summary::of(name, about, &songs));
        false
    }
}

/// How `track` names the genre `key` names, when it is of it.
fn name_in<'t>(track: &'t Track, key: &str) -> Option<&'t str> {
    if key == UNTAGGED {
        return track.genres().next().is_none().then_some(UNTAGGED_NAME);
    }
    track.genres().find(|genre| *genre == key || genre.to_lowercase() == key)
}

/// Whether `track` is of the genre `key` names.
pub(super) fn is_of(track: &Track, key: &str) -> bool {
    name_in(track, key).is_some()
}

/// Every genre of the present tracks among `tracks`, in the order they
/// first come.
fn grouped(tracks: &[Track]) -> Vec<Credited> {
    let mut found: Vec<Credited> = Vec::new();
    // A genre is put in lower case once for each way it is spelled, not
    // once for each song.
    let mut spelled: HashMap<&str, usize> = HashMap::new();
    let mut keys: HashMap<String, usize> = HashMap::new();
    for (position, track) in tracks.iter().enumerate() {
        if !track.present {
            continue;
        }
        let untagged = track.genres().next().is_none().then_some(UNTAGGED);
        for genre in track.genres().chain(untagged) {
            let at = *spelled.entry(genre).or_insert_with(|| {
                let key = genre.to_lowercase();
                *keys.entry(key.clone()).or_insert_with(|| {
                    found.push(Credited {
                        name: if key == UNTAGGED { UNTAGGED_NAME } else { genre }.to_owned(),
                        key,
                        positions: Vec::new(),
                    });
                    found.len() - 1
                })
            });
            // Named twice, the song is of it once.
            if found[at].positions.last() != Some(&position) {
                found[at].positions.push(position);
            }
        }
    }
    found
}

/// Where in the model's tracks the songs of the genre `key` names are, in
/// the order the user chose for an open artist's.
fn songs(model: &Model, key: &str) -> Vec<usize> {
    let mut positions: Vec<usize> = model
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| track.present && is_of(track, key))
        .map(|(at, _)| at)
        .collect();
    sort_songs(&mut positions, &model.tracks, model.artists.preferences.songs);
    positions
}

/// Where in the model's tracks the open genre's songs are, as it lists
/// them; none while none is open.
pub(super) fn rows(model: &Model) -> Vec<usize> {
    model.genres.opened().map_or_else(Vec::new, |key| songs(model, key))
}

/// Makes the tab's tiles when they are behind and it shows, and works out
/// again what the open genre tells of itself when that is behind; a genre
/// the library no longer has closes.
pub(super) fn sync(model: &mut Model) {
    let closed = model.genres.stale_summary && model.genres.summarize(&model.tracks);
    if model.genres.stale && model.tabs.shows(tabs::Kind::Genres) {
        let order = model.artists.preferences.order;
        model.genres.list(&model.tracks, &model.search_query, order);
    }
    if closed {
        model.mark_stale(Listing::Genre);
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let listed = |model: &Model, key: &str| -> Vec<i64> {
        songs(model, key).into_iter().map(|at| model.tracks[at].id).collect()
    };
    match message {
        Message::Pressed(genre) => {
            if model.genres.open(genre) {
                model.mark_stale(Listing::Genre);
                return vec![Effect::ScrollToTop(Listing::Genre)];
            }
        }
        Message::Closed => {
            if model.genres.close() {
                model.mark_stale(Listing::Genre);
            }
        }
        Message::PlayPressed(genre) => {
            let listed = listed(model, &genre);
            if let Some(&first) = listed.first() {
                return model.play_listed(listed, first);
            }
        }
        Message::QueuePressed { genre, next } => {
            let listed = listed(model, &genre);
            model.enqueue(listed, next);
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::artists::Order;
    use crate::app::{Message as AppMessage, update as update_app};
    use crate::library::{LibraryEvent, test_track, test_update};

    /// Song `id` by `artist`, tagged with `genre` (none when empty).
    fn song(id: i64, artist: &str, genre: &str) -> Track {
        let path = PathBuf::from(format!("/music/{artist}/{id}.flac"));
        let mut track = test_track(id, path, None);
        track.modified_ns = id;
        let mut update = test_update(id, &format!("Song {id}"));
        update.metadata.artist = Some(artist.to_owned());
        update.metadata.genre = Some(genre.to_owned()).filter(|genre| !genre.is_empty());
        track.apply(update);
        track
    }

    /// Two songs of Rock, one of them of Ambient too and one written in
    /// small letters; one of Électro; and two of no genre.
    fn app() -> Model {
        let tracks = vec![
            song(1, "Ann", "Rock; Ambient"),
            song(2, "Bo; Ann", "rock"),
            song(3, "Cy", "Électro"),
            song(4, "Di", ""),
            song(5, "Ann", ""),
        ];
        let mut app = Model::default();
        let _ = update_app(&mut app, AppMessage::LibraryEvent(LibraryEvent::Loaded(tracks)));
        let _ = update_app(
            &mut app,
            AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Genres)),
        );
        app
    }

    fn names(app: &Model) -> Vec<String> {
        app.genres.tiles().iter().map(|tile| tile.name.to_string()).collect()
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::Genres(message))
    }

    fn queued(app: &Model) -> Vec<i64> {
        app.queue.entries().iter().map(|entry| entry.track_id).collect()
    }

    #[test]
    fn a_song_is_in_each_of_its_genres_and_those_of_none_are_the_last_tile() {
        let mut app = app();
        assert_eq!(names(&app), ["Ambient", "Rock", "Électro", "No genre"]);
        assert_eq!(app.genres.tiles()[1].detail, "2 songs");
        // In any order: as many songs are of Rock as of none.
        for order in Order::ALL {
            let _ = update_app(&mut app, AppMessage::ArtistOrderChosen(order));
            assert_eq!(names(&app).last().unwrap(), "No genre", "{order:?}");
        }
        assert_eq!(names(&app).len(), 4);
    }

    #[test]
    fn the_search_finds_a_genre_by_its_name_or_by_a_song() {
        let mut app = app();
        let mut found = |typed: &str| {
            let _ = update_app(&mut app, AppMessage::SearchChanged(typed.to_owned()));
            names(&app)
        };
        assert_eq!(found("electro"), ["Électro"]);
        assert_eq!(found("ambient"), ["Ambient", "Rock"]);
        assert_eq!(found("song 4"), ["No genre"]);
        assert_eq!(found("no genre"), ["No genre"]);
        // A filter on the genre is of the tiles, one on a song of its songs.
        assert_eq!(found("genre:ambient"), ["Ambient"]);
        assert_eq!(found("artist:cy"), ["Électro"]);
        assert_eq!(found("-genre:rock"), ["Électro", "No genre"]);
        assert!(found("nothing").is_empty());
        assert_eq!(found("").len(), 4);
    }

    #[test]
    fn an_open_genre_lists_plays_and_queues_its_songs_and_closes_when_it_is_gone() {
        let mut app = app();
        let _ = send(&mut app, Message::Pressed("rock".into()));
        assert_eq!(app.rows(Listing::Genre).len(), 2);
        let summary = app.genres.summary().expect("the genre is open");
        assert_eq!((summary.name.as_str(), summary.songs), ("Rock", 2));
        assert_eq!(summary.about, "Ann, Bo");

        // A press on a song plays it with the genre as the queue.
        let _ = update_app(&mut app, AppMessage::TrackPressed(Listing::Genre, 2));
        assert_eq!(queued(&app), [1, 2]);
        let _ = send(&mut app, Message::QueuePressed { genre: UNTAGGED.into(), next: false });
        assert_eq!(queued(&app), [1, 2, 4, 5]);
        let _ = send(&mut app, Message::PlayPressed("électro".into()));
        assert_eq!(queued(&app), [3]);

        let _ = send(&mut app, Message::Pressed(UNTAGGED.into()));
        assert_eq!(app.genres.summary().unwrap().name, UNTAGGED_NAME);
        assert_eq!(app.rows(Listing::Genre).len(), 2);

        // Its last songs are tagged: it closes, and they are of theirs.
        let tagged = vec![song(4, "Di", "Rock"), song(5, "Ann", "Jazz")];
        let changed = LibraryEvent::MetadataBatch(tagged);
        let _ = update_app(&mut app, AppMessage::LibraryEvent(changed));
        let _ = update_app(&mut app, AppMessage::LibraryEvent(LibraryEvent::Complete));
        assert!(app.genres.opened().is_none());
        assert!(app.rows(Listing::Genre).is_empty());
        assert_eq!(names(&app), ["Ambient", "Jazz", "Rock", "Électro"]);
    }
}
