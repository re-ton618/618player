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
use super::{Effect, Layout, Message as AppMessage, Model, smart};
use crate::library::rules::Field;
use crate::library::{FILTERS, Search, Track, Typing, Words, quoted, unfinished, unread};
use crate::theme;

/// What makes the text a command.
const COMMAND: char = '>';
/// The values offered of a filter.
const MOST_VALUES: usize = 8;

/// Whether the library has values of `field` worth offering ([`values`]).
pub(super) const fn offers_values(field: Field) -> bool {
    matches!(
        field,
        Field::Artist | Field::AlbumArtist | Field::Album | Field::Genre | Field::Format
    )
}

/// The values of `field` that the most songs have, the most first.
pub(super) fn values(field: Field, tracks: &[Track]) -> Vec<String> {
    tagged(field, tracks, "").into_iter().map(|(name, _)| name).collect()
}

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The next offer is to be the one Enter takes, or the one before.
    Stepped { forward: bool },
    /// The offer at this place was taken, the workspace laid out as large
    /// as `area`.
    Taken { at: usize, area: Size<Points> },
    /// The offers are to go; a command that was being typed, too.
    Dismissed,
    /// Enter in the field, which held this, on no offer: the offers go, and
    /// the keyboard to what was found. That is in the tab the user is at,
    /// or in the Library when that tab lists no songs.
    Entered(String),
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
    /// Makes a playlist that fills itself with what the search finds.
    KeepSearch,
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
    /// What is said in place of offers: of a filter that cannot be read.
    says: Option<SharedString>,
    /// The offer Enter takes.
    at: Option<usize>,
}

impl State {
    pub(super) fn offers(&self) -> &Arc<[Offer]> {
        &self.offers
    }

    /// What is said where nothing is offered.
    pub(super) fn says(&self) -> Option<SharedString> {
        let none = || self.commands().then(|| "No command is called that.".into());
        if self.offers.is_empty() { self.says.clone().or_else(none) } else { None }
    }

