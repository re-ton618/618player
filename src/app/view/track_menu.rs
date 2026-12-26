//! The menu of a song, wherever a row shows one: a listing, and the
//! queue. The secondary button opens it, a held finger on a phone. Opened
//! on one of the selected songs it is about them all.

use std::rc::Rc;

use nsh_base::theme;
use nsh_core::prelude::*;

use super::columns;
use crate::app::keybinds::Action;
use crate::app::listing::Listing;
use crate::app::selection::{self, over_the_window, About, Item, Of};
use crate::app::store::Store;
use crate::app::{musicbrainz, opinions, room, tag_editor, Layout, Message, Model};
use crate::library::Rating;
use crate::ui::{
    menu_choice, menu_divider, menu_line, menu_row, menu_submenu, menu_submenu_showing,
    subject_menu, Icon, MenuRows, SHOW_IN_FOLDER,
};

const MIXED_TEXT_SIZE: f32 = 11.0;

/// The row that shows the song that plays in the list in front, or in the
/// Library.
pub(in crate::app) const SHOW_IN_LIBRARY: &str = "Show in Library";

/// The menu about the song `subject` shows, or about every selected one
/// where that is one of them: it queues them, puts them in a playlist or
/// takes them out of the one listed, says what the user thinks of them,
/// goes to the album and the artists of one, shows a file in its folder,
/// edits tags or deletes files. It is about what was there when it opened,
/// whichever the row shows by the time one of its rows is chosen. A row for
/// which `item` has none has no menu.
pub(super) fn track_menu(
    subject: impl IntoElement,
    store: Store,
    item: impl Fn() -> Option<Item> + Copy + 'static,
) -> impl IntoElement {
    subject_menu(subject, move |menu| match item() {
        Some(item) => {
            let about = store.peek(|model| About::of(model, item));
            rows(menu, store, Some(item), &about)
        }
        None => menu,
    })
    .disabled(move || item().is_none())
}

/// The same menu about one song that no list shows, whatever is selected.
/// While that song plays, a row more shows what plays in the library:
/// another song, if that is what plays by the time the row is chosen.
pub(super) fn song_menu(
    subject: impl IntoElement,
    store: Store,
    song: impl Fn() -> Option<i64> + Copy + 'static,
) -> impl IntoElement {
    subject_menu(subject, move |menu| match song() {
        Some(song) => {
            let about = store.peek(|model| About::of_tracks(model, vec![song]));
            rows(menu, store, None, &about)
        }
        None => menu,
    })
    .disabled(move || song().is_none())
}

/// Sends what `message` makes of `songs` when it is run.
fn send(store: Store, songs: &Rc<[i64]>, message: fn(Vec<i64>) -> Message) -> impl Fn() + 'static {
    let songs = Rc::clone(songs);
    move || store.dispatch(message(songs.to_vec()))
}

