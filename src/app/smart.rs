//! Playlists that fill themselves ([`crate::library::smart`]): the editor
//! that says what one is made of, and keeping them filled. Which songs are
//! in one is worked out here, where the tracks are, when it shows and is
//! behind ([`sync`]); from then on it is a playlist like any other. What
//! plays from one goes on in the queue it has, whatever becomes of it.

use std::num::NonZeroU32;

use nsh_core::prelude::*;

use super::store::Store;
use super::tabs::{self, Kind};
use super::view::total_duration;
use super::{Effect, Listing, Message as AppMessage, Model, room};
use crate::library::rules::{Condition, Field, Kind as Asks, Rules, Test};
use crate::library::smart::{By, Kept, Limit, Smart};
use crate::library::{LibraryCommand, Moment, SortColumn, SortDirection, asked, search_rules, typed};

/// How often the clock is looked at for a new day, while something shown
/// is another one then.
const DAY_LOOKED_AT_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// The most a playlist may be cut at.
const MOST: u32 = 99_999;

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// Opens the editor on a new playlist.
    NewPressed,
    /// Opens it on a new one of what the search finds.
    FromSearchPressed,
    /// Opens it on the playlist of this id.
    EditPressed(i64),
    /// The playlist of this id, in random order, is to be in another.
    ShufflePressed(i64),
    NameChanged(String),
    /// All of the rules are to hold, or any.
    AllChosen(bool),
    RuleAdded,
    RuleRemoved(u64),
    FieldChosen(u64, Field),
    AskChosen(u64, Ask),
    ValueChanged(u64, String),
    SortChosen(By),
    DescendingChosen(bool),
    LimitChosen(Limits),
    LimitChanged(String),
    SavePressed,
    Closed,
    /// It may be another day.
    ClockLookedAt,
}

/// What a rule asks of its field, beside the value it is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ask {
    asks: Asking,
    /// It is not to hold.
    not: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asking {
    Has,
    Is,
    AtLeast,
    AtMost,
    Within,
    LongerAgo,
    On,
    Since,
    Until,
    Never,
    Yes,
}

impl Ask {
    const fn that(asks: Asking) -> Self {
        Self { asks, not: false }
    }

    const fn not(asks: Asking) -> Self {
        Self { asks, not: true }
    }

    /// What may be asked of `field`, the first of them of a new rule.
    pub(super) fn of(field: Field) -> &'static [Self] {
        use Asking::*;
        const TEXT: &[Ask] = &[Ask::that(Has), Ask::not(Has), Ask::that(Is), Ask::not(Is)];
        const NUMBER: &[Ask] =
            &[Ask::that(Is), Ask::not(Is), Ask::that(AtLeast), Ask::that(AtMost)];
        const CHANGED: &[Ask] = &[
            Ask::that(Within),
            Ask::not(Within),
            Ask::that(LongerAgo),
            Ask::that(On),
            Ask::not(On),
            Ask::that(Since),
            Ask::that(Until),
        ];
        const PLAYED: &[Ask] = &[
            Ask::that(Within),
            Ask::not(Within),
            Ask::that(LongerAgo),
            Ask::that(On),
            Ask::not(On),
            Ask::that(Since),
            Ask::that(Until),
            Ask::that(Never),
            Ask::not(Never),
        ];
        const FLAG: &[Ask] = &[Ask::that(Yes), Ask::not(Yes)];
        match field.kind() {
            // Any of the tags has it: which it is, is not told.
            Asks::Text if field == Field::Any => &TEXT[..2],
            Asks::Text => TEXT,
            Asks::Number => NUMBER,
            Asks::Time if field == Field::LastPlayed => PLAYED,
            Asks::Time => CHANGED,
            Asks::Flag => FLAG,
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match (self.asks, self.not) {
            (Asking::Has, false) => "contains",
            (Asking::Has, true) => "does not contain",
            (Asking::Is, false) => "is",
            (Asking::Is, true) => "is not",
            (Asking::AtLeast, false) => "is at least",
            (Asking::AtLeast, true) => "is not at least",
            (Asking::AtMost, false) => "is at most",
            (Asking::AtMost, true) => "is not at most",
            (Asking::Within, false) => "in the last",
            (Asking::Within, true) => "not in the last",
            (Asking::LongerAgo, false) => "longer ago than",
            (Asking::LongerAgo, true) => "not longer ago than",
            (Asking::On, false) => "on",
            (Asking::On, true) => "not on",
            (Asking::Since, false) => "since",
            (Asking::Since, true) => "not since",
            (Asking::Until, false) => "until",
            (Asking::Until, true) => "not until",
            (Asking::Never, false) => "never",
            (Asking::Never, true) => "ever",
            (Asking::Yes, false) => "yes",
            (Asking::Yes, true) => "no",
        }
    }

