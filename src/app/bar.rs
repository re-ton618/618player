//! What the search at the top of the window offers as one types: the
//! filters a word may be the beginning of, the values of a filter, and,
//! after a `>`, the commands of the app. What is offered is worked out as
//! the text changes, and shows until it is taken, dismissed or no longer
//! fits.
//!
//! Commands never search: while one is typed the lists stay as they are,
//! and the search that was there is back once it ran.

use std::collections::HashMap;
use std::sync::Arc;

use nsh_core::geometry::{Points, Size};
use nsh_core::keymap::Keystroke;
use nsh_core::prelude::SharedString;

use super::keybinds::{Action, Section};
use super::settings_tab::Category;
use super::tabs::{Kind, Message as TabMessage};
use super::{Effect, Layout, Message as AppMessage, Model};
use crate::library::rules::Field;
use crate::library::{FILTERS, Search, Track, Typing, quoted, unfinished};
use crate::theme;

/// What makes the text a command.
const COMMAND: char = '>';
/// The values offered of a filter.
const MOST_VALUES: usize = 8;

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The next offer is to be the one Enter takes, or the one before.
    Stepped { forward: bool },
    /// The offer at this place was taken, the workspace laid out as large
    /// as `area`.
    Taken { at: usize, area: Size<Points> },
    /// The offers are to go; a command that was being typed, too.
    Dismissed,
}

/// Something the search offers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Offer {
    pub(super) label: SharedString,
    pub(super) note: Note,
    does: Does,
}

/// What is said of an offer, at its end.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Note {
    Says(SharedString),
    /// The keys that do the same.
    Keys(Option<Keystroke>),
}

#[derive(Debug, Clone, PartialEq)]
enum Does {
    /// The search is this text from then on.
    Type(String),
    Run(Command),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Command {
    Press(Action),
    Open(Kind),
    Settings(Category),
    Theme(theme::Id),
}

impl Offer {
    /// The tab it opens.
    pub(super) fn opens(&self) -> Option<Kind> {
        match self.does {
            Does::Run(Command::Open(kind)) => Some(kind),
            Does::Run(Command::Settings(_)) => Some(Kind::Settings),
            _ => None,
        }
    }