/// `item` is the row the menu is about, where it is a list's.
fn rows(menu: MenuRows, store: Store, item: Option<Item>, about: &About) -> MenuRows {
    let one = about.songs.first().copied().filter(|_| about.rows == 1);
    // Out of one that fills itself no song is taken by hand.
    let in_playlist = matches!(item, Some(Item::Listed(Listing::Playlist, _)))
        && store.peek(|model| {
            model.playlists.chosen().is_some_and(|playlist| playlist.smart.is_none())
        });
    // Files that are gone, which the queue still names, can be thought of
    // and kept in a playlist, but not played or shown.
    let present = !about.files.is_empty();
    // On a phone, where nothing is held while a row is pressed.
    let selects = item.filter(|item| {
        Layout::current() == Layout::Mobile
            && one.is_some()
            && !store.peek(|model| model.selection.picking(item.place()))
    });
    let playing = item.is_none() && store.peek(room::library_track) == one;
    let mut places = Vec::new();
    if playing {
        let show = menu_row(SHOW_IN_LIBRARY, move || store.press(Action::ShowPlaying));
        places.push(show.into_element());
    }
    places.extend(go_to(store, about));
    places.extend(SHOW_IN_FOLDER.zip(one.filter(|_| present)).map(|(label, track)| {
        menu_row(label, move || store.dispatch(Message::ShowTrackInFolderPressed(track)))
            .into_element()
    }));

    menu.when(one.is_none(), |menu| {
        menu.child(menu_line(format!("{} songs", about.rows), "Selected"))
            .child(menu_divider())
    })
    .when(present, |menu| {
        let next = send(store, &about.playable, Message::PlayNextPressed);
        let last = send(store, &about.playable, Message::AddToQueuePressed);
        menu.child(menu_row("Play Next", next))
            .child(menu_row("Add to Queue", last))
            .child(menu_divider())
    })
    .child(add_to_playlist(store, about))
    .when(in_playlist, |menu| {
        let remove = send(store, &about.songs, Message::RemoveFromPlaylistPressed);
        menu.child(menu_row("Remove from Playlist", remove))
    })
    .child(menu_divider())
    .child(favourite(store, about))
    .child(rating(store, about))
    .when_some(selects, |menu, item| {
        menu.child(menu_divider()).child(menu_row("Select", move || {
            store.dispatch(Message::Selection(selection::Message::SelectPressed(item)))
        }))
    })
    .when(!places.is_empty(), |menu| {
        places.into_iter().fold(menu.child(menu_divider()), MenuRows::child)
    })
    // Not for a file that is gone or one a room put here, and not on a
    // phone, whose music this player cannot write.
    .when(!about.editable.is_empty(), |menu| {
        let edit = send(store, &about.editable, |tracks| match tracks[..] {
            [track] => Message::TagEditor(tag_editor::Message::TrackPressed(track)),
            _ => Message::Selection(selection::Message::EditTagsPressed(tracks)),
        });
        menu.when(one.is_none(), |menu| menu.child(menu_divider()))
            .child(menu_row("Edit Tags\u{2026}", edit))
            .when_some(one, |menu, track| {
                menu.child(menu_row("Look Up on MusicBrainz\u{2026}", move || {
                    let look = musicbrainz::Message::TrackPressed(track);
                    store.dispatch(Message::MusicBrainz(look))
                }))
            })
    })
    .when(present, |menu| delete(menu, store, about))
}

/// The rows that go to the pages of a song: its album's and its artists'.
/// Several artists are listed in a menu beside their row. None where
/// [`pages_of`] has no page to go to.
pub(in crate::app) fn go_to(store: Store, about: &About) -> Vec<AnyElement> {
    let (album, artists) = store.peek(|model| pages_of(model, about));
    let to_artist = |label: SharedString, key: SharedString| {
        menu_row(label, move || store.dispatch(Message::ArtistPressed(key.clone())))
    };
    let album = album.map(|album| {
        menu_row("Go to Album", move || store.dispatch(Message::AlbumPressed(album.clone())))
            .into_element()
    });
    let artist = match &artists[..] {
        [] => None,
        [(key, _)] => Some(to_artist("Go to Artist".into(), key.clone()).into_element()),
        _ => {
            let each = artists.into_iter().map(|(key, name)| to_artist(name, key));
            Some(menu_submenu("Go to Artist").children(each).into_element())
        }
    };
    album.into_iter().chain(artist).collect()
}

/// The album of the one song `about` is about, by its identity, and its
/// artists, by key and name, as the Artists tab has them. Without the one
/// whose page is in front, unless the mini player hides it; none of several
/// songs, nor of one whose file is gone, which no page lists.
fn pages_of(
    model: &Model,
    about: &About,
) -> (Option<SharedString>, Vec<(SharedString, SharedString)>) {
    let one = about.files.first().filter(|_| about.rows == 1);
    let Some(track) = one.and_then(|&id| model.track(id)) else {
        return (None, Vec::new());
    };
    let front = over_the_window(model).filter(|_| !model.mini.shows());
    let open_album = model.albums.opened().filter(|_| front == Some(Listing::Album));
    let open_artist = model.artists.opened().filter(|_| front == Some(Listing::Artist));
    let album = Some(track.album_identity())
        .filter(|album| !album.is_empty() && open_album.is_none_or(|open| open != album))
        .map(|album| album.to_owned().into());
    let artists = model
        .artists
        .credited_by(track)
        .into_iter()
        .filter(|(key, _)| open_artist.is_none_or(|open| open != key.as_str()))
        .map(|(key, name)| (key.into(), name.to_owned().into()))
        .collect();
    (album, artists)
}