    /// Whether it asks for a value.
    pub(super) const fn takes_value(self) -> bool {
        !matches!(self.asks, Asking::Never | Asking::Yes)
    }

    /// A value it takes of `field`, for the field that holds none.
    pub(super) const fn example(self, field: Field) -> &'static str {
        match (self.asks, field) {
            (Asking::Within | Asking::LongerAgo, _) => "30d, 2w, 3m or 1y",
            (Asking::On, _) => "2024-05, or today",
            (Asking::Since | Asking::Until, _) => "2024-05",
            (Asking::Is, Field::Year) => "1994, or 1990-1999",
            (_, Field::Year) => "1994",
            (_, Field::Rating) => "0 to 5",
            (Asking::Is, Field::Plays) => "0, or 5-10",
            (_, Field::Plays) => "10",
            (_, Field::Length) => "3:30",
            _ => "Text",
        }
    }

    /// The test it is with `value`; none while that is not one it takes.
    fn test(self, field: Field, value: &str) -> Option<Test> {
        let value = value.trim();
        let asked = || asked(field, value);
        let (first, last) = match (self.asks, field.kind()) {
            (Asking::Yes, _) => return Some(Test::Yes),
            (Asking::Never, _) => return Some(Test::Never),
            (Asking::Has, _) => return asked(),
            (Asking::Is, Asks::Text) => {
                return (!value.is_empty()).then(|| Test::Is(value.to_owned()));
            }
            // How long ago, said of days alone.
            (Asking::Within, _) if !value.starts_with('<') => {
                return asked().filter(|test| matches!(test, Test::Within(_)));
            }
            (Asking::LongerAgo, _) => {
                let Some(Test::Within(days)) = asked().filter(|_| !value.starts_with('<')) else {
                    return None;
                };
                return Some(Test::Before(days));
            }
            (Asking::On, _) => {
                return asked().filter(|test| {
                    matches!(
                        test,
                        Test::Today
                            | Test::Yesterday
                            | Test::Dates {
                                first: Some(_),
                                last: Some(_)
                            }
                    )
                });
            }
            (Asking::Is, _) => {
                return asked().filter(|test| {
                    matches!(
                        test,
                        Test::Between {
                            least: Some(_),
                            most: Some(_)
                        }
                    )
                });
            }
            (Asking::AtLeast | Asking::Since, _) => (true, false),
            (Asking::AtMost | Asking::Until, _) => (false, true),
            (Asking::Within, _) => return None,
        };
        // Of a value that is several, 199 or 2024-05, the one at its end.
        Some(match asked()? {
            Test::Between {
                least: Some(least),
                most: Some(most),
            } => Test::Between {
                least: first.then_some(least),
                most: last.then_some(most),
            },
            Test::Dates {
                first: Some(from),
                last: Some(to),
            } => Test::Dates {
                first: first.then_some(from),
                last: last.then_some(to),
            },
            _ => return None,
        })
    }

    /// What a condition asks, and the value it asks for as it is typed.
    fn read(condition: &Condition) -> (Self, String) {
        let Condition { field, not, test } = condition;
        let bare = |test: &Test| {
            let typed = typed(*field, test);
            typed.trim_start_matches(['<', '>', '=']).to_owned()
        };
        let (asks, value) = match test {
            Test::Has(text) => (Asking::Has, text.clone()),
            Test::Is(text) => (Asking::Is, text.clone()),
            Test::Between { least: Some(_), most: None } => (Asking::AtLeast, bare(test)),
            Test::Between { least: None, .. } => (Asking::AtMost, bare(test)),
            Test::Between { .. } => (Asking::Is, bare(test)),
            Test::Within(_) => (Asking::Within, bare(test)),
            Test::Before(_) => (Asking::LongerAgo, bare(test)),
            Test::Dates { first: Some(_), last: None } => (Asking::Since, bare(test)),
            Test::Dates { first: None, .. } => (Asking::Until, bare(test)),
            Test::Dates { .. } | Test::Today | Test::Yesterday => (Asking::On, bare(test)),
            Test::Never => (Asking::Never, String::new()),
            Test::Yes => (Asking::Yes, String::new()),
        };
        (Self { asks, not: *not }, value)
    }
}

