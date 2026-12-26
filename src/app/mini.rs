//! The mini player: a small window of its own that takes the place of the
//! full one, which is hidden meanwhile and not closed. Its tabs, its panes
//! and what was typed in it are so as they were once it is back. The app
//! always starts in the full window: which one shows is not saved.

use nsh_core::element::desktop::current_window;
use nsh_core::prelude::*;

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

/// Hides the full window, whose content calls this, while the mini player
/// shows.
pub(super) fn hide_full_window(store: Store) {
    let window = current_window();
    let shows = store.select(|model| model.mini.shows());
    effect(move || if shows.get() { window.hide() } else { window.show() });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Message as AppMessage, leaving, update as update_app};

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        update_app(app, AppMessage::Mini(message))
    }

    #[test]
    fn the_same_message_goes_there_and_back() {
        let mut app = Model::default();
        for shows in [true, false] {
            assert!(send(&mut app, Message::Toggled).is_empty());
            assert_eq!(app.mini.shows(), shows);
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
}
