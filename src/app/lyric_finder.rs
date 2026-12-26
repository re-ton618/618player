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
    /// This is looked for from here on, or nothing any more.
    Search { search: u64, phrase: Option<Phrase> },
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

    /// Words were found for the track, which had none: it counts as one that
    /// has some, and is searched from here on.
    pub(super) fn gets(&mut self, track: i64, words: String) -> Effect {
        if let Some(Progress::Read { with, without }) = &mut self.progress {
            *with += 1;
            *without = without.saturating_sub(1);
        }
        Effect::LyricFinder(Work::Found { track, words })
    }

    fn has_index(&self) -> bool {
        !matches!(self.index, Index::Awaited | Index::Closed)
    }

    /// The last search, which is for `phrase`: none while what is typed is
    /// too short to look for.
    fn searches(&self, phrase: Option<Phrase>) -> Effect {
        Effect::LyricFinder(Work::Search { search: self.search, phrase })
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
            let phrase = Phrase::of(&state.typed);
            if phrase.is_none() {
                state.found = None;
            }
            // An index that is yet to start is asked as it does.
            return state.has_index().then(|| state.searches(phrase)).into_iter().collect();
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
    // Past the song's end, as in the lyrics of a longer version of it, a line
    // is no moment of this one.
    let end = model.track(track).and_then(|track| track.duration_ms);
    let at_ms = hit.at_ms.filter(|&at| end.is_none_or(|end| at < end));
    let from_ms = at_ms.unwrap_or(0).saturating_sub(BEFORE_LINE_MS);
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
        model.lyrics_lookup.closed();
        return vec![Effect::LyricFinder(Work::Close)];
    }
    let searches = match state.index {
        Index::Awaited | Index::Current | Index::Changing => return Vec::new(),
        Index::Closed => Phrase::of(&state.typed).map(|phrase| state.searches(Some(phrase))),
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

#[cfg(test)]
pub(super) mod tests {
    use std::time::Duration;

    use super::super::queue::Repeat;
    use super::super::{lyrics_lookup, update as app_update, Listing, Message as AppMessage};
    use super::*;
    use crate::audio::{Command, Event};
    use crate::library::{lrclib, test_track, ListenEnd, LibraryCommand, Track};

    fn song(id: i64) -> Track {
        let mut track = test_track(id, format!("/music/{id}.flac").into(), Some("album"));
        track.artist = Some("Someone".to_owned());
        track.duration_ms = Some(180_000);
        track
    }

    fn library(app: &mut Model, event: LibraryEvent) -> Vec<Effect> {
        app_update(app, AppMessage::LibraryEvent(event))
    }

    fn tabs(app: &mut Model, message: tabs::Message) -> Vec<Effect> {
        app_update(app, AppMessage::Tabs(message))
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        app_update(app, AppMessage::LyricFinder(message))
    }

    fn typed(app: &mut Model, text: &str) -> Vec<Effect> {
        send(app, Message::Typed(text.to_owned()))
    }

    fn told(app: &mut Model, told: Told) {
        let effects = send(app, Message::Index(told));
        assert!(works(&effects).is_empty(), "{effects:?}");
    }

    fn hit(track: i64, at_ms: Option<u64>) -> Hit {
        let said = "the paper boats go down the river".to_owned();
        Hit { track, said, at_ms }
    }

    /// The tab open on a library of eight songs.
    fn app() -> Model {
        let mut app = Model::default();
        let _ = library(&mut app, LibraryEvent::Loaded((1..=8).map(song).collect()));
        let _ = tabs(&mut app, tabs::Message::Open(tabs::Kind::LyricFinder));
        app
    }

    /// The tab of `app`, whose library has told its tracks, has found these
    /// songs, each with a line at that moment.
    pub(in crate::app) fn finds(app: &mut Model, hits: &[(i64, Option<u64>)]) {
        let _ = tabs(app, tabs::Message::Open(tabs::Kind::LyricFinder));
        let _ = typed(app, "paper boats");
        let hits = hits.iter().map(|&(track, at_ms)| hit(track, at_ms)).collect();
        told(app, Told::Found { search: app.lyric_finder.search, hits });
    }

    pub(in crate::app) fn press(app: &mut Model, track: i64) -> Vec<Effect> {
        send(app, Message::Pressed(track))
    }

    /// What `effects` ask of the index.
    fn works(effects: &[Effect]) -> Vec<&Work> {
        let works = effects.iter().filter_map(|effect| match effect {
            Effect::LyricFinder(work) => Some(work),
            _ => None,
        });
        works.collect()
    }

    /// The tracks of the only thing `effects` ask of the index.
    fn given(effects: &[Effect]) -> Vec<i64> {
        match works(effects)[..] {
            [Work::Songs(songs)] => songs.iter().map(|song| song.track).collect(),
            ref other => panic!("the songs are given, and nothing else: {other:?}"),
        }
    }

    /// The number of the only thing `effects` ask of the index, a search.
    fn searched(effects: &[Effect]) -> u64 {
        match works(effects)[..] {
            [&Work::Search { search, .. }] => search,
            ref other => panic!("a search is asked, and nothing else: {other:?}"),
        }
    }

    fn found(app: &Model) -> Option<(Phrase, Vec<i64>)> {
        let (phrase, hits) = app.lyric_finder.found()?;
        Some((phrase.clone(), hits.iter().map(|hit| hit.track).collect()))
    }

    fn by(phrase: &str, tracks: &[i64]) -> Option<(Phrase, Vec<i64>)> {
        Some((Phrase::of(phrase).unwrap(), tracks.to_vec()))
    }

    /// The queue's tracks, and the one it is at.
    fn queue(app: &Model) -> (Vec<i64>, Option<i64>) {
        let entries = app.queue.entries().iter().map(|entry| entry.track_id);
        (entries.collect(), app.queue.current().map(|entry| entry.track_id))
    }

    /// The song that is loaded somewhere in it and then played, and where.
    fn starts(effects: &[Effect]) -> (u64, String, Duration) {
        let mut commands = effects.iter().filter_map(|effect| match effect {
            Effect::Player(command) => Some(command),
            _ => None,
        });
        let (first, second) = (commands.next(), commands.next());
        let (Some(Command::Cue { ticket, path, position, .. }), Some(Command::Play)) = (first, second) else {
            panic!("it is loaded where it is to start, and played: {effects:?}");
        };
        (*ticket, path.display().to_string(), *position)
    }

    #[test]
    fn the_index_has_the_songs_that_are_there_from_when_the_library_told_them_until_the_tab_closes() {
        let mut app = Model::default();
        let opened = tabs(&mut app, tabs::Message::Open(tabs::Kind::LyricFinder));
        assert!(works(&opened).is_empty());
        assert!(works(&typed(&mut app, "paper")).is_empty());

        let mut tracks: Vec<Track> = (1..=3).map(song).collect();
        tracks[1].present = false;
        let effects = library(&mut app, LibraryEvent::Loaded(tracks));
        let [Work::Songs(songs), Work::Search { search: 1, phrase: asked }] = works(&effects)[..] else {
            panic!("the songs, then what was typed by then: {effects:?}");
        };
        assert_eq!(*asked, Phrase::of("paper"));
        assert_eq!(songs.iter().map(|song| song.track).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(songs[1].question, Question::of(&song(3)));

        // Not again for what changes nothing, nor for each part of a change.
        assert!(works(&library(&mut app, LibraryEvent::Complete)).is_empty());
        assert!(works(&library(&mut app, LibraryEvent::Changed(vec![song(2)]))).is_empty());
        assert!(works(&library(&mut app, LibraryEvent::MetadataBatch(vec![song(2)]))).is_empty());
        // Behind another tab it is there all the same.
        assert!(works(&tabs(&mut app, tabs::Message::Open(tabs::Kind::Albums))).is_empty());
        assert_eq!(given(&library(&mut app, LibraryEvent::Complete)), [1, 2, 3]);

        let effects = tabs(&mut app, tabs::Message::Close(tabs::Kind::LyricFinder));
        assert_eq!(works(&effects), [&Work::Close]);
        assert!(works(&library(&mut app, LibraryEvent::Changed(vec![song(4)]))).is_empty());
        assert!(works(&library(&mut app, LibraryEvent::Complete)).is_empty());
        let effects = tabs(&mut app, tabs::Message::Open(tabs::Kind::LyricFinder));
        assert_eq!(given(&effects), [1, 2, 3, 4]);
    }

    #[test]
    fn what_was_found_stays_until_the_songs_of_the_next_phrase_are_there() {
        let mut app = app();
        let nothing = |app: &mut Model| {
            matches!(works(&typed(app, "p"))[..], [Work::Search { phrase: None, .. }])
        };
        assert!(nothing(&mut app));
        assert_eq!(found(&app), None);

        let paper = searched(&typed(&mut app, "paper"));
        told(&mut app, Told::Found { search: paper, hits: vec![hit(2, None), hit(1, None)] });
        assert_eq!(found(&app), by("paper", &[2, 1]));
        // Read since: behind those there.
        told(&mut app, Told::Found { search: paper, hits: vec![hit(3, None)] });
        assert_eq!(found(&app), by("paper", &[2, 1, 3]));
        assert!(works(&typed(&mut app, "paper")).is_empty());

        let boats = searched(&typed(&mut app, "paper boats"));
        assert_eq!(app.lyric_finder.typed(), "paper boats");
        told(&mut app, Told::Found { search: paper, hits: vec![hit(4, None)] });
        assert_eq!(found(&app), by("paper", &[2, 1, 3]));
        told(&mut app, Told::Found { search: boats, hits: vec![hit(5, None)] });
        assert_eq!(found(&app), by("paper boats", &[5]));

        // Nothing found is an answer too.
        let none = searched(&typed(&mut app, "paper boots"));
        told(&mut app, Told::Found { search: none, hits: Vec::new() });
        assert_eq!(found(&app), by("paper boots", &[]));

        // Too short, it finds nothing, nor does what was asked before.
        let last = searched(&typed(&mut app, "pa"));
        assert!(nothing(&mut app));
        assert_eq!(found(&app), None);
        told(&mut app, Told::Found { search: last, hits: vec![hit(1, None)] });
        assert_eq!(found(&app), None);
    }

    #[test]
    fn a_closed_tab_keeps_nothing_and_takes_no_last_words() {
        let mut app = app();
        finds(&mut app, &[(1, None)]);
        let search = app.lyric_finder.search;
        told(&mut app, Told::Read { with: 1, without: 7, unasked: Vec::new() });
        let _ = tabs(&mut app, tabs::Message::Close(tabs::Kind::LyricFinder));

        told(&mut app, Told::Found { search, hits: vec![hit(1, None)] });
        told(&mut app, Told::Read { with: 1, without: 7, unasked: vec![2] });
        assert_eq!((app.lyric_finder.typed(), found(&app), bar(&app)), ("", None, None));
        assert_eq!(app.lyrics_lookup.going(), None);

        // An answer to the last visit's search is none to this one's.
        let _ = tabs(&mut app, tabs::Message::Open(tabs::Kind::LyricFinder));
        assert_ne!(searched(&typed(&mut app, "paper")), search);
    }

    fn choose_lookup(app: &mut Model, on: bool) -> Vec<Effect> {
        app_update(app, AppMessage::LyricsLookup(lyrics_lookup::Message::Chosen(on)))
    }

    #[test]
    fn the_bar_tells_of_reading_then_of_fetching_while_that_is_on_and_then_how_many_have_lyrics() {
        let mut app = app();
        assert_eq!(bar(&app), None);
        told(&mut app, Told::Reading { read: 3, of: 8 });
        assert_eq!(bar(&app), Some(Bar::Reading { read: 3, of: 8 }));
        told(&mut app, Told::Read { with: 5, without: 3, unasked: vec![6, 7] });
        assert_eq!(bar(&app), Some(Bar::Done { with: 5, without: Some(3) }));

        let _ = choose_lookup(&mut app, true);
        assert_eq!(bar(&app), Some(Bar::Fetching { asked: 0, of: 2, rests: None }));
        // Words that are found count at once, and go to the index.
        let words = "The paper boats go down the river".to_owned();
        let answer = lrclib::Answer::Found(lrclib::Found::Words(words.clone()));
        let answered = AppMessage::LyricsLookup(lyrics_lookup::Message::Answered(answer));
        let effects = app_update(&mut app, answered);
        assert_eq!(works(&effects), [&Work::Found { track: 6, words }]);
        assert_eq!(bar(&app), Some(Bar::Fetching { asked: 1, of: 2, rests: None }));
        let _ = choose_lookup(&mut app, false);
        assert_eq!(bar(&app), Some(Bar::Done { with: 6, without: Some(2) }));

        // Nothing left to ask about.
        told(&mut app, Told::Read { with: 5, without: 3, unasked: Vec::new() });
        let _ = choose_lookup(&mut app, true);
        assert_eq!(bar(&app), Some(Bar::Done { with: 5, without: None }));
    }

    #[test]
    fn a_song_plays_from_five_seconds_before_its_line_or_from_its_start() {
        for (at_ms, from_ms) in [
            (Some(65_250), 60_250),
            (Some(5_000), 0),
            (Some(3_000), 0),
            (Some(0), 0),
            (Some(200_000), 0),
            (None, 0),
        ] {
            let mut app = app();
            finds(&mut app, &[(2, at_ms)]);
            let (_, path, position) = starts(&press(&mut app, 2));
            assert_eq!((path.as_str(), position), ("/music/2.flac", Duration::from_millis(from_ms)));
            assert_eq!(app.playback.position_ms(), from_ms);
            assert_eq!(app.playback.transport(), super::super::playback::Transport::Playing);
        }
    }

    #[test]
    fn a_song_that_went_away_since_it_was_found_does_nothing_and_goes_with_the_next_change() {
        let mut app = app();
        finds(&mut app, &[(1, None), (2, None)]);
        let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Library, 5));
        let before = queue(&app);
        let mut gone = song(2);
        gone.present = false;
        let _ = library(&mut app, LibraryEvent::Changed(vec![gone]));
        assert!(press(&mut app, 2).is_empty());
        assert_eq!(queue(&app), before);
        let _ = library(&mut app, LibraryEvent::Complete);
        assert_eq!(found(&app), by("paper boats", &[1]));
    }

    #[test]
    fn five_presses_leave_one_song_in_the_queue_which_goes_on_behind_it() {
        for shuffled in [false, true] {
            let mut app = app();
            app.queue.set_shuffle(shuffled);
            app.queue.set_repeat(Repeat::All);
            let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Library, 6));
            let (mut order, _) = queue(&app);
            let place = order.iter().position(|&track| track == 6).unwrap() + 1;
            finds(&mut app, &[(1, None), (2, Some(30_000)), (3, None)]);
            for track in [1, 2, 3, 1, 2] {
                let _ = press(&mut app, track);
            }
            // Again: from its line again, and still there once.
            assert_eq!(starts(&press(&mut app, 2)).2, Duration::from_secs(25));
            order.insert(place, 2);
            assert_eq!(queue(&app), (order.clone(), Some(2)));

            // Played past, it stays, and the next has a place of its own.
            let _ = app_update(&mut app, AppMessage::NextPressed);
            let after = order[(place + 1) % order.len()];
            assert_eq!(queue(&app), (order.clone(), Some(after)));
            let _ = press(&mut app, 3);
            assert_eq!(queue(&app).0.len(), order.len() + 1);
            assert_eq!(queue(&app).1, Some(3));

            // The order they were queued in has both where they were pressed.
            app.queue.set_shuffle(false);
            let mut queued: Vec<i64> = (1..=8).collect();
            for (behind, track) in [(6, 2), (after, 3)] {
                let at = queued.iter().position(|&track| track == behind).unwrap();
                queued.insert(at + 1, track);
            }
            assert_eq!(queue(&app).0, queued);
        }
    }

    #[test]
    fn a_song_found_with_an_empty_queue_is_all_of_it() {
        let mut app = app();
        finds(&mut app, &[(1, None), (2, None)]);
        let _ = press(&mut app, 1);
        let _ = press(&mut app, 2);
        assert_eq!(queue(&app), (vec![2], Some(2)));
    }

    #[test]
    fn a_song_that_is_left_for_a_found_one_was_skipped_and_only_what_is_heard_of_that_counts() {
        let mut app = app();
        let hear = |app: &mut Model, ticket, seconds: std::ops::RangeInclusive<u64>| {
            let at = |second| Event::Position { ticket, position: Duration::from_secs(second) };
            let told = seconds.flat_map(|second| app_update(app, AppMessage::Player(at(second))));
            let listens = told.filter_map(|effect| match effect {
                Effect::Library(LibraryCommand::RecordListen(listen)) => Some(listen),
                _ => None,
            });
            listens.collect::<Vec<_>>()
        };
        finds(&mut app, &[(1, Some(105_000)), (2, None)]);
        let (ticket, ..) = starts(&press(&mut app, 1));
        // A tenth of three minutes makes a play.
        assert!(!hear(&mut app, ticket, 100..=117).iter().any(|listen| listen.counted));
        assert!(hear(&mut app, ticket, 118..=118).iter().any(|listen| listen.counted));

        let effects = press(&mut app, 2);
        let skipped = effects.iter().find_map(|effect| match effect {
            Effect::Library(LibraryCommand::RecordListen(listen)) => Some(listen),
            _ => None,
        });
        let skipped = skipped.map(|listen| (listen.track_id, listen.heard_ms, listen.end));
        assert_eq!(skipped, Some((1, 18_000, Some(ListenEnd::Skipped))));
    }
}
