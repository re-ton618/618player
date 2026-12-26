//! The way to the song that plays: the list in front of the user scrolls to
//! it, or the Library opens at it.

use super::listing::Listing;
use super::selection::{over_the_window, Place};
use super::tabs::{Kind, Message as TabMessage};
use super::{genres, mixes_tab, room, Effect, Message, Model};
use crate::library::Search;

/// Shows the song that plays in the list in front, or in the Library where
/// that list does not have it. A search that hides it is cleared, and what
/// is open over the window closes when it would hide the Library. Nothing
/// happens while nothing plays, or a song this library does not have, nor in
/// a mini player without its list.
pub(super) fn to_playing(model: &mut Model) -> Vec<Effect> {
    if model.mini.shows() && !model.mini.preferences.list {
        return Vec::new();
    }
    let playing = room::library_track(model);
    let Some((id, song)) = playing.and_then(|id| Some((id, model.playable(id)?))) else {
        return Vec::new();
    };

    // On a phone the playlists to choose from may show in place of the
    // chosen one's songs.
    let tab = model.tabs.in_front().filter(|&tab| {
        tab != Kind::Playlists || !model.tabs.stacked || model.pages.contains(&tab)
    });
    let front = match model.room.picking() {
        // The one list of the mini player, whatever the full window has.
        _ if model.mini.shows() => Some(Place::Listing(Listing::Library)),
        Some(room::Picking::Song) => Some(Place::Listing(Listing::Request)),
        Some(room::Picking::Playlist) => None,
        None => over_the_window(model)
            .map(Place::Listing)
            .or_else(|| tab.and_then(Place::of)),
    };
    let queued = model.queue.current().is_some_and(|entry| entry.track_id == id);
    if front == Some(Place::Queue) && queued {
        model.queue.show_current();
        return Vec::new();
    }
    let scroll = |model: &mut Model| match front {
        Some(Place::Listing(listing)) => scroll_to(model, listing, song),
        _ => None,
    };

    if let Some(effect) = scroll(model) {
        return vec![effect];
    }
    let (typed, cleared) = match front {
        Some(Place::Listing(Listing::Request)) => {
            let cleared = room::Message::PickSearched(String::new());
            (model.room.pick_query(), Message::Room(cleared))
        }
        _ => (model.search_query.as_str(), Message::SearchChanged(String::new())),
    };
    let mut effects = Vec::new();
    // What the search hides from the list in front it hides from the
    // Library too.
    if !Search::of(typed).finds(&model.tracks[song]) {
        effects = model.handle(cleared);
        if let Some(effect) = scroll(model) {
            effects.push(effect);
            return effects;
        }
    }
    for close in [
        Message::AlbumClosed,
        Message::ArtistClosed,
        Message::Genres(genres::Message::Closed),
        Message::Mixes(mixes_tab::Message::Closed),
        Message::Room(room::Message::PickClosed),
    ] {
        effects.extend(model.handle(close));
    }
    effects.extend(model.arranged_by_key(TabMessage::Open(Kind::Library)));
    effects.extend(scroll_to(model, Listing::Library, song));
    effects
}

/// Scrolls `listing` to the song at this place in the model's tracks; none
/// when it does not list it.
fn scroll_to(model: &mut Model, listing: Listing, song: usize) -> Option<Effect> {
    model.sync_listing(listing);
    row_of(model, listing, song).map(|row| Effect::ScrollToRow(listing, row))
}

/// The row of the library's list with the song that plays, where it has it.
pub(super) fn playing_row(model: &Model) -> Option<usize> {
    let song = model.playable(room::library_track(model)?)?;
    row_of(model, Listing::Library, song)
}