/// Last and apart from all else, as it is the one that cannot be taken
/// back. Its label follows the choice in Settings.
#[cfg(not(target_os = "android"))]
fn delete(menu: MenuRows, store: Store, about: &About) -> MenuRows {
    let label = store.peek(|model| model.deletion).action(about.files.len());
    let delete = send(store, &about.files, Message::DeleteFilesPressed);
    menu.child(menu_divider()).child(menu_row(label, delete))
}

/// A phone deletes no files.
#[cfg(target_os = "android")]
fn delete(menu: MenuRows, _: Store, _: &About) -> MenuRows {
    menu
}

fn add_to_playlist(store: Store, about: &About) -> impl IntoElement {
    let playlists = store.select(|model| {
        model
            .playlists
            .by_hand()
            .map(|playlist| (playlist.id, SharedString::from(playlist.name.clone())))
            .collect::<Vec<_>>()
    });
    let songs = Rc::clone(&about.songs);
    menu_submenu("Add to Playlist")
        .child(menu_row(
            "New Playlist\u{2026}",
            send(store, &songs, Message::NewPlaylistPressed),
        ))
        .child(when(
            move || playlists.with(|list| !list.is_empty()),
            menu_divider,
        ))
        .child(each(
            playlists,
            |entry: &(i64, SharedString)| entry.clone(),
            move |entry, _| {
                let (playlist, name) = entry.get_untracked();
                let songs = Rc::clone(&songs);
                menu_row(name, move || {
                    store.dispatch(Message::AddToPlaylistPressed {
                        playlist,
                        tracks: songs.to_vec(),
                    })
                })
            },
        ))
}

/// The row that makes the songs favourites, or no longer once all of them
/// are: it ends with the favourites' mark while they are, and with a line
/// while only some are.
pub(in crate::app) fn favourite(store: Store, about: &About) -> impl IntoElement {
    let songs = Rc::clone(&about.songs);
    let favourites = about.favourites;
    let chosen = match favourites {
        Of::None => Some(false),
        Of::Some => None,
        Of::All => Some(true),
    };
    menu_choice("Favourite", Icon::Favourite, chosen, move || {
        store.dispatch(Message::Opinions(opinions::Message::FavouriteChosen {
            tracks: songs.to_vec(),
            favourite: favourites != Of::All,
        }))
    })
}