/// What a field is called in the editor.
pub(super) const fn field_label(field: Field) -> &'static str {
    match field {
        Field::Any => "Any text",
        Field::Artist => "Artist",
        Field::AlbumArtist => "Album artist",
        Field::Album => "Album",
        Field::Title => "Title",
        Field::Genre => "Genre",
        Field::Format => "Format",
        Field::Year => "Year",
        Field::Rating => "Rating",
        Field::Favourite => "Favourite",
        Field::Plays => "Plays",
        Field::Length => "Length",
        Field::LastPlayed => "Last played",
        Field::FileChanged => "File changed",
    }
}

/// What an order is called in the editor, and the two ways it runs.
pub(super) const fn by_label(by: By) -> (&'static str, [&'static str; 2]) {
    match by {
        By::Artist => ("Artist", ["A to Z", "Z to A"]),
        By::Album => ("Album", ["A to Z", "Z to A"]),
        By::Title => ("Title", ["A to Z", "Z to A"]),
        By::Year => ("Year", ["Oldest first", "Newest first"]),
        By::Rating => ("Rating", ["Lowest first", "Highest first"]),
        By::Plays => ("Plays", ["Fewest first", "Most first"]),
        By::LastPlayed => ("Last played", ["Longest ago first", "Latest first"]),
        By::FileChanged => ("File changed", ["Oldest first", "Newest first"]),
        By::Length => ("Length", ["Shortest first", "Longest first"]),
        By::Random(_) => ("Random", ["", ""]),
    }
}

/// What a playlist is cut at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Limits {
    None,
    Songs,
    Minutes,
}

impl Limits {
    pub(super) const ALL: [Self; 3] = [Self::None, Self::Songs, Self::Minutes];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Songs => "Songs",
            Self::Minutes => "Minutes",
        }
    }
}

/// A rule as it is edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rule {
    /// Tells it from the others while they come and go.
    pub(super) key: u64,
    pub(super) field: Field,
    pub(super) ask: Ask,
    pub(super) value: String,
}

impl Rule {
    fn condition(&self) -> Option<Condition> {
        Some(Condition {
            field: self.field,
            not: self.ask.not,
            test: self.ask.test(self.field, &self.value)?,
        })
    }

    /// Whether what is typed as its value is none it takes.
    pub(super) fn wrong(&self) -> bool {
        !self.value.trim().is_empty() && self.condition().is_none()
    }
}

/// The editor of a playlist that fills itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Editor {
    /// The playlist it is of; none of a new one.
    of: Option<i64>,
    pub(super) name: String,
    pub(super) all: bool,
    rules: Vec<Rule>,
    /// The key of the next rule.
    next: u64,
    pub(super) by: By,
    pub(super) descending: bool,
    pub(super) limits: Limits,
    /// How many of them, as it is typed.
    pub(super) limit: String,
    /// What the playlist would hold: how many songs, and how long they play.
    holds: (usize, u64),
}

impl Editor {
    fn open(of: Option<i64>, name: String, smart: &Smart) -> Self {
        let (limits, limit) = match smart.limit {
            None => (Limits::None, String::new()),
            Some(Limit::Songs(songs)) => (Limits::Songs, songs.to_string()),
            Some(Limit::Minutes(minutes)) => (Limits::Minutes, minutes.to_string()),
        };
        let rules: Vec<Rule> = (0..)
            .zip(&smart.rules.conditions)
            .map(|(key, condition)| {
                let (ask, value) = Ask::read(condition);
                Rule {
                    key,
                    field: condition.field,
                    ask,
                    value,
                }
            })
            .collect();
        Self {
            of,
            name,
            all: smart.rules.all,
            next: rules.len() as u64,
            rules,
            by: smart.by,
            descending: smart.descending,
            limits,
            limit,
            holds: (0, 0),
        }
    }