    /// Whether there is anything to show under the search.
    pub(super) fn shows(&self) -> bool {
        !self.offers.is_empty() || self.commands() || self.says.is_some()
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
        model.bar.says = None;
        model.bar.command = Some(text);
        return Vec::new();
    }
    model.bar.command = None;
    // None is taken unasked: Enter goes to what the search found.
    let offers = completions(&model.tracks, &text);
    model.bar.offer(offers, None);
    model.bar.says = unread(&text).map(Into::into);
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
        // A phone's keyboard says so of an Enter that took an offer as well:
        // the field holds something else by then.
        Message::Entered(typed) if model.bar.commands() || typed != text(model) => Vec::new(),
        Message::Entered(_) => {
            dismiss(model);
            let front = model.tabs.in_front();
            let finds = !model.search_query.trim().is_empty();
            if finds && !front.is_some_and(Kind::lists_songs) {
                return model.arranged_by_key(TabMessage::Open(Kind::Library));
            }
            front.map(Effect::FocusPane).into_iter().collect()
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
        Command::KeepSearch => {
            model.handle(AppMessage::Smart(smart::Message::FromSearchPressed))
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
        // A phone has no panes to tile, its own keys for the volume, and one
        // window.
        .filter(|&action| {
            !phone
                || (action.section() == Section::Playback
                    && !matches!(
                        action,
                        Action::VolumeUp | Action::VolumeDown | Action::MiniPlayer
                    ))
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

    let searched = !model.search_query.trim().is_empty();
    let keep = searched.then(|| {
        let label = "Save Search as Smart Playlist".to_owned();
        runs(label, mark(false, ""), Command::KeepSearch)
    });

    let words: Vec<Search> = typed.split_whitespace().map(Search::plain).collect();
    let mut offers: Vec<Offer> = keep
        .into_iter()
        .chain(actions)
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
            // `text` is a filter's value: a space ends it.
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
                        // Of these songs, not of all that have it in one.
                        let whole = format!("={}", quoted(&name));
                        offer(name, songs, &whole)
                    })
                    .collect();
            }
            let typed = value.to_lowercase();
            known
                .into_iter()
                .filter(|(text, says)| {
                    // What is typed already is not offered.
                    *text != typed
                        && (text.starts_with(&typed) || says.to_lowercase().starts_with(&typed))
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

/// The values `tracks` have of a field that `typed` finds, and how many
/// songs a filter for just that value finds, the most first. A title is a
/// song's own: none are offered.
fn tagged(field: Field, tracks: &[Track], typed: &str) -> Vec<(String, usize)> {
    if !offers_values(field) {
        return Vec::new();
    }
    let present = || tracks.iter().filter(|track| track.present);
    let mut songs: HashMap<String, usize> = HashMap::new();
    for track in present() {
        field.values(track, |value| {
            match songs.get_mut(value) {
                Some(songs) => *songs += 1,
                None => drop(songs.insert(value.to_owned(), 1)),
            }
            false
        });
    }
    let search = Search::plain(typed);
    // One value for all the ways it is spelled, called as most songs have it.
    let mut found: HashMap<String, (&str, usize, usize)> = HashMap::new();
    for (name, &count) in &songs {
        if !search.finds_in(name) {
            continue;
        }
        let (best, most, all) = found.entry(Words::key(name)).or_insert((name, 0, 0));
        if (count, name.as_str()) > (*most, *best) {
            (*best, *most) = (name, count);
        }
        *all += count;
    }
    let mut found: Vec<(&str, usize)> =
        found.into_values().map(|(name, _, songs)| (name, songs)).collect();
    let most_first = |left: &(&str, usize), right: &(&str, usize)| {
        right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0))
    };
    found.sort_unstable_by(most_first);
    found.truncate(MOST_VALUES);

    // A song may have a value twice, or be found by it as another is
    // written: each is counted once, for what the filter finds.
    let offered: Vec<Words> = found.iter().map(|(name, _)| Words::of(name)).collect();
    let spelled: HashMap<&str, Vec<usize>> = songs
        .keys()
        .map(|name| (name.as_str(), (0..offered.len()).filter(|&at| offered[at].is(name)).collect()))
        .collect();
    found.iter_mut().for_each(|(_, songs)| *songs = 0);
    for track in present() {
        let mut of = [false; MOST_VALUES];
        field.values(track, |value| {
            spelled[value].iter().for_each(|&at| of[at] = true);
            false
        });
        for ((_, songs), of) in found.iter_mut().zip(of) {
            *songs += usize::from(of);
        }
    }
    found.sort_unstable_by(most_first);
    found.into_iter().map(|(name, songs)| (name.to_owned(), songs)).collect()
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
        assert_eq!(text(&app), "genre:=\"Art Pop\" ");
        assert_eq!(listed(&app), [2, 3]);
        assert!(labels(&app).is_empty());

        // What is before it stays, and its minus.
        let _ = type_in(&mut app, "song -artist:sig");
        assert_eq!(labels(&app), ["Sigur Rós"]);
        let _ = take(&mut app, "Sigur Rós");
        assert_eq!(text(&app), "song -artist:=\"Sigur Rós\" ");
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
    fn a_value_that_is_taken_finds_as_many_songs_as_it_said() {
        let mut app = app();
        app.tracks.extend([
            song(5, "AC/DC", "Hip-Hop; Hip Hop", 1980),
            song(6, "ACDC", "hiphop", 1981),
            song(7, "AC DC", "Pop", 1982),
            song(8, "!!!", "Pop; pop", 2000),
            song(9, "Bjork", "\"Pop\"", 2000),
        ]);
        let tracks = std::mem::take(&mut app.tracks);
        let _ = update_app(&mut app, AppMessage::LibraryEvent(LibraryEvent::Loaded(tracks)));
        for filter in ["genre:", "artist:", "format:", "genre:=po", "artist:ac"] {
            let _ = type_in(&mut app, filter);
            let offers = Arc::clone(app.bar.offers());
            assert!(!offers.is_empty());
            for offer in offers.iter() {
                let _ = type_in(&mut app, filter);
                let _ = take(&mut app, &offer.label);
                let songs = listed(&app).len();
                let says = if songs == 1 { "1 song".into() } else { format!("{songs} songs") };
                assert_eq!(offer.note, Note::Says(says.into()), "{}", offer.label);
            }
        }
    }

    #[test]
    fn a_filter_that_cannot_be_read_says_so_where_nothing_is_offered() {
        let mut app = app();
        let _ = type_in(&mut app, "year:90s");
        assert_eq!(app.bar.says().as_deref(), Some("year: takes a year, as 1990 or 1990-1999"));
        assert!(app.bar.shows());
        let _ = type_in(&mut app, "year:90s ge");
        assert!(app.bar.says().is_none() && app.bar.shows());
        let _ = type_in(&mut app, "year:1990-1999");
        assert!(!app.bar.shows());
        let _ = type_in(&mut app, ">no such thing");
        assert_eq!(app.bar.says().as_deref(), Some("No command is called that."));
        let _ = type_in(&mut app, "year:90s");
        let _ = update_app(&mut app, AppMessage::Bar(Message::Dismissed));
        assert!(!app.bar.shows());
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
    fn enter_goes_to_what_was_found_and_leaves_no_offers() {
        let mut app = app();
        let enter = |app: &mut Model| {
            let typed = text(app).to_owned();
            update_app(app, AppMessage::Bar(Message::Entered(typed)))
        };
        let open = |app: &mut Model, kind| {
            let _ = update_app(app, AppMessage::Tabs(TabMessage::Open(kind)));
        };
        // A tab with songs of its own stays.
        for kind in [Kind::Playlists, Kind::Albums, Kind::Folders, Kind::Queue] {
            open(&mut app, kind);
            let _ = type_in(&mut app, "al");
            assert!(app.bar.shows());
            assert!(enter(&mut app).contains(&Effect::FocusPane(kind)));
            assert!(!app.bar.shows() && text(&app) == "al");
            assert_eq!(app.tabs.focus(), Some(kind));
        }
        // From any other the Library shows them, opened if it is closed.
        let close = |app: &mut Model| {
            let _ = update_app(app, AppMessage::Tabs(TabMessage::Close(Kind::Library)));
        };
        for kind in [Kind::Settings, Kind::Stats, Kind::SleepTimer] {
            close(&mut app);
            open(&mut app, kind);
            assert!(enter(&mut app).contains(&Effect::FocusPane(Kind::Library)));
            assert!(app.tabs.shows(Kind::Library));
            assert_eq!(app.tabs.focus(), Some(Kind::Library));
        }
        // With nothing searched for there is nothing to go to.
        let _ = type_in(&mut app, "");
        open(&mut app, Kind::Settings);
        assert!(enter(&mut app).contains(&Effect::FocusPane(Kind::Settings)));

        // On a phone the tab above Now Playing counts, wherever the focus is.
        let _ = type_in(&mut app, "al");
        app.tabs = std::mem::take(&mut app.tabs).stacked();
        close(&mut app);
        open(&mut app, Kind::Albums);
        open(&mut app, Kind::NowPlaying);
        assert!(enter(&mut app).contains(&Effect::FocusPane(Kind::Albums)));
        open(&mut app, Kind::Settings);
        open(&mut app, Kind::NowPlaying);
        assert!(enter(&mut app).contains(&Effect::FocusPane(Kind::Library)));
        assert!(app.tabs.shows(Kind::Library));
    }

    #[test]
    fn an_enter_that_took_an_offer_goes_nowhere_else() {
        let mut app = app();
        let _ = type_in(&mut app, "sigur");
        let _ = type_in(&mut app, ">stats");
        let entered = |app: &mut Model, typed: &str| {
            update_app(app, AppMessage::Bar(Message::Entered(typed.to_owned())))
        };
        let _ = take(&mut app, "Open Stats");
        assert!(entered(&mut app, ">stats").is_empty());
        assert_eq!(app.tabs.focus(), Some(Kind::Stats));

        let _ = type_in(&mut app, "gen");
        let _ = take(&mut app, "genre:");
        assert!(entered(&mut app, "gen").is_empty());
        assert_eq!((text(&app), app.tabs.focus()), ("genre:", Some(Kind::Stats)));
        // Nor does a command there is none of.
        let _ = type_in(&mut app, ">no such thing");
        assert!(entered(&mut app, ">no such thing").is_empty());
        assert!(app.bar.commands());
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
