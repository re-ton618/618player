//! The mini player: a small window of its own that takes the place of the
//! full one, which is hidden meanwhile and not closed. Its tabs, its panes
//! and what was typed in it are so as they were once it is back. The app
//! always starts in the full window: which one shows is not saved.

use nsh_core::element::desktop::current_window;
use nsh_core::prelude::*;

use super::listing::Listing;
use super::lists::Column;
use super::store::Store;
use super::{Effect, Model};

/// How large the mini player's text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub(super) enum TextSize {
    /// As the full window's.
    #[default]
    Small,
    Normal,
}

impl TextSize {
    /// How large text is beside the full window's.
    pub(super) fn scale(self) -> f32 {
        match self {
            Self::Small => 1.0,
            Self::Normal => 7.0 / 6.0,
        }
    }
}

/// What of the mini player is the user's choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Preferences {
    pub(super) text: TextSize,
    /// The list shows under the progress.
    pub(super) list: bool,
    /// What a row of the list tells beside the title and the artist, of
    /// [`Self::OFFERED`] and in its order.
    pub(super) columns: Vec<Column>,
    /// A row starts with its song's cover.
    pub(super) covers: bool,
    /// It stays over the other windows, where a window may (Windows).
    pub(super) on_top: bool,
}

impl Preferences {
    /// The columns that can be turned on, in the order they show in.
    #[allow(dead_code)]
    pub(super) const OFFERED: [Column; 6] = [
        Column::Album,
        Column::Time,
        Column::Year,
        Column::Plays,
        Column::Favourite,
        Column::Rating,
    ];
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            text: TextSize::Small,
            list: true,
            columns: Vec::new(),
            covers: false,
            on_top: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    #[allow(dead_code)]
    pub(super) preferences: Preferences,
    shows: bool,
}

impl State {
    /// Whether it shows in place of the full window.
    pub(super) fn shows(&self) -> bool {
        self.shows
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    /// The other of the two windows is to show.
    Toggled,
    /// The app's window closed, whichever of the two it was: the one the
    /// app may open again is the full one.
    WindowClosed,
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    model.mini.shows = match message {
        Message::Toggled => !model.mini.shows,
        Message::WindowClosed => false,
    };
    Vec::new()
}

/// The row of the library's list that has the song that plays.
pub(super) fn playing_row(model: &Model) -> Option<usize> {
    let playing = model.current_position()?;
    model.rows(Listing::Library).iter().position(|&listed| listed == playing)
}

/// Hides the full window, whose content calls this as it opens, while the
/// mini player shows. It only ever opens with none.
pub(super) fn hide_full_window(store: Store) {
    let window = current_window();
    let shows = store.select(|model| model.mini.shows());
    let hidden = stored(false);
    effect(move || match (hidden.replace(shows.get()), shows.get()) {
        (false, true) => window.hide(),
        (true, false) => window.show(),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::playback::Transport;
    use crate::app::{Message as AppMessage, leaving, tab_store, tabs, update as update_app};
    use crate::library::{SortColumn, test_track};

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::Mini(message))
    }

    #[test]
    fn going_there_and_back_leaves_what_plays_the_tabs_and_the_search_as_they_were() {
        let mut app = Model::default();
        let tracks = (1..=3)
            .map(|id| test_track(id, PathBuf::from(format!("/music/{id}.flac")), None));
        let _ = app.set_tracks(tracks.collect());
        app.sync_listings();
        let _ = update_app(&mut app, AppMessage::TrackPressed(Listing::Library, 2));
        let _ = update_app(&mut app, AppMessage::Tabs(tabs::Message::Open(tabs::Kind::Stats)));
        let _ = update_app(&mut app, AppMessage::SearchChanged("typed".to_owned()));
        let layout = tab_store::text(&app.tabs);

        for shows in [true, false] {
            assert!(send(&mut app, Message::Toggled).is_empty());
            assert_eq!(app.mini.shows(), shows);
            assert_eq!(app.playback.transport(), Transport::Playing);
            assert_eq!(app.current_track().unwrap().id, 2);
            assert_eq!(tab_store::text(&app.tabs), layout);
            assert_eq!(app.search_query, "typed");
        }
    }

    #[test]
    fn the_list_opens_at_the_song_that_plays_as_the_library_is_sorted_and_searched() {
        let mut app = Model::default();
        let tracks = (1..=400)
            .map(|id| test_track(id, PathBuf::from(format!("/music/{id}.flac")), None));
        let _ = app.set_tracks(tracks.collect());
        app.sync_listings();
        assert_eq!(playing_row(&app), None);

        let _ = update_app(&mut app, AppMessage::TrackPressed(Listing::Library, 173));
        let _ = send(&mut app, Message::Toggled);
        for typed in ["", "Track 17"] {
            let _ = update_app(&mut app, AppMessage::SearchChanged(typed.to_owned()));
            for _ in 0..2 {
                let _ = update_app(&mut app, AppMessage::SortChanged(SortColumn::Title));
                let row = playing_row(&app).unwrap();
                assert_eq!(app.listed_track(Listing::Library, row).unwrap().id, 173);
            }
        }
        let _ = update_app(&mut app, AppMessage::SearchChanged("Track 2".to_owned()));
        assert_eq!(playing_row(&app), None);
    }

    #[test]
    fn an_app_launched_again_after_its_mini_player_closed_has_the_full_window() {
        let mut app = Model::default();
        let _ = send(&mut app, Message::Toggled);
        // A launch while it shows leaves it.
        let _ = update_app(&mut app, AppMessage::Leaving(leaving::Message::Launched));
        assert!(app.mini.shows());

        let _ = send(&mut app, Message::WindowClosed);
        let _ = update_app(&mut app, AppMessage::Leaving(leaving::Message::Launched));
        assert!(!app.mini.shows());
    }
}