    pub(super) const fn title(&self) -> &'static str {
        match self.of {
            Some(_) => "Edit Smart Playlist",
            None => "New Smart Playlist",
        }
    }

    pub(super) fn is_new(&self) -> bool {
        self.of.is_none()
    }

    pub(super) fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub(super) fn rule(&self, key: u64) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.key == key)
    }

    fn rule_mut(&mut self, key: u64) -> Option<&mut Rule> {
        self.rules.iter_mut().find(|rule| rule.key == key)
    }

    fn add(&mut self) {
        let field = Field::Genre;
        self.rules.push(Rule {
            key: self.next,
            field,
            ask: Ask::of(field)[0],
            value: String::new(),
        });
        self.next += 1;
    }

    /// What it says the playlist is made of, or what is missing.
    fn smart(&self) -> Result<Smart, String> {
        let mut conditions = Vec::with_capacity(self.rules.len());
        for rule in &self.rules {
            let label = field_label(rule.field);
            conditions.push(rule.condition().ok_or_else(|| {
                if rule.value.trim().is_empty() {
                    format!("The rule on {} has no value yet", label.to_lowercase())
                } else {
                    let (asks, takes) = (rule.ask.label(), rule.ask.example(rule.field));
                    format!("\u{201c}{label} {asks}\u{201d} takes a value as {takes}")
                }
            })?);
        }
        let limit = match self.limits {
            Limits::None => None,
            limits => {
                let most = self.limit.trim().parse().ok().filter(|&most| most <= MOST);
                let Some(most) = most.and_then(NonZeroU32::new) else {
                    let of = limits.label().to_lowercase();
                    return Err(format!("Say how many {of} it holds at most"));
                };
                Some(match limits {
                    Limits::Minutes => Limit::Minutes(most),
                    _ => Limit::Songs(most),
                })
            }
        };
        Ok(Smart {
            rules: Rules {
                all: self.all,
                conditions,
            },
            by: self.by,
            descending: self.descending,
            limit,
        })
    }

    /// What its last line says: what the playlist would hold; or, as a
    /// warning (`true`), what keeps it from being saved.
    pub(super) fn said(&self) -> (String, bool) {
        match self.smart() {
            Err(missing) => (missing, true),
            Ok(_) if self.name.trim().is_empty() => ("It has no name yet".to_owned(), true),
            Ok(_) => {
                let (songs, plays_ms) = self.holds;
                let said = match songs {
                    0 => "No songs now".to_owned(),
                    1 => format!("1 song now, {}", total_duration(plays_ms)),
                    songs => format!("{songs} songs now, {}", total_duration(plays_ms)),
                };
                (said, false)
            }
        }
    }

    pub(super) fn savable(&self) -> bool {
        !self.said().1
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let now = (model.clock)();
    match message {
        Message::NewPressed => {
            let smart = plain(model, Vec::new());
            let mut editor = Editor::open(None, String::new(), &smart);
            editor.add();
            model.playlists.editor = Some(editor);
        }
        Message::FromSearchPressed => {
            let typed = model.search_query.trim().to_owned();
            let smart = plain(model, search_rules(&typed).conditions);
            model.playlists.editor = Some(Editor::open(None, typed, &smart));
        }
        Message::EditPressed(id) => {
            let playlist = model.playlists.find(id);
            let smart = playlist.and_then(|playlist| Some((playlist, playlist.smart.as_ref()?.smart()?)));
            if let Some((playlist, smart)) = smart {
                let editor = Editor::open(Some(id), playlist.name.clone(), smart);
                model.playlists.editor = Some(editor);
            }
        }
        Message::ShufflePressed(id) => {
            let playlist = model.playlists.find(id);
            let smart = playlist.and_then(|playlist| playlist.smart.as_ref()?.smart());
            if let Some(smart) = smart
                && let By::Random(number) = smart.by
            {
                let smart = Smart {
                    by: By::Random(number.wrapping_add(1)),
                    ..smart.clone()
                };
                return vec![Effect::Library(LibraryCommand::SetSmartPlaylist {
                    playlist: id,
                    smart: smart.into(),
                })];
            }
        }
        Message::SavePressed => return save(model),
        Message::Closed => model.playlists.editor = None,
        // The day is asked for after every message ([`sync`]).
        Message::ClockLookedAt => return Vec::new(),
        change => {
            if let Some(editor) = &mut model.playlists.editor {
                edit(editor, change, now);
            }
        }
    }
    count(model, now);
    Vec::new()
}

/// A new playlist of what `conditions` let through, in the order the
/// library is in, where a playlist can be.
fn plain(model: &Model, conditions: Vec<Condition>) -> Smart {
    let by = match model.sort_column {
        SortColumn::Title => Some(By::Title),
        SortColumn::Artist => Some(By::Artist),
        SortColumn::Album => Some(By::Album),
        SortColumn::Year => Some(By::Year),
        SortColumn::Rating => Some(By::Rating),
        SortColumn::Plays => Some(By::Plays),
        SortColumn::Added => Some(By::FileChanged),
        SortColumn::Duration => Some(By::Length),
        SortColumn::AlbumArtist
        | SortColumn::Genre
        | SortColumn::TrackNumber
        | SortColumn::Format
        | SortColumn::Quality
        | SortColumn::Favourite => None,
    };
    Smart {
        rules: Rules {
            all: true,
            conditions,
        },
        by: by.unwrap_or(By::Artist),
        descending: by.is_some() && model.sort_direction == SortDirection::Descending,
        limit: None,
    }
}

