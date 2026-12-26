//! The Lyric Finder: finds a song by a line of its lyrics, and plays it from
//! there.
//!
//! The lyrics are searched by an index of them (`crate::library::lyric_index`),
//! a thread that is there while the tab is open, also behind another tab: it
//! is given the songs of the library when the tab opens, and again when the
//! library is through with a change. Closing the tab ends it, and with it
//! the looking up of the songs that have no lyrics (`super::lyrics_lookup`).
//!
//! What was found stays, with the phrase it was found by, until the songs of
//! the next phrase are there; more songs of the same phrase go behind those
//! there. So no row moves under the pointer.
//!
//! A song that is pressed goes right behind what the queue is at and plays at
//! once, from a moment before its line. The next one takes its place for as
//! long as it is still what the queue is at: trying five leaves one.

use super::lyrics_lookup::Rests;
use super::{tabs, Effect, Model};
use crate::library::lrclib::Question;
use crate::library::lyric_index::{Hit, Song, Told};
use crate::library::{LibraryEvent, Phrase};

/// How long before its line a song starts.
const BEFORE_LINE_MS: u64 = 5_000;

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// This was typed in the search of the tab.
    Typed(String),
    /// The song of this id was pressed among those found.
    Pressed(i64),
    /// The index told something.
    Index(Told),
}

/// What an update asks of the index, which is there while the tab is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Work {
    /// The songs there are: the index starts with the first word of them.
    Songs(Vec<Song>),
    Search { search: u64, typed: String },
    /// These words were found for the track.
    Found { track: i64, words: String },
    /// The tab was closed.
    Close,
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {
    index: Index,
    typed: String,
    /// The number of the last search: what is told of any other is passed
    /// over. It counts on when the tab closes.
    search: u64,
    found: Option<Found>,
    progress: Option<Progress>,
    /// The queue's entry of the song that was pressed last.
    played: Option<u64>,
}

/// Whether the index is there, and has the songs as the library does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Index {
    /// The library has not told its tracks yet. Its database may be of an
    /// older version until it has, so the index waits for that.
    #[default]
    Awaited,
    /// It is not there, as the tab is not.
    Closed,
    Current,
    /// The library is changing, and is not through with it.
    Changing,
    /// The library changed: the songs are to be given again.
    Behind,
}

#[derive(Debug, Clone)]
struct Found {
    search: u64,
    phrase: Phrase,
    hits: Vec<Hit>,
}

/// How far the index is with the songs' own lyrics.
#[derive(Debug, Clone, Copy)]
enum Progress {
    Reading { read: usize, of: usize },
    /// All are read: so many songs have lyrics, and so many have none.
    Read { with: usize, without: usize },
}

/// What the bar under the search says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Bar {
    /// The songs' own lyrics are read.
    Reading { read: usize, of: usize },
    /// Missing ones are looked up, unless that rests for a while.
    Fetching { asked: usize, of: usize, rests: Option<Rests> },
    /// There is nothing left to do. How many songs have none is told where
    /// the lookup is off.
    Done { with: usize, without: Option<usize> },
}

impl State {
    /// What is typed in the search.
    pub(super) fn typed(&self) -> &str {
        &self.typed
    }

    /// The phrase the songs were found by, and these; none before there is
    /// one long enough to look for. It is the one before while the songs of
    /// the next are looked for.
    pub(super) fn found(&self) -> Option<(&Phrase, &[Hit])> {
        self.found.as_ref().map(|found| (&found.phrase, &found.hits[..]))
    }

    /// The library told something. The index is given the songs again once
    /// that is all of it, not for each part.
    pub(super) fn library_changed(&mut self, event: &LibraryEvent) {
        self.index = match (event, self.index) {
            (LibraryEvent::Loaded(_), Index::Awaited) => Index::Closed,
            (LibraryEvent::Changed(_) | LibraryEvent::MetadataBatch(_), Index::Current) => {
                Index::Changing
            }
            (LibraryEvent::Complete, Index::Changing) => Index::Behind,
            (_, index) => index,
        };
    }

    fn has_index(&self) -> bool {
        !matches!(self.index, Index::Awaited | Index::Closed)
    }

    /// The search for what is typed, if that is long enough to look for.
    fn searches(&self) -> Option<Effect> {
        Phrase::of(&self.typed)?;
        Some(Effect::LyricFinder(Work::Search {
            search: self.search,
            typed: self.typed.clone(),
        }))
    }
}

