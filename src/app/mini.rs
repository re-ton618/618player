//! The mini player: a small window of its own that takes the place of the
//! full one, which is hidden meanwhile and not closed. Its tabs, its panes
//! and what was typed in it are so as they were once it is back. The app
//! always starts in the full window: which one shows is not saved.
//!
//! What the user chose of it is kept beside the workspace as a few lines of
//! text; a line this version does not know is passed over, and one that is
//! missing is the default.

use std::fs;
use std::mem::replace;
use std::path::{Path, PathBuf};

use nsh_core::element::desktop::current_window;
use nsh_core::prelude::*;

use super::lists::Column;
use super::store::Store;
use super::{Effect, Model};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-mini-v1";

/// How large the mini player's text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TextSize {
    /// As the full window's.
    #[default]
    Small,
    Normal,
}

impl TextSize {
    /// Every size, in the order Settings offers them.
    pub(super) const ALL: [Self; 2] = [Self::Small, Self::Normal];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Normal => "Normal",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Normal => "normal",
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
    pub(super) const OFFERED: [Column; 6] = [
        Column::Album,
        Column::Time,
        Column::Year,
        Column::Plays,
        Column::Favourite,
        Column::Rating,
    ];

    fn toggle(&mut self, column: Column) {
        self.columns = Self::OFFERED
            .into_iter()
            .filter(|offered| self.columns.contains(offered) != (*offered == column))
            .collect();
    }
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
    pub(super) preferences: Preferences,
    shows: bool,
}

impl State {
    pub(super) fn restored() -> Self {
        Self {
            preferences: saved(),
            ..Self::default()
        }
    }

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
    TextChosen(TextSize),
    ListChosen(bool),
    /// The column, of [`Preferences::OFFERED`], is to show or to go.
    ColumnToggled(Column),
    CoversToggled,
    OnTopChosen(bool),
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let State { preferences, shows } = &mut model.mini;
    let changed = match message {
        Message::Toggled => {
            *shows = !*shows;
            false
        }
        Message::WindowClosed => {
            *shows = false;
            false
        }
        Message::TextChosen(text) => replace(&mut preferences.text, text) != text,
        Message::ListChosen(list) => replace(&mut preferences.list, list) != list,
        Message::ColumnToggled(column) => {
            preferences.toggle(column);
            true
        }
        Message::CoversToggled => {
            preferences.covers = !preferences.covers;
            true
        }
        Message::OnTopChosen(on_top) => replace(&mut preferences.on_top, on_top) != on_top,
    };
    if changed {
        vec![Effect::SaveMiniPreferences(preferences.clone())]
    } else {
        Vec::new()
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

/// What the user chose last, or the defaults.
pub(super) fn saved() -> Preferences {
    match load_from(&choice_path()) {
        Ok(preferences) => preferences.unwrap_or_default(),
        Err(error) => {
            eprintln!("Mini player preferences restore failed: {error}");
            Preferences::default()
        }
    }
}

/// Keeps `preferences` for the next launch.
pub(super) fn save(preferences: &Preferences) {
    if let Err(error) = save_to(&choice_path(), preferences) {
        eprintln!("Mini player preferences save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/mini-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Preferences>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Preferences> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown mini player header".into());
    }
    let is_on = |value| match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("unknown mini player choice"),
    };
    let mut preferences = Preferences::default();
    for line in lines {
        match line.split_once('=') {
            Some(("text", value)) => {
                preferences.text = TextSize::ALL
                    .into_iter()
                    .find(|text| text.slug() == value)
                    .ok_or("unknown mini player text size")?;
            }
            Some(("list", value)) => preferences.list = is_on(value)?,
            // A column this version does not offer is passed over, as a
            // line is.
            Some(("columns", value)) => {
                preferences.columns = Preferences::OFFERED
                    .into_iter()
                    .filter(|column| value.split(',').any(|slug| slug == column.slug()))
                    .collect();
            }
            Some(("covers", value)) => preferences.covers = is_on(value)?,
            Some(("on-top", value)) => preferences.on_top = is_on(value)?,
            _ => {}
        }
    }
    Ok(preferences)
}

fn format(preferences: &Preferences) -> String {
    let word = |on| if on { "on" } else { "off" };
    let columns: Vec<_> = preferences.columns.iter().map(|column| column.slug()).collect();
    format!(
        "{HEADER}\ntext={}\nlist={}\ncolumns={}\ncovers={}\non-top={}\n",
        preferences.text.slug(),
        word(preferences.list),
        columns.join(","),
        word(preferences.covers),
        word(preferences.on_top),
    )
}

fn save_to(path: &Path, preferences: &Preferences) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format(preferences))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::app::playback::Transport;
    use crate::app::{Listing, Message as AppMessage, leaving, tab_store, tabs, update as update_app};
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

    #[test]
    fn the_choices_round_trip_and_a_new_file_is_the_defaults() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/mini.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(parse(&format!("{HEADER}\n")).unwrap(), Preferences::default());

        let turned = Preferences {
            text: TextSize::Normal,
            list: false,
            columns: Preferences::OFFERED.to_vec(),
            covers: true,
            on_top: false,
        };
        for preferences in [Preferences::default(), turned] {
            save_to(&path, &preferences).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(preferences));
        }
    }

    #[test]
    fn unknown_lines_and_columns_are_passed_over_and_unknown_choices_are_not() {
        let read = parse(&format!("{HEADER}\nlater=thing\ncolumns=rating,mood,genre,album,album\n"));
        assert_eq!(
            read.unwrap(),
            Preferences {
                columns: vec![Column::Album, Column::Rating],
                ..Preferences::default()
            }
        );
        for bad in ["text=huge", "list=maybe", "covers=", "on-top=1"] {
            assert!(parse(&format!("{HEADER}\n{bad}\n")).is_err(), "accepted {bad:?}");
        }
        assert!(parse("618player-mini-v9\nlist=off\n").is_err());
    }

    #[test]
    fn a_choice_is_saved_once_and_columns_keep_their_order_however_they_are_turned_on() {
        let mut app = Model::default();
        for column in [Column::Rating, Column::Album, Column::Year] {
            let _ = send(&mut app, Message::ColumnToggled(column));
        }
        let effects = send(&mut app, Message::ColumnToggled(Column::Year));
        let columns = vec![Column::Album, Column::Rating];
        assert_eq!(app.mini.preferences.columns, columns);
        let expected = Preferences {
            columns,
            ..Preferences::default()
        };
        assert_eq!(effects, [Effect::SaveMiniPreferences(expected)]);
        let _ = send(&mut app, Message::CoversToggled);

        for message in [
            Message::TextChosen(TextSize::Normal),
            Message::ListChosen(false),
            Message::OnTopChosen(false),
        ] {
            let effects = send(&mut app, message.clone());
            assert_eq!(effects, [Effect::SaveMiniPreferences(app.mini.preferences.clone())]);
            assert!(send(&mut app, message).is_empty());
        }
        let chosen = Preferences {
            text: TextSize::Normal,
            list: false,
            columns: vec![Column::Album, Column::Rating],
            covers: true,
            on_top: false,
        };
        assert_eq!(app.mini.preferences, chosen);
    }
}