/// Has the open editor say what `change` has it say.
fn edit(editor: &mut Editor, change: Message, now: Moment) {
    match change {
        Message::NameChanged(name) => editor.name = name,
        Message::AllChosen(all) => editor.all = all,
        Message::RuleAdded => editor.add(),
        Message::RuleRemoved(key) => editor.rules.retain(|rule| rule.key != key),
        Message::FieldChosen(key, field) => {
            if let Some(rule) = editor.rule_mut(key) {
                rule.field = field;
                // What was asked stays where it can be asked of this, too.
                if !Ask::of(field).contains(&rule.ask) || rule.condition().is_none() {
                    rule.ask = Ask::of(field)[0];
                    rule.value = String::new();
                }
            }
        }
        Message::AskChosen(key, ask) => {
            if let Some(rule) = editor.rule_mut(key) {
                rule.ask = ask;
                if !ask.takes_value() {
                    rule.value = String::new();
                }
            }
        }
        Message::ValueChanged(key, value) => {
            if let Some(rule) = editor.rule_mut(key) {
                rule.value = value;
            }
        }
        Message::SortChosen(By::Random(_)) => {
            // One that was random stays in the order it is in.
            if !matches!(editor.by, By::Random(_)) {
                editor.by = By::Random(now.utc_ms as u32);
            }
        }
        Message::SortChosen(by) => {
            if editor.by != by {
                editor.by = by;
                // The way it is mostly wanted: the best, the latest.
                editor.descending =
                    matches!(by, By::Rating | By::Plays | By::LastPlayed | By::FileChanged);
            }
        }
        Message::DescendingChosen(descending) => editor.descending = descending,
        Message::LimitChosen(limits) => {
            editor.limits = limits;
            if limits != Limits::None && editor.limit.is_empty() {
                editor.limit = if limits == Limits::Songs { "50" } else { "60" }.to_owned();
            }
        }
        Message::LimitChanged(limit) => editor.limit = limit,
        Message::NewPressed
        | Message::FromSearchPressed
        | Message::EditPressed(_)
        | Message::ShufflePressed(_)
        | Message::SavePressed
        | Message::Closed
        | Message::ClockLookedAt => {}
    }
}

/// Counts what the playlist would hold as the open editor has it.
fn count(model: &mut Model, now: Moment) {
    let Some(editor) = &mut model.playlists.editor else {
        return;
    };
    if let Ok(smart) = editor.smart() {
        let songs = smart.fill(&model.tracks, now);
        let track = |id: &i64| model.track_positions.get(id).map(|&at| &model.tracks[at]);
        let plays_ms = songs.iter().filter_map(track).filter_map(|track| track.duration_ms).sum();
        editor.holds = (songs.len(), plays_ms);
    }
}

/// Makes the playlist the open editor is of, or changes it, and closes it;
/// nothing while something is missing.
fn save(model: &mut Model) -> Vec<Effect> {
    let Some(editor) = model.playlists.editor.take_if(|editor| editor.savable()) else {
        return Vec::new();
    };
    let Ok(smart) = editor.smart() else {
        return Vec::new();
    };
    let smart = Kept::from(smart);
    let name = editor.name.trim().to_owned();
    let Some(id) = editor.of else {
        // Told back, it is the one shown.
        let mut effects = vec![Effect::Library(LibraryCommand::CreateSmartPlaylist { name, smart })];
        if !model.tabs.shows(Kind::Playlists) {
            effects.extend(model.arranged_by_key(tabs::Message::Open(Kind::Playlists)));
        }
        return effects;
    };
    let mut effects = Vec::new();
    if let Some(playlist) = model.playlists.find(id) {
        if playlist.smart.as_ref() != Some(&smart) {
            let command = LibraryCommand::SetSmartPlaylist { playlist: id, smart };
            effects.push(Effect::Library(command));
        }
        if playlist.name != name {
            let command = LibraryCommand::RenamePlaylist { playlist: id, name };
            effects.push(Effect::Library(command));
        }
    }
    effects
}

/// Brings up to date what is another one as the days go by, and fills the
/// playlists that are behind once they show: before the lists are made of
/// them.
pub(super) fn sync(model: &mut Model) {
    let now = (model.clock)();
    let today = now.local().date();
    if model.day != Some(today) {
        model.day = Some(today);
        model.playlists.day_passed();
        if model.search_follows_the_day() {
            model.mark_searched_stale();
        }
    }
    let shown = model.tabs.shows(Kind::Playlists)
        || model.room.picking() == Some(room::Picking::Playlist);
    if shown && model.playlists.fill(&model.tracks, now) {
        model.mark_stale(Listing::Playlist);
    }
}