    fn types(label: impl Into<SharedString>, says: impl Into<SharedString>, text: String) -> Self {
        Self {
            label: label.into(),
            note: Note::Says(says.into()),
            does: Does::Type(text),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    /// The command being typed, its `>` before it.
    command: Option<String>,
    offers: Arc<[Offer]>,
    /// The offer Enter takes.
    at: Option<usize>,
}

impl State {
    pub(super) fn offers(&self) -> &Arc<[Offer]> {
        &self.offers
    }

    pub(super) fn at(&self) -> Option<usize> {
        self.at
    }

    /// Whether a command is being typed.
    pub(super) fn commands(&self) -> bool {
        self.command.is_some()
    }

    fn offer(&mut self, offers: Vec<Offer>, at: Option<usize>) {
        self.at = at.filter(|&at| at < offers.len());
        self.offers = offers.into();
    }
}

/// What the search field holds: the command that is typed, else what the
/// lists are searched for.
pub(super) fn text(model: &Model) -> &str {
    model.bar.command.as_deref().unwrap_or(&model.search_query)
}

/// `text` was typed into the search.
pub(super) fn typed(model: &mut Model, text: String) -> Vec<Effect> {
    if let Some(command) = text.trim_start().strip_prefix(COMMAND) {
        let offers = commands(model, command);
        // Enter runs the first, as nothing else is meant by it.
        model.bar.offer(offers, Some(0));
        model.bar.command = Some(text);
        return Vec::new();
    }
    model.bar.command = None;
    // None is taken unasked: Enter goes to what the search found.
    let offers = completions(&model.tracks, &text);
    model.bar.offer(offers, None);
    model.search(text)
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Stepped { forward } => {
            let count = model.bar.offers.len();
            if count > 0 {
                model.bar.at = Some(match (model.bar.at, forward) {
                    (None, true) => 0,
                    (None, false) => count - 1,
                    (Some(at), true) => (at + 1) % count,
                    (Some(at), false) => (at + count - 1) % count,
                });
            }
            Vec::new()
        }
        Message::Taken { at, area } => match model.bar.offers.get(at).map(|offer| offer.does.clone()) {
            Some(Does::Type(text)) => typed(model, text),
            Some(Does::Run(command)) => {
                dismiss(model);
                run(model, command, area)
            }
            None => Vec::new(),
        },
        Message::Dismissed => {
            dismiss(model);
            Vec::new()
        }
    }
}

fn dismiss(model: &mut Model) {
    model.bar = State::default();
}

fn run(model: &mut Model, command: Command, area: Size<Points>) -> Vec<Effect> {
    match command {
        Command::Press(action) => {
            let mut effects = model.key_pressed(action, area);
            // The keyboard goes back to the workspace, unless the action
            // had it go somewhere.
            let went = effects
                .iter()
                .any(|effect| matches!(effect, Effect::FocusPane(_) | Effect::FocusSearch));
            if !went && model.opening.is_none() {
                effects.extend(model.tabs.focus().map(Effect::FocusPane));
            }
            effects
        }
        Command::Open(kind) => model.arranged_by_key(TabMessage::Open(kind)),
        Command::Settings(category) => {
            let mut effects = model.handle(AppMessage::SettingsCategoryPressed(category));
            effects.extend(model.arranged_by_key(TabMessage::Open(Kind::Settings)));
            effects
        }
        Command::Theme(theme) => {
            let mut effects = model.handle(AppMessage::ThemeChosen(theme));
            effects.extend(model.tabs.focus().map(Effect::FocusPane));
            effects
        }
    }
}

/// The commands every word of `typed` is in the name of: first those that
/// have a word that begins so for the most of them.
fn commands(model: &Model, typed: &str) -> Vec<Offer> {
    let phone = Layout::current() == Layout::Mobile;
    let runs = |label: String, note, command| Offer {
        label: label.into(),
        note,
        does: Does::Run(command),
    };
    let mark = |is: bool, says: &'static str| Note::Says(if is { says } else { "" }.into());
    let actions = Action::ALL
        .iter()
        .copied()
        // A phone has no panes to tile, and its own keys for the volume.
        .filter(|&action| {
            !phone
                || (Action::of(Section::Playback).any(|one| one == action)
                    && !matches!(action, Action::VolumeUp | Action::VolumeDown))
        })
        .map(|action| {
            let keys = if phone { None } else { model.keybinds.keystroke(action) };
            runs(action.label().to_owned(), Note::Keys(keys), Command::Press(action))
        });
    let views = Kind::ALL.into_iter().filter(|kind| kind.offered()).map(|kind| {
        let open = mark(model.tabs.is_open(kind), "Open");
        runs(format!("Open {}", kind.label()), open, Command::Open(kind))
    });
    let settings = Category::offered()
        .filter(|&category| !phone || category != Category::Keybinds)
        .map(|category| {
            let label = format!("Settings: {}", category.label());
            runs(label, mark(false, ""), Command::Settings(category))
        });
    let themes = theme::Id::ALL.into_iter().map(|id| {
        let current = mark(id == model.theme, "Current");
        runs(format!("Theme: {}", id.label()), current, Command::Theme(id))
    });

    let words: Vec<Search> = typed.split_whitespace().map(Search::plain).collect();
    let mut offers: Vec<Offer> = actions
        .chain(views)
        .chain(settings)
        .chain(themes)
        .filter(|offer| words.iter().all(|word| word.finds_in(&offer.label)))
        .collect();
    let typed = typed.to_lowercase();
    offers.sort_by_cached_key(|offer| {
        let label = offer.label.to_lowercase();
        let within = |word: &&str| !label.split([' ', ':']).any(|begun| begun.starts_with(*word));
        typed.split_whitespace().filter(within).count()
    });
    offers
}

/// What the end of `typed` may become: a filter, or a value of the filter
/// it is in, as `tracks` have them.
fn completions(tracks: &[Track], typed: &str) -> Vec<Offer> {
    let Some(unfinished) = unfinished(typed) else {
        return Vec::new();
    };
    let before = unfinished.before;
    match unfinished.what {
        Typing::Word(word) => FILTERS
            .iter()
            .filter(|filter| !word.is_empty() && filter.begins(word))
            .map(|filter| {
                // One that says all without a value is done.
                let (colon, space) = if filter.alone() { ("", " ") } else { (":", "") };
                let label = format!("{}{colon}", filter.name);
                let text = format!("{before}{label}{space}");
                Offer::types(label, filter.finds, text)
            })
            .collect(),
        Typing::Value(filter, value) => {
            // `text` is a filter's whole value: a space ends it.
            let offer = |label: String, says: String, text: &str| {
                let text = format!("{before}{}:{text} ", filter.name);
                Offer::types(label, says, text)
            };
            let known = known(filter.field, tracks);
            if known.is_empty() {
                return tagged(filter.field, tracks, value)
                    .into_iter()
                    .map(|(name, songs)| {
                        let songs = match songs {
                            1 => "1 song".to_owned(),
                            songs => format!("{songs} songs"),
                        };
                        offer(name.to_owned(), songs, &quoted(name))
                    })
                    .collect();
            }
            let typed = value.to_lowercase();
            known
                .into_iter()
                .filter(|(text, says)| {
                    text.starts_with(&typed) || says.to_lowercase().starts_with(&typed)
                })
                .map(|(text, says)| offer(says, text.clone(), &text))
                .collect()
        }
    }
}

/// The values worth offering of a field that is a number or a time, each
/// as it is typed and as it is said.
fn known(field: Field, tracks: &[Track]) -> Vec<(String, String)> {
    let fixed = |values: &[(&str, &str)]| {
        let values = values.iter();
        values.map(|&(text, says)| (text.to_owned(), says.to_owned())).collect()
    };
    match field {
        Field::Year => {
            let years = tracks.iter().filter(|track| track.present).filter_map(|track| track.year);
            let mut decades: Vec<u32> = years.map(|year| year / 10).collect();
            decades.sort_unstable_by(|left, right| right.cmp(left));
            decades.dedup();
            decades
                .into_iter()
                .take(MOST_VALUES)
                .map(|decade| (format!("{decade}0-{decade}9"), format!("{decade}0s")))
                .collect()
        }
        Field::Rating => fixed(&[
            ("5", "5 stars"),
            (">=4", "4 stars or more"),
            (">=3", "3 stars or more"),
            ("<=2", "2 stars or fewer"),
            ("0", "Not rated"),
        ]),
        Field::Plays => fixed(&[
            ("0", "Never played"),
            (">10", "More than 10 times"),
            (">50", "More than 50 times"),
        ]),
        Field::Length => fixed(&[
            ("<3:00", "Under 3 minutes"),
            ("3:00-5:00", "3 to 5 minutes"),
            (">10:00", "Over 10 minutes"),
        ]),
        Field::LastPlayed => fixed(&[
            ("today", "Today"),
            ("7d", "In the last 7 days"),
            ("30d", "In the last 30 days"),
            (">1y", "Over a year ago"),
            ("never", "Never"),
        ]),
        Field::FileChanged => fixed(&[
            ("today", "Today"),
            ("7d", "In the last 7 days"),
            ("30d", "In the last 30 days"),
            (">1y", "Over a year ago"),
        ]),
        _ => Vec::new(),
    }
}

/// The values the tags of `tracks` have of a field that `typed` finds, and
/// how many songs each is of, the most first. A title is a song's own:
/// none are offered.
fn tagged<'t>(field: Field, tracks: &'t [Track], typed: &str) -> Vec<(&'t str, usize)> {
    let mut songs: HashMap<&str, usize> = HashMap::new();
    for track in tracks.iter().filter(|track| track.present) {
        let mut add = |value: &'t str| *songs.entry(value).or_default() += 1;
        match field {
            Field::Artist => track.artists().for_each(&mut add),
            Field::AlbumArtist => track.album_artists().for_each(&mut add),
            Field::Genre => track.genres().for_each(&mut add),
            Field::Album => track.album.as_deref().into_iter().for_each(&mut add),
            Field::Format => track.codec.as_deref().into_iter().for_each(&mut add),
            _ => {}
        }
    }
    let search = Search::plain(typed);
    // One value for each way it is spelled, called as most songs have it.
    let mut found: HashMap<String, (&str, usize, usize)> = HashMap::new();
    for (name, count) in songs {
        if !search.finds_in(name) {
            continue;
        }
        let (best, most, all) = found.entry(name.to_lowercase()).or_insert((name, 0, 0));
        if (count, name) > (*most, *best) {
            (*best, *most) = (name, count);
        }
        *all += count;
    }
    let mut found: Vec<(&str, usize)> =
        found.into_values().map(|(name, _, songs)| (name, songs)).collect();
    found.sort_unstable_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
    found.truncate(MOST_VALUES);
    found
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nsh_core::prelude::px;

    use super::*;
    use crate::app::{opinions, update as update_app};
    use crate::library::{LibraryEvent, Rating, test_track, test_update};

    fn song(id: i64, artist: &str, genre: &str, year: u32) -> Track {
        let mut track = test_track(id, PathBuf::from(format!("/music/{id}.flac")), None);
        let mut update = test_update(id, &format!("Song {id}"));
        update.metadata.artist = Some(artist.to_owned());
        update.metadata.genre = Some(genre.to_owned());
        update.metadata.year = Some(year);
        track.apply(update);
        track
    }

    fn app() -> Model {
        let tracks = vec![
            song(1, "Sigur Rós", "Post-Rock", 1999),
            song(2, "Björk", "Art Pop", 1997),
            song(3, "Björk; Sigur Rós", "Art Pop", 2004),
            song(4, "björk", "Pop", 2001),
        ];
        let mut app = Model::default();
        let _ = update_app(&mut app, AppMessage::LibraryEvent(LibraryEvent::Loaded(tracks)));
        app
    }

    fn type_in(app: &mut Model, text: &str) -> Vec<Effect> {
        update_app(app, AppMessage::SearchChanged(text.to_owned()))
    }

    fn take(app: &mut Model, label: &str) -> Vec<Effect> {
        let at = app.bar.offers().iter().position(|offer| offer.label == label);
        let area = Size::new(px(1_000.0), px(800.0));
        let taken = Message::Taken {
            at: at.unwrap_or_else(|| panic!("{label} is not offered")),
            area,
        };
        update_app(app, AppMessage::Bar(taken))
    }

    fn labels(app: &Model) -> Vec<String> {
        app.bar.offers().iter().map(|offer| offer.label.to_string()).collect()
    }

    fn listed(app: &Model) -> Vec<i64> {
        let mut rows: Vec<i64> = app
            .rows(crate::app::Listing::Library)
            .iter()
            .map(|&at| app.tracks[at].id)
            .collect();
        rows.sort_unstable();
        rows
    }

    #[test]
    fn a_word_offers_the_filters_it_begins_and_a_filter_its_values() {
        let mut app = app();
        let _ = type_in(&mut app, "ge");
        assert_eq!(labels(&app), ["genre:"]);
        let _ = take(&mut app, "genre:");
        assert_eq!(text(&app), "genre:");
        // Nothing is asked of the genre yet.
        assert_eq!(listed(&app), [1, 2, 3, 4]);
        assert_eq!(labels(&app), ["Art Pop", "Pop", "Post-Rock"]);
        let _ = take(&mut app, "Art Pop");
        assert_eq!(text(&app), "genre:\"Art Pop\" ");
        assert_eq!(listed(&app), [2, 3]);
        assert!(labels(&app).is_empty());

        // What is before it stays, and its minus.
        let _ = type_in(&mut app, "song -artist:sig");
        assert_eq!(labels(&app), ["Sigur Rós"]);
        let _ = take(&mut app, "Sigur Rós");
        assert_eq!(text(&app), "song -artist:\"Sigur Rós\" ");
        assert_eq!(listed(&app), [2, 4]);
    }

    #[test]
    fn values_are_offered_once_whatever_their_case_and_the_commonest_first() {
        let mut app = app();
        let _ = type_in(&mut app, "artist:");
        assert_eq!(labels(&app), ["Björk", "Sigur Rós"]);
        assert_eq!(app.bar.offers()[0].note, Note::Says("3 songs".into()));
        let _ = type_in(&mut app, "year:");
        assert_eq!(labels(&app), ["2000s", "1990s"]);
        let _ = take(&mut app, "1990s");
        assert_eq!((text(&app), listed(&app)), ("year:1990-1999 ", vec![1, 2]));
        let _ = type_in(&mut app, "played:ne");
        assert_eq!(labels(&app), ["Never"]);
        let _ = type_in(&mut app, "title:song");
        assert!(labels(&app).is_empty());
        // Of songs that are there.
        app.tracks[0].present = false;
        let _ = type_in(&mut app, "genre:post");
        assert!(labels(&app).is_empty());
    }

    #[test]
    fn a_command_never_searches_and_the_search_is_back_once_it_ran() {
        let mut app = app();
        let _ = type_in(&mut app, "artist:sigur");
        assert_eq!(listed(&app), [1, 3]);
        let effects = type_in(&mut app, ">theme nord");
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!((text(&app), listed(&app)), (">theme nord", vec![1, 3]));
        assert_eq!((labels(&app), app.bar.at()), (vec!["Theme: Nord".to_owned()], Some(0)));

        let effects = take(&mut app, "Theme: Nord");
        assert_eq!(app.theme, theme::Id::Nord);
        assert!(effects.iter().any(|effect| matches!(effect, Effect::SaveTheme(_))));
        assert_eq!((text(&app), listed(&app)), ("artist:sigur", vec![1, 3]));
        assert!(!app.bar.commands() && labels(&app).is_empty());

        // Dismissed, too.
        let _ = type_in(&mut app, " >");
        assert!(app.bar.commands());
        let _ = update_app(&mut app, AppMessage::Bar(Message::Dismissed));
        assert_eq!(text(&app), "artist:sigur");
    }

    #[test]
    fn commands_open_tabs_and_settings_and_do_what_the_keys_do() {
        let mut app = app();
        let _ = type_in(&mut app, ">stats");
        let _ = take(&mut app, "Open Stats");
        assert_eq!(app.tabs.focus(), Some(Kind::Stats));

        let _ = type_in(&mut app, ">playback settings");
        assert_eq!(app.bar.offers()[0].opens(), Some(Kind::Settings));
        let effects = take(&mut app, "Settings: Playback");
        assert_eq!(app.settings_category, Category::Playback);
        assert_eq!(app.tabs.focus(), Some(Kind::Settings));
        assert!(effects.contains(&Effect::FocusPane(Kind::Settings)));

        let _ = type_in(&mut app, ">shuffle");
        assert!(matches!(app.bar.offers()[0].note, Note::Keys(Some(_))));
        let effects = take(&mut app, "Shuffle");
        assert!(app.queue.shuffled());
        assert!(effects.contains(&Effect::FocusPane(Kind::Settings)));

        // Every key's action, tab, category and theme is there.
        let _ = type_in(&mut app, ">");
        let labels = labels(&app);
        for action in Action::ALL {
            assert!(labels.iter().any(|label| label == action.label()), "{action:?}");
        }
        let views = Kind::ALL.into_iter().filter(|kind| kind.offered()).count();
        let all = Action::ALL.len() + views + Category::offered().count() + theme::Id::ALL.len();
        assert_eq!(labels.len(), all);
        // What a word begins with goes before what it is within.
        let _ = type_in(&mut app, ">theme no");
        assert_eq!(app.bar.offers()[0].label, "Theme: Nord");
        let _ = type_in(&mut app, ">no such thing");
        assert!(app.bar.commands() && app.bar.offers().is_empty());
    }

    #[test]
    fn the_arrows_go_through_the_offers_and_around_their_ends() {
        let mut app = app();
        let _ = type_in(&mut app, "al");
        assert_eq!(labels(&app), ["album:", "albumartist:"]);
        // Enter is the search's until one is gone to.
        assert_eq!(app.bar.at(), None);
        let mut step = |forward| {
            let _ = update_app(&mut app, AppMessage::Bar(Message::Stepped { forward }));
            app.bar.at()
        };
        assert_eq!([step(true), step(true), step(true)], [Some(0), Some(1), Some(0)]);
        assert_eq!(step(false), Some(1));
        let _ = type_in(&mut app, "nothing begins so");
        let _ = update_app(&mut app, AppMessage::Bar(Message::Stepped { forward: true }));
        assert_eq!(app.bar.at(), None);
    }

    #[test]
    fn a_list_filtered_by_what_is_thought_of_songs_follows_it() {
        let mut app = app();
        let _ = type_in(&mut app, "song -fa");
        let _ = take(&mut app, "fav");
        assert_eq!((text(&app), listed(&app)), ("song -fav ", vec![1, 2, 3, 4]));
        assert!(labels(&app).is_empty());
        let say = |app: &mut Model, message| {
            let _ = update_app(app, AppMessage::Opinions(message));
            app.sync_listings();
        };
        let loved = opinions::Message::FavouriteChosen { tracks: vec![2], favourite: true };
        say(&mut app, loved);
        assert_eq!(listed(&app), [1, 3, 4]);

        let _ = type_in(&mut app, "rating:4");
        assert_eq!(labels(&app), ["4 stars or more"]);
        let _ = take(&mut app, "4 stars or more");
        assert!(listed(&app).is_empty());
        let rated = opinions::Message::RatingChosen { tracks: vec![3], rating: Rating::of(5) };
        say(&mut app, rated);
        assert_eq!(listed(&app), [3]);
    }

    #[test]
    fn a_list_filtered_by_plays_follows_them() {
        let mut app = app();
        let _ = type_in(&mut app, "plays:0");
        assert_eq!(listed(&app), [1, 2, 3, 4]);
        app.tracks[1].play_count = 1;
        app.plays_changed();
        app.sync_listings();
        assert_eq!(listed(&app), [1, 3, 4]);
    }
}
