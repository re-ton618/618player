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

/// What is open over the full window and asks nothing, as far as it tells
/// that something was opened there since.
#[derive(Clone, Copy)]
pub(super) struct OverFull {
    /// An editor, a prompt or a notice is.
    panel: bool,
    /// How high the pages of albums and artists are, which each press that
    /// goes to one changes, also to one that is open.
    pages: [u32; Listing::COUNT],
}

impl OverFull {
    pub(super) fn of(model: &Model) -> Self {
        let playlists = &model.playlists;
        let panel = model.tag_editor.editor().is_some()
            || model.musicbrainz.look().is_some()
            || playlists.prompt.is_some()
            || playlists.editor.is_some()
            || playlists.notice().is_some();
        Self { panel, pages: model.layers }
    }
}

/// After any message: what was opened over the full window since `before`
/// brings that back. What was open there when the mini player came stays as
/// it is, and is there once the full window is.
pub(super) fn sync(model: &mut Model, before: OverFull) {
    let now = OverFull::of(model);
    if (now.panel && !before.panel) || now.pages != before.pages {
        model.mini.shows = false;
    }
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
    use crate::app::{
        Message as AppMessage, leaving, musicbrainz, playlists, smart, tab_store, tabs, tag_editor,
        update as update_app,
    };
    use crate::library::test_track;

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

    /// An app of one song of an album in its mini player.
    fn in_mini() -> Model {
        let mut app = Model::default();
        let _ = app.set_tracks(vec![test_track(1, PathBuf::from("/music/1.flac"), Some("Blue"))]);
        app.sync_listings();
        let _ = send(&mut app, Message::Toggled);
        app
    }

    #[test]
    fn what_opens_over_the_full_window_brings_it_back() {
        let blue = in_mini().tracks[0].album_identity().to_owned();
        for asked_for in [
            AppMessage::TagEditor(tag_editor::Message::TrackPressed(1)),
            AppMessage::MusicBrainz(musicbrainz::Message::TrackPressed(1)),
            AppMessage::NewPlaylistPressed(vec![1]),
            AppMessage::Smart(smart::Message::NewPressed),
            AppMessage::Playlists(playlists::Message::Exported(Err("No room.".to_owned()))),
            AppMessage::AlbumPressed(blue.into()),
            AppMessage::ArtistPressed("ann".into()),
        ] {
            let mut app = in_mini();
            let _ = update_app(&mut app, asked_for.clone());
            assert!(!app.mini.shows(), "{asked_for:?}");
            // It is no reason to come back a second time.
            let _ = send(&mut app, Message::Toggled);
            let _ = update_app(&mut app, AppMessage::PlayPausePressed);
            assert!(app.mini.shows(), "{asked_for:?}");
        }
    }

    #[test]
    fn a_page_that_was_open_stays_behind_the_mini_player_until_it_is_gone_to_again() {
        let mut app = in_mini();
        let blue = AppMessage::AlbumPressed(app.tracks[0].album_identity().to_owned().into());
        let _ = update_app(&mut app, blue.clone());
        let _ = send(&mut app, Message::Toggled);
        assert!(app.mini.shows() && app.albums.opened().is_some());
        let _ = update_app(&mut app, blue);
        assert!(!app.mini.shows());
        let _ = send(&mut app, Message::Toggled);
        let _ = update_app(&mut app, AppMessage::AlbumClosed);
        assert!(app.mini.shows());
    }

    #[test]
    fn a_question_is_asked_in_the_mini_player() {
        use crate::app::{links, room, room_shade, settle_rows};
        use crate::platform::room::friends::{Standing, Word};
        use crate::platform::room::{Command, Event, Heard, Invite, test_invite};

        let mut app = in_mini();
        let told = |app: &mut Model, heard| {
            update_app(app, AppMessage::Room(room::Message::Linked(Event { session: 1, heard })))
        };
        let answer = |app: &mut Model, yes| {
            settle_rows(app);
            let asked = room_shade::asked_in_mini(app).unwrap();
            update_app(app, AppMessage::Room(asked.answered(yes)))
        };
        let _ = update_app(&mut app, AppMessage::Room(room::Message::CreatePressed));
        let _ = told(&mut app, Heard::Opened(Ok(test_invite())));
        assert_eq!(room_shade::asked_in_mini(&app), None);
        let _ = told(&mut app, Heard::Asked {
            peer: 1,
            name: "Ada".to_owned(),
            sound: true,
            votes: true,
            hands: true,
            standing: Standing::default(),
        });
        assert_eq!(room_shade::asked_in_mini(&app).unwrap().title, "Ada asks to be let in");
        let effects = answer(&mut app, true);
        assert!(effects.contains(&Effect::Room(Command::Answer { peer: 1, accepted: true })));

        // In the room she wants to be trusted: another question about her.
        for (yes, word) in [(false, Word::No), (true, Word::Trust)] {
            assert_eq!(room_shade::asked_in_mini(&app), None);
            let standing = Standing { knows: true, wished: true, ..Standing::default() };
            let _ = told(&mut app, Heard::Trust { peer: 1, standing, news: None });
            assert_eq!(room_shade::asked_in_mini(&app).unwrap().title, "Trust Ada?");
            let effects = answer(&mut app, yes);
            assert!(effects.contains(&Effect::Room(Command::Trust { peer: 1, word })), "{effects:?}");
            let _ = told(&mut app, Heard::Trust { peer: 1, standing: Standing::default(), news: None });
        }

        let mut invite = test_invite().to_string();
        invite.pop();
        invite.push('1');
        let link = links::JoinLink::new(Invite::read(&invite).unwrap(), "Bo");
        let _ = update_app(&mut app, AppMessage::Links(links::Message::Opened(Ok(link))));
        assert!(app.links.asked().is_some());
        assert!(app.mini.shows());
    }
}