/// How far reading and looking up are; none while the tab was just opened.
pub(super) fn bar(model: &Model) -> Option<Bar> {
    Some(match model.lyric_finder.progress? {
        Progress::Reading { read, of } => Bar::Reading { read, of },
        Progress::Read { with, without } => match model.lyrics_lookup.going() {
            Some(going) => Bar::Fetching {
                asked: going.asked,
                of: going.of,
                rests: going.rests,
            },
            None => Bar::Done {
                with,
                without: (!model.lyrics_lookup.enabled()).then_some(without),
            },
        },
    })
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let state = &mut model.lyric_finder;
    match message {
        Message::Typed(typed) if typed != state.typed => {
            state.typed = typed;
            state.search += 1;
            let searches = state.searches();
            if searches.is_none() {
                state.found = None;
            }
            // An index that is yet to start is asked as it does.
            return searches.filter(|_| state.has_index()).into_iter().collect();
        }
        Message::Typed(_) => {}
        Message::Pressed(track) => return play(model, track),
        // The last words of one that was closed.
        Message::Index(_) if !state.has_index() => {}
        Message::Index(Told::Reading { read, of }) => {
            state.progress = Some(Progress::Reading { read, of });
        }
        Message::Index(Told::Read { with, without, unasked }) => {
            state.progress = Some(Progress::Read { with, without });
            model.lyrics_lookup.ask_about(unasked);
        }
        Message::Index(Told::Found { search, hits }) if search == state.search => {
            match &mut state.found {
                Some(found) if found.search == search => found.hits.extend(hits),
                found => {
                    *found = Phrase::of(&state.typed).map(|phrase| Found { search, phrase, hits });
                }
            }
        }
        Message::Index(Told::Found { .. }) => {}
    }
    Vec::new()
}

/// Plays the song from a moment before the line it was found by, or from its
/// start where that is sooner or not known. It is loaded there and only then
/// played, so that nothing before that is heard.
fn play(model: &mut Model, track: i64) -> Vec<Effect> {
    let state = &model.lyric_finder;
    let hit = state.found.iter().flat_map(|found| &found.hits).find(|hit| hit.track == track);
    let Some(hit) = hit.filter(|_| model.can_play(track)) else {
        return Vec::new();
    };
    let from_ms = hit.at_ms.unwrap_or(0).saturating_sub(BEFORE_LINE_MS);
    let current = model.queue.current().map(|entry| entry.key);
    let last = state.played.filter(|_| state.played == current);
    model.lyric_finder.played = model.queue.go_on_with([track], false).first().map(|entry| entry.key);
    if let Some(last) = last {
        model.queue.remove(last);
    }
    model.playback_failures = 0;
    let mut effects = model.cue_current(from_ms);
    effects.extend(model.playback.toggle().map(Effect::Player));
    effects
}

/// Words were found for the track, which had none: they are searched from
/// now on, while the index is there.
#[allow(dead_code)]
pub(super) fn found(model: &mut Model, track: i64, words: String) -> Option<Effect> {
    let state = &mut model.lyric_finder;
    if let Some(Progress::Read { with, without }) = &mut state.progress {
        *with += 1;
        *without = without.saturating_sub(1);
    }
    state.has_index().then_some(Effect::LyricFinder(Work::Found { track, words }))
}

/// Has the index be there while the tab is open, with the library as it is.
/// After every update.
pub(super) fn sync(model: &mut Model) -> Vec<Effect> {
    let open = model.tabs.is_open(tabs::Kind::LyricFinder);
    let state = &mut model.lyric_finder;
    if !open {
        if !state.has_index() {
            return Vec::new();
        }
        *state = State {
            index: Index::Closed,
            search: state.search,
            played: state.played,
            ..State::default()
        };
        model.lyrics_lookup.ask_about(Vec::new());
        return vec![Effect::LyricFinder(Work::Close)];
    }
    let searches = match state.index {
        Index::Awaited | Index::Current | Index::Changing => return Vec::new(),
        Index::Closed => state.searches(),
        // It goes on with the search it has.
        Index::Behind => None,
    };
    state.index = Index::Current;
    if let Some(mut found) = state.found.take() {
        found.hits.retain(|hit| model.playable(hit.track).is_some());
        model.lyric_finder.found = Some(found);
    }
    let present = model.tracks.iter().filter(|track| track.present);
    let songs = present.map(|track| Song {
        track: track.id,
        path: track.path.clone(),
        size: track.size,
        modified_ns: track.modified_ns,
        title_key: track.title_key().to_owned(),
        question: Question::of(track),
    });
    let songs = Effect::LyricFinder(Work::Songs(songs.collect()));
    std::iter::once(songs).chain(searches).collect()
}