/// Has the clock looked at while something is another one the next day.
pub(super) fn bind(store: Store) {
    let waits = store.select(|model| {
        model.search_follows_the_day()
            || (model.tabs.shows(Kind::Playlists) && model.playlists.follow_the_day())
    });
    effect(move || {
        if waits.get() {
            set_interval(DAY_LOOKED_AT_EVERY, move || {
                store.dispatch(AppMessage::Smart(Message::ClockLookedAt));
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::{opinions, playback, update as update_app};
    use crate::library::{LibraryEvent, Playlist, Rating, Track, test_track, test_update};

    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    /// 14 November 2023, 12:00 UTC, and a day later.
    const NOW: Moment = Moment { utc_ms: 1_699_963_200_000, offset_min: 0 };
    const TOMORROW: Moment = Moment { utc_ms: NOW.utc_ms + DAY_MS, offset_min: 0 };

    fn song(id: i64, genre: &str, year: u32) -> Track {
        let mut track = test_track(id, PathBuf::from(format!("/music/{id}.flac")), None);
        let mut update = test_update(id, &format!("Song {id}"));
        update.metadata.genre = Some(genre.to_owned());
        update.metadata.year = Some(year);
        track.apply(update);
        track
    }

    fn app() -> Model {
        let mut app = Model { clock: || NOW, ..Model::default() };
        let tracks = vec![song(1, "Rock", 1990), song(2, "Pop", 1995), song(3, "Rock", 2001)];
        told(&mut app, LibraryEvent::Loaded(tracks));
        let _ = update_app(&mut app, AppMessage::Tabs(tabs::Message::Open(Kind::Playlists)));
        app
    }

    fn told(app: &mut Model, event: LibraryEvent) {
        let _ = update_app(app, AppMessage::LibraryEvent(event));
    }

    fn send(app: &mut Model, message: Message) -> Vec<LibraryCommand> {
        let effects = update_app(app, AppMessage::Smart(message));
        let library = effects.into_iter().filter_map(|effect| match effect {
            Effect::Library(command) => Some(command),
            _ => None,
        });
        library.collect()
    }

    fn smart(rules: &str, by: By) -> Smart {
        Smart { rules: search_rules(rules), by, descending: false, limit: None }
    }

    fn playlist(id: i64, smart: Option<Kept>) -> Playlist {
        Playlist { id, name: format!("List {id}"), tracks: Vec::new(), smart }
    }

    fn keep(app: &mut Model, list: &[Smart]) {
        let list = (1..).zip(list).map(|(id, smart)| playlist(id, Some(smart.clone().into())));
        told(app, LibraryEvent::Playlists(list.collect()));
    }

    fn holds(app: &Model, id: i64) -> &[i64] {
        &app.playlists.find(id).unwrap().tracks
    }

    fn editor(app: &Model) -> &Editor {
        app.playlists.editor.as_ref().unwrap()
    }

    #[test]
    fn a_new_one_is_made_of_what_the_editor_says_and_filled_once_told() {
        let mut app = app();
        let _ = send(&mut app, Message::NewPressed);
        // It asks nothing yet, and has no name.
        assert!(!editor(&app).savable());
        assert!(send(&mut app, Message::SavePressed).is_empty());
        assert_eq!(editor(&app).title(), "New Smart Playlist");
        let key = editor(&app).rules()[0].key;
        let _ = send(&mut app, Message::ValueChanged(key, "rock".into()));
        assert_eq!(editor(&app).said(), ("It has no name yet".to_owned(), true));
        let _ = send(&mut app, Message::NameChanged(" Rock ".into()));
        assert!(editor(&app).said().0.starts_with("2 songs now"));
        let _ = send(&mut app, Message::RuleAdded);
        let key = editor(&app).rules()[1].key;
        let _ = send(&mut app, Message::FieldChosen(key, Field::Year));
        let _ = send(&mut app, Message::ValueChanged(key, "90s".into()));
        assert!(editor(&app).rules()[1].wrong());
        assert_eq!(
            editor(&app).said(),
            ("\u{201c}Year is\u{201d} takes a value as 1994, or 1990-1999".to_owned(), true)
        );
        let _ = send(&mut app, Message::ValueChanged(key, "199".into()));
        let _ = send(&mut app, Message::SortChosen(By::Year));
        let _ = send(&mut app, Message::LimitChosen(Limits::Songs));
        assert_eq!(editor(&app).limit, "50");
        for wrong in ["", "0", "x", "1000000"] {
            let _ = send(&mut app, Message::LimitChanged(wrong.into()));
            assert!(!editor(&app).savable(), "{wrong}");
        }
        let _ = send(&mut app, Message::LimitChanged("5".into()));
        let made = send(&mut app, Message::SavePressed);
        assert!(app.playlists.editor.is_none());
        let expected = Smart {
            limit: NonZeroU32::new(5).map(Limit::Songs),
            ..smart("genre:rock year:1990-1999", By::Year)
        };
        assert_eq!(
            made,
            [LibraryCommand::CreateSmartPlaylist { name: "Rock".into(), smart: expected.clone().into() }]
        );

        keep(&mut app, &[expected]);
        assert_eq!(holds(&app, 1), [1]);
        assert_eq!(app.rows(Listing::Playlist).len(), 1);
    }

    #[test]
    fn it_opens_as_it_was_kept_and_only_what_changed_is_told() {
        for typed in [
            "genre:=rock -artist:x -live \"two words\"",
            "year:1990-1999 -year:1994 rating:>=4 -plays:<=3 plays:0 length:>5:00 length:3:00-3:59",
            "played:30d -played:2w played:>1y played:never -played:never played:today",
            "changed:yesterday changed:2024-05 -changed:>=2024-01-02 changed:<=2024-05-06 fav -fav",
        ] {
            let mut app = app();
            let kept = smart(typed, By::Random(4));
            keep(&mut app, std::slice::from_ref(&kept));
            let _ = send(&mut app, Message::EditPressed(1));
            assert_eq!(editor(&app).smart(), Ok(kept), "{typed}");
            assert!(send(&mut app, Message::SavePressed).is_empty());

            let _ = send(&mut app, Message::EditPressed(1));
            let _ = send(&mut app, Message::NameChanged("Other".into()));
            let renamed = LibraryCommand::RenamePlaylist { playlist: 1, name: "Other".into() };
            assert_eq!(send(&mut app, Message::SavePressed), [renamed]);
        }
    }

    #[test]
    fn every_question_has_a_name_of_its_own_and_takes_its_example() {
        for field in Field::ALL {
            let asks = Ask::of(field);
            for (at, ask) in asks.iter().enumerate() {
                let named = asks.iter().position(|other| other.label() == ask.label());
                assert_eq!(named, Some(at));
                // "1994, or 1990-1999" is two of them.
                let example = ask.example(field);
                for value in example.split([',', ' ']).filter(|part| !matches!(*part, "" | "or" | "to")) {
                    let condition = ask.test(field, value).map(|test| Condition {
                        field,
                        not: ask.not,
                        test,
                    });
                    let condition = condition.unwrap_or_else(|| panic!("{field:?} {ask:?} {value}"));
                    let (read, typed) = Ask::read(&condition);
                    assert_eq!(read, *ask, "{field:?} {value}");
                    assert_eq!(read.test(field, &typed), Some(condition.test), "{field:?} {typed}");
                }
            }
        }
        assert_eq!(Ask::that(Asking::Within).test(Field::LastPlayed, "today"), None);
        assert_eq!(Ask::that(Asking::AtLeast).test(Field::Plays, ">5"), None);
    }

    #[test]
    fn a_search_is_kept_as_it_finds_and_nothing_but_the_search_is_needed() {
        let mut app = app();
        let _ = update_app(&mut app, AppMessage::SearchChanged("genre:rock -\"song 3\"".into()));
        let _ = send(&mut app, Message::FromSearchPressed);
        assert_eq!(editor(&app).name, "genre:rock -\"song 3\"");
        assert!(editor(&app).savable() && editor(&app).said().0.starts_with("1 song now"));
        let made = send(&mut app, Message::SavePressed);
        let [LibraryCommand::CreateSmartPlaylist { smart, .. }] = &made[..] else {
            panic!("{made:?}");
        };
        assert_eq!(smart.smart().unwrap().fill(&app.tracks, NOW), [1]);
    }

    #[test]
    fn it_follows_opinions_plays_and_tracks_and_what_plays_goes_on() {
        let mut app = app();
        keep(&mut app, &[smart("fav", By::Title), smart("plays:0", By::Title)]);
        assert!(holds(&app, 1).is_empty());
        assert_eq!(holds(&app, 2), [1, 2, 3]);
        let loved = opinions::Message::FavouriteChosen { tracks: vec![2, 3], favourite: true };
        let _ = update_app(&mut app, AppMessage::Opinions(loved));
        assert_eq!(holds(&app, 1), [2, 3]);

        // Played from its list, a song leaves it once it counts: what is
        // queued stays, and it plays on.
        let _ = update_app(&mut app, AppMessage::PlaylistChosen(2));
        let _ = update_app(&mut app, AppMessage::TrackPressed(Listing::Playlist, 1));
        let queue = |app: &Model| -> Vec<i64> {
            app.queue.entries().iter().map(|entry| entry.track_id).collect()
        };
        assert_eq!(queue(&app), [1, 2, 3]);
        app.tracks[0].play_count = 1;
        app.plays_changed();
        let effects = update_app(&mut app, AppMessage::Smart(Message::ClockLookedAt));
        assert_eq!(holds(&app, 2), [2, 3]);
        assert_eq!(app.rows(Listing::Playlist), [1, 2]);
        assert_eq!(queue(&app), [1, 2, 3]);
        assert_eq!(app.queue.current().map(|entry| entry.track_id), Some(1));
        assert_eq!(app.playback.transport(), playback::Transport::Playing);
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Player(_))));

        let mut changed = song(4, "Rock", 1980);
        changed.opinion.rating.value = Rating::of(3);
        told(&mut app, LibraryEvent::Changed(vec![changed]));
        assert_eq!(holds(&app, 2), [2, 3, 4]);
    }

    #[test]
    fn the_day_going_by_brings_it_and_a_search_up_to_date() {
        let mut app = app();
        app.tracks[0].last_played_ms = Some(NOW.utc_ms);
        app.tracks[0].play_count = 1;
        // A search asks the clock itself: it is of the day this test runs.
        app.tracks[1].last_played_ms = Some(Moment::now().utc_ms);
        let _ = update_app(&mut app, AppMessage::SearchChanged("played:today".into()));
        keep(&mut app, &[smart("played:yesterday", By::Title), smart("", By::Random(1))]);
        assert_eq!(app.rows(Listing::Library), [1]);
        assert!(holds(&app, 1).is_empty());
        let drawn = holds(&app, 2).to_vec();

        app.tracks[1].last_played_ms = None;
        let _ = update_app(&mut app, AppMessage::Smart(Message::ClockLookedAt));
        assert_eq!((app.rows(Listing::Library), holds(&app, 2)), (&[1][..], &drawn[..]));
        app.clock = || TOMORROW;
        let _ = update_app(&mut app, AppMessage::Smart(Message::ClockLookedAt));
        assert!(app.rows(Listing::Library).is_empty());
        assert_eq!(holds(&app, 1), [1]);
    }

    #[test]
    fn a_random_order_is_another_when_it_is_asked_for() {
        let mut app = app();
        keep(&mut app, &[smart("", By::Random(u32::MAX)), smart("", By::Title)]);
        let shuffled = LibraryCommand::SetSmartPlaylist {
            playlist: 1,
            smart: smart("", By::Random(0)).into(),
        };
        assert_eq!(send(&mut app, Message::ShufflePressed(1)), [shuffled]);
        assert!(send(&mut app, Message::ShufflePressed(2)).is_empty());
        // Edited, it stays in the order it is in.
        let _ = send(&mut app, Message::EditPressed(1));
        let _ = send(&mut app, Message::SortChosen(By::Random(0)));
        assert_eq!(editor(&app).by, By::Random(u32::MAX));
    }

    #[test]
    fn no_song_is_added_or_removed_by_hand_and_it_says_so() {
        let mut app = app();
        keep(&mut app, &[smart("", By::Title)]);
        let add = AppMessage::AddToPlaylistPressed { playlist: 1, tracks: vec![1] };
        for by_hand in [add, AppMessage::RemoveFromPlaylistPressed(vec![1])] {
            let effects = update_app(&mut app, by_hand);
            assert!(!effects.iter().any(|effect| matches!(effect, Effect::Library(_))));
            let notice = app.playlists.notice().unwrap();
            assert!(notice.said.contains("fills itself"), "{}", notice.said);
            let closed = super::super::playlists::Message::NoticeClosed;
            let _ = update_app(&mut app, AppMessage::Playlists(closed));
        }
        assert_eq!(app.playlists.by_hand().count(), 0);
    }

    #[test]
    fn one_that_cannot_be_read_is_there_empty_and_not_opened_to_be_written_over() {
        let mut app = app();
        let newer = Kept::read("{\"version\":2}".to_owned());
        told(&mut app, LibraryEvent::Playlists(vec![playlist(1, Some(newer))]));
        assert!(app.playlists.chosen().is_some_and(|chosen| chosen.tracks.is_empty()));
        let _ = send(&mut app, Message::EditPressed(1));
        assert!(app.playlists.editor.is_none());
    }

    #[test]
    fn one_that_does_not_show_waits_until_it_does() {
        let mut app = app();
        let _ = update_app(&mut app, AppMessage::Tabs(tabs::Message::Close(Kind::Playlists)));
        keep(&mut app, &[smart("genre:rock", By::Title)]);
        assert!(holds(&app, 1).is_empty());
        let _ = update_app(&mut app, AppMessage::Tabs(tabs::Message::Open(Kind::Playlists)));
        assert_eq!(holds(&app, 1), [1, 3]);
    }
}