/// The row that ends with the songs' stars, or says that they differ, and
/// the menu beside it that gives them others, or none.
pub(in crate::app) fn rating(store: Store, about: &About) -> impl IntoElement {
    let shared = about.rating;
    let choice = |label: &'static str, rating: Option<Rating>| {
        let songs = Rc::clone(&about.songs);
        menu_choice(label, Icon::Check, Some(shared == Some(rating)), move || {
            store.dispatch(Message::Opinions(opinions::Message::RatingChosen {
                tracks: songs.to_vec(),
                rating,
            }))
        })
        .role(AccessibilityRole::MenuItemRadio)
    };
    let stars = Rating::ALL.map(|rating| {
        let label = match rating.stars() {
            1 => "1 Star",
            2 => "2 Stars",
            3 => "3 Stars",
            4 => "4 Stars",
            _ => "5 Stars",
        };
        choice(label, Some(rating)).into_element()
    });
    let given = match shared {
        Some(rating) => {
            columns::stars(move || rating, move || theme().muted_foreground).into_element()
        }
        None => text("Mixed")
            .text_size(px(MIXED_TEXT_SIZE))
            .text_color(move || theme().muted_foreground)
            .into_element(),
    };
    menu_submenu_showing("Rating", given)
        .children(stars)
        .child(menu_divider())
        .child(choice("No Rating", None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::artists::Credits;
    use crate::app::mini;
    use crate::app::selection::Press;
    use crate::app::update;
    use crate::library::{test_track, test_update, LibraryEvent, Track};

    /// A song of `album`, where it has one, by `artist`.
    fn song(id: i64, album: Option<&str>, artist: Option<&str>) -> Track {
        let mut track = test_track(id, format!("/music/{id}.flac").into(), album);
        let mut tags = test_update(id, "Song");
        tags.metadata.album = album.map(str::to_owned);
        tags.metadata.artist = artist.map(str::to_owned);
        track.apply(tags);
        track
    }

    fn app(tracks: Vec<Track>) -> Model {
        let mut app = Model::default();
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Loaded(tracks)));
        app
    }

    /// Whether the menu of the song goes to an album, and the keys of the
    /// artists it goes to.
    fn goes_to(app: &Model, id: i64) -> (bool, Vec<String>) {
        let (album, artists) = pages_of(app, &About::of_tracks(app, vec![id]));
        (album.is_some(), artists.iter().map(|(key, _)| key.to_string()).collect())
    }

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[test]
    fn a_song_goes_to_the_album_and_the_artist_its_tags_name_and_no_further() {
        let mut gone = song(4, Some("Blue"), Some("Ann"));
        gone.present = false;
        let app = app(vec![
            song(1, Some("Blue"), Some("Ann")),
            song(2, None, Some("Ann")),
            song(3, Some("Blue"), None),
            gone,
        ]);
        assert_eq!(goes_to(&app, 1), (true, keys(&["ann"])));
        assert_eq!(goes_to(&app, 2), (false, keys(&["ann"])));
        assert_eq!(goes_to(&app, 3), (true, keys(&[])));
        assert_eq!(goes_to(&app, 4), (false, keys(&[])));
        // What a room's host plays, which the library does not have.
        assert_eq!(goes_to(&app, 9), (false, keys(&[])));
    }

    #[test]
    fn the_artists_of_a_song_are_those_the_artists_tab_reads_its_credit_as() {
        let mut app = app(vec![
            song(1, None, Some("Ann feat. Bo & Cy")),
            song(2, None, Some("Ann; Bo & Cy")),
        ]);
        for (credits, first, second) in [
            (Credits::Tagged, &["ann feat. bo & cy"][..], &["ann", "bo & cy"][..]),
            (Credits::Featured, &["ann", "bo & cy"], &["ann", "bo & cy"]),
            (Credits::Every, &["ann", "bo", "cy"], &["ann", "bo", "cy"]),
        ] {
            app.artists.preferences.credits = credits;
            assert_eq!(goes_to(&app, 1).1, keys(first), "{credits:?}");
            assert_eq!(goes_to(&app, 2).1, keys(second), "{credits:?}");
        }
    }

    #[test]
    fn the_page_in_front_is_not_gone_to_and_one_under_it_is() {
        let mut app = app(vec![song(1, Some("Blue"), Some("Ann; Bo"))]);
        let (album, _) = pages_of(&app, &About::of_tracks(&app, vec![1]));
        let _ = update(&mut app, Message::AlbumPressed(album.unwrap()));
        assert_eq!(goes_to(&app, 1), (false, keys(&["ann", "bo"])));
        let _ = update(&mut app, Message::ArtistPressed("ann".into()));
        assert_eq!(goes_to(&app, 1), (true, keys(&["bo"])));
        // The mini player hides them both.
        let _ = update(&mut app, Message::Mini(mini::Message::Toggled));
        assert_eq!(goes_to(&app, 1), (true, keys(&["ann", "bo"])));
    }

    #[test]
    fn several_selected_songs_go_nowhere() {
        let mut app = app(vec![
            song(1, Some("Blue"), Some("Ann")),
            song(2, Some("Blue"), Some("Ann")),
        ]);
        let item = |id| Item::Listed(Listing::Library, id);
        for id in [1, 2] {
            let press = selection::Message::Pressed(item(id), Press::Toggle);
            let _ = update(&mut app, Message::Selection(press));
        }
        assert_eq!(pages_of(&app, &About::of(&app, item(1))), (None, Vec::new()));
    }
}