fn row_of(model: &Model, listing: Listing, song: usize) -> Option<usize> {
    let row = model.rows(listing).iter().position(|&listed| listed == song)?;
    Some(model.rows_above(listing) + row)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nsh_core::geometry::{px, Size};

    use super::*;
    use crate::app::keybinds::Action;
    use crate::app::{folders, mini, update};
    use crate::library::{
        test_library, Folder, LibraryEvent, Mix, Mixes, Moment, Playlist, Rule, Track,
    };

    const PLAYING: i64 = 173;

    fn told(app: &mut Model, event: LibraryEvent) {
        let _ = update(app, Message::LibraryEvent(event));
    }

    fn open(app: &mut Model, kind: Kind) {
        let _ = update(app, Message::Tabs(TabMessage::Open(kind)));
    }

    fn search(app: &mut Model, typed: &str) {
        let _ = update(app, Message::SearchChanged(typed.to_owned()));
    }

    fn jump(app: &mut Model) -> Vec<Effect> {
        let area = Size::new(px(1_000.0), px(800.0));
        update(app, Message::KeyPressed { action: Action::ShowPlaying, area })
    }

    /// The list `effects` scroll to a song last, and the song in that row.
    fn landed(app: &Model, effects: &[Effect]) -> Option<(Listing, i64)> {
        effects.iter().rev().find_map(|effect| match *effect {
            Effect::ScrollToRow(listing, row) => {
                Some((listing, app.listed_track(listing, row)?.id))
            }
            _ => None,
        })
    }

    fn playlist(tracks: &[i64]) -> LibraryEvent {
        LibraryEvent::Playlists(vec![Playlist {
            id: 1,
            name: "Mine".to_owned(),
            tracks: tracks.to_vec(),
            smart: None,
        }])
    }

    fn mix(tracks: &[i64]) -> LibraryEvent {
        let day = Moment { utc_ms: 0, offset_min: 0 }.local().date();
        let mix = Mix { rule: Rule::Calm, tracks: tracks.to_vec(), cover: Vec::new() };
        LibraryEvent::Mixes(Box::new(Mixes { day, mixes: vec![mix], awaited: Vec::new() }))
    }

    /// A library of `count` songs, each listened to once, of which
    /// [`PLAYING`] plays.
    fn app(count: usize) -> Model {
        let mut tracks = test_library(count);
        for track in &mut tracks {
            track.play_count = 1;
        }
        let mut app = Model::default();
        let folder = Folder { id: 1, path: "/music".into(), available: true };
        told(&mut app, LibraryEvent::Folders(vec![folder]));
        told(&mut app, LibraryEvent::Loaded(tracks));
        let _ = update(&mut app, Message::TrackPressed(Listing::Library, PLAYING));
        app
    }

    fn song(app: &Model, id: i64) -> &Track {
        app.track(id).unwrap()
    }

    fn open_folder_of(app: &mut Model, id: i64) {
        let folder: &Path = song(app, id).path.parent().unwrap();
        let opened = folders::Message::Opened(Some(folder.into()));
        open(app, Kind::Folders);
        let _ = update(app, Message::Folders(opened));
    }

    #[test]
    fn the_tab_in_front_scrolls_to_the_song_and_a_search_that_hides_it_there_is_cleared() {
        let mut app = app(400);
        told(&mut app, playlist(&[9, 5, PLAYING, 7]));
        open_folder_of(&mut app, PLAYING);
        for (kind, listing) in [
            (Kind::Library, Listing::Library),
            (Kind::RecentlyAdded, Listing::RecentlyAdded),
            (Kind::MostPlayed, Listing::MostPlayed),
            (Kind::Playlists, Listing::Playlist),
            (Kind::Folders, Listing::Folder),
        ] {
            open(&mut app, kind);
            // One that finds the song stays.
            for (typed, left) in [("", ""), ("title 172", "title 172"), ("no such song", "")] {
                search(&mut app, typed);
                let effects = jump(&mut app);
                assert_eq!(landed(&app, &effects), Some((listing, PLAYING)), "{typed}");
                assert_eq!(app.search_query, left);
                assert_eq!(app.tabs.in_front(), Some(kind));
            }
        }
    }

    #[test]
    fn what_is_open_over_the_window_is_in_front_of_the_tabs_and_leaves_the_search() {
        let mut app = app(400);
        told(&mut app, mix(&[3, PLAYING]));
        // Of the lists behind these, not of them.
        search(&mut app, "no such song");
        let album = song(&app, PLAYING).album_identity().to_owned();
        let artist = song(&app, PLAYING).artist.as_ref().unwrap().to_lowercase();
        let genre = song(&app, PLAYING).genre.as_ref().unwrap().to_lowercase();
        for (listing, opened, closed) in [
            (Listing::Album, Message::AlbumPressed(album.into()), Message::AlbumClosed),
            (Listing::Artist, Message::ArtistPressed(artist.into()), Message::ArtistClosed),
            (
                Listing::Genre,
                Message::Genres(genres::Message::Pressed(genre.into())),
                Message::Genres(genres::Message::Closed),
            ),
            (
                Listing::Mix,
                Message::Mixes(mixes_tab::Message::Pressed(Rule::Calm)),
                Message::Mixes(mixes_tab::Message::Closed),
            ),
        ] {
            let _ = update(&mut app, opened);
            let effects = jump(&mut app);
            assert_eq!(landed(&app, &effects), Some((listing, PLAYING)));
            assert!(app.lists(listing));
            assert_eq!(app.search_query, "no such song");
            let _ = update(&mut app, closed);
        }
    }

    #[test]
    fn of_two_pages_over_the_window_the_one_on_top_is_in_front() {
        let mut app = app(400);
        let album = song(&app, PLAYING).album_identity().to_owned();
        let artist = song(&app, PLAYING).artist.as_ref().unwrap().to_lowercase();
        let album = || Message::AlbumPressed(album.clone().into());
        let artist = || Message::ArtistPressed(artist.clone().into());
        for (under, over, listing) in [
            (album(), artist(), Listing::Artist),
            (artist(), album(), Listing::Album),
        ] {
            let _ = update(&mut app, under);
            let _ = update(&mut app, over);
            let effects = jump(&mut app);
            assert_eq!(landed(&app, &effects), Some((listing, PLAYING)));
            let _ = update(&mut app, Message::AlbumClosed);
            let _ = update(&mut app, Message::ArtistClosed);
        }
    }

    #[test]
    fn a_list_without_the_song_gives_way_to_the_library_and_what_covers_that_closes() {
        let mut app = app(400);
        told(&mut app, playlist(&[1, 2]));
        told(&mut app, mix(&[1, 2]));
        open_folder_of(&mut app, 1);
        let album = song(&app, 1).album_identity().to_owned();
        let over = [
            None,
            Some(Message::AlbumPressed(album.into())),
            Some(Message::ArtistPressed("artist 0".into())),
            Some(Message::Genres(genres::Message::Pressed("genre 0".into()))),
            Some(Message::Mixes(mixes_tab::Message::Pressed(Rule::Calm))),
        ];
        for kind in [Kind::Playlists, Kind::Folders, Kind::Albums, Kind::Visualizer] {
            for over in &over {
                for (typed, left) in [("title 172", "title 172"), ("no such song", "")] {
                    let _ = update(&mut app, Message::Tabs(TabMessage::Close(Kind::Library)));
                    open(&mut app, kind);
                    search(&mut app, typed);
                    if let Some(over) = over {
                        let _ = update(&mut app, over.clone());
                    }
                    let effects = jump(&mut app);
                    let found = landed(&app, &effects);
                    assert_eq!(found, Some((Listing::Library, PLAYING)), "{kind} {over:?}");
                    assert_eq!(app.tabs.in_front(), Some(Kind::Library));
                    assert_eq!(app.search_query, left);
                    assert!(over_the_window(&app).is_none());
                }
            }
        }
    }

    #[test]
    fn the_mini_players_list_goes_to_the_song_and_leaves_the_full_window_as_it_was() {
        let mut app = app(400);
        open(&mut app, Kind::Queue);
        let album = song(&app, 1).album_identity().to_owned();
        let _ = update(&mut app, Message::AlbumPressed(album.into()));
        let made = app.queue.made();
        let _ = update(&mut app, Message::Mini(mini::Message::Toggled));
        for (typed, left) in [("", ""), ("title 172", "title 172"), ("no such song", "")] {
            search(&mut app, typed);
            // Where it opens is where the key goes, unless the search hides it.
            let opens_at = playing_row(&app);
            assert_eq!(opens_at.is_some(), typed == left, "{typed}");
            let effects = jump(&mut app);
            assert_eq!(landed(&app, &effects), Some((Listing::Library, PLAYING)), "{typed}");
            assert_eq!(app.search_query, left);
            if let Some(row) = opens_at {
                assert_eq!(effects, [Effect::ScrollToRow(Listing::Library, row)]);
            }
        }
        // Without the list there is nothing to show it in.
        search(&mut app, "no such song");
        let _ = update(&mut app, Message::Mini(mini::Message::ListChosen(false)));
        assert!(jump(&mut app).is_empty());
        assert_eq!(app.search_query, "no such song");

        assert!(app.albums.opened().is_some());
        assert_eq!(app.tabs.in_front(), Some(Kind::Queue));
        assert_eq!(app.queue.made(), made);
    }

    #[test]
    fn the_queue_goes_to_what_plays_as_it_does_for_another_queue() {
        let mut app = app(400);
        open(&mut app, Kind::Queue);
        let made = app.queue.made();
        assert!(jump(&mut app).is_empty());
        assert_ne!(app.queue.made(), made);
        assert_eq!(app.tabs.in_front(), Some(Kind::Queue));
    }

    #[test]
    fn a_phones_index_of_playlists_is_not_the_list_of_one() {
        let mut app = app(400);
        app.tabs = std::mem::take(&mut app.tabs).stacked();
        told(&mut app, playlist(&[1, PLAYING]));
        let mut jumped = |open| {
            let kind = Kind::Playlists;
            let _ = update(&mut app, Message::PageTurned { kind, open });
            let _ = update(&mut app, Message::Tabs(TabMessage::Open(kind)));
            let effects = jump(&mut app);
            landed(&app, &effects)
        };
        assert_eq!(jumped(true), Some((Listing::Playlist, PLAYING)));
        assert_eq!(jumped(false), Some((Listing::Library, PLAYING)));
    }

    #[test]
    fn nothing_happens_while_nothing_plays_or_its_file_is_gone() {
        let mut app = Model::default();
        told(&mut app, LibraryEvent::Loaded(test_library(20)));
        search(&mut app, "no such song");
        assert!(jump(&mut app).is_empty());

        let _ = update(&mut app, Message::TrackPressed(Listing::Library, 20));
        let _ = update(&mut app, Message::PlayPausePressed);
        let mut gone = song(&app, 20).clone();
        gone.present = false;
        told(&mut app, LibraryEvent::Changed(vec![gone]));
        assert!(jump(&mut app).is_empty());
        assert_eq!(app.search_query, "no such song");
    }

    #[test]
    fn a_library_of_10_000_songs_opens_at_the_right_row() {
        let mut app = app(10_000);
        for playing in [1, 7_431, 10_000] {
            let _ = update(&mut app, Message::TrackPressed(Listing::Library, playing));
            open(&mut app, Kind::Settings);
            search(&mut app, "no such song");
            let effects = jump(&mut app);
            assert_eq!(landed(&app, &effects), Some((Listing::Library, playing)));
        }
    }
}
