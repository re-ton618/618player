//! Looking up the lyrics of songs that have none on LRCLIB, once the user
//! has turned that on in Settings: it tells lrclib.net what is listened to,
//! and once the Lyric Finder is opened, which songs without lyrics the
//! library has. Until then nothing is sent.
//!
//! The song that plays is asked about, and while the Lyric Finder is open
//! every other song without lyrics too, one after another behind the one
//! that plays. One question is out at a time: the next waits for the
//! answer, for a moment after it, and for as long as LRCLIB says when it is
//! asked too much. A song there was no answer about is asked about again.
//! What came of it goes to the library (`crate::library::lrclib`), which
//! puts the words in an `.lrc` beside the song, or keeps them itself where
//! it cannot, and remembers the songs there was nothing for.
//!
//! The choice is in none of the app's own backups and shared preferences
//! (`super::backup`), so that nothing pasted or imported turns it on. It is
//! kept with the other settings, which Android's own backup of the phone
//! may carry to the user's next one.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nsh_core::prelude::*;

use super::lyrics::Shown;
use super::playback::Transport;
use super::store::Store;
use super::{room, Effect, Message as AppMessage, Model};
use crate::library::lrclib::{Answer, Found, Lookup, Question};
use crate::library::{parse_lyrics, LibraryCommand, LibraryEvent};
use crate::platform::web;

const HEADER: &str = "618player-lyrics-lookup-v1";
/// Who asks, as LRCLIB wants to be told.
const USER_AGENT: &str = concat!(
    "618player/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/re-ton618/618player)"
);
/// The least time between an answer and the next question.
const PAUSE: Duration = Duration::from_millis(500);
/// How long nothing is asked after there was no answer: the computer is
/// offline, or LRCLIB is not well.
const FAILURE_REST: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Message {
    /// Lyrics are to be looked up, or not (the Settings tab).
    Chosen(bool),
    /// What came of the question that was out.
    Answered(Answer),
    /// The next question may be asked.
    Rested,
}

/// What an update asks of the world outside the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Work {
    /// Keeps the choice for the next launch.
    Save(bool),
    /// Asks LRCLIB; it comes back as [`Message::Answered`].
    Ask(Question),
    /// Comes back as [`Message::Rested`] after this long.
    Rest(Duration),
}

/// Whether lyrics are looked up, how far that is, and what is known of the
/// current track.
#[derive(Debug, Clone, Default)]
pub(super) struct State {
    enabled: bool,
    phase: Phase,
    /// The last track without lyrics that was current.
    subject: Option<Subject>,
    visit: Visit,
}

/// What is asked for the Lyric Finder, from when it is opened until it is
/// closed.
#[derive(Debug, Clone, Default)]
struct Visit {
    /// The songs to ask about, the next one first. Each stays until there
    /// is an answer about it.
    waiting: VecDeque<i64>,
    /// How many answers there were.
    asked: usize,
    /// The songs they were about, unless their tags were read again since.
    /// The finder's list may have been made before the library kept the
    /// answer, and name them still.
    answered: HashSet<i64>,
}

/// A track whose file has no lyrics, and what is known of looking it up.
#[derive(Debug, Clone)]
struct Subject {
    track: i64,
    /// What its tags have LRCLIB be asked, made once rather than for every
    /// update; none when it cannot be asked about.
    question: Option<Question>,
    /// The library changed since: its tags may have.
    stale: bool,
    known: Known,
    /// There was no answer about it. It has no turn before the Lyric
    /// Finder's songs then: LRCLIB may fail at this song alone, which is
    /// not to keep it from them.
    failed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Phase {
    /// Nothing is out: a question may be asked.
    #[default]
    Idle,
    /// The question about this track is out.
    Asking { track: i64, question: Question },
    /// Nothing is asked until [`Message::Rested`]: for the moment after an
    /// answer, or because there was none.
    Resting(Option<Rests>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Known {
    /// The library was asked, and has not told yet.
    Awaited,
    Told(Option<Lookup>),
}

/// Why nothing is asked for a while though there are songs to ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rests {
    /// LRCLIB asks for a break.
    Asked,
    /// It could not be reached, or gave no answer to go by.
    Unreached,
}

/// How far looking up the songs of the whole library is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Going {
    /// The songs that were asked about since the tab was opened, and those
    /// and the ones that are left.
    pub(super) asked: usize,
    pub(super) of: usize,
    pub(super) rests: Option<Rests>,
}

impl State {
    /// As the user left it.
    pub(super) fn restored() -> Self {
        Self {
            enabled: saved(),
            ..Self::default()
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    /// These songs without lyrics are to be asked about too, behind the one
    /// that plays, in place of those that were. What was asked about since
    /// the Lyric Finder was opened stays counted.
    pub(super) fn ask_about(&mut self, mut songs: Vec<i64>) {
        songs.retain(|track| !self.visit.answered.contains(track));
        self.visit.waiting = songs.into();
    }

    /// The Lyric Finder was closed: none but the song that plays is asked
    /// about, and the next visit counts from its own start.
    pub(super) fn closed(&mut self) {
        self.visit = Visit::default();
    }

    /// How far asking about the finder's songs is; none with nothing left
    /// to ask, or the lookup off.
    pub(super) fn going(&self) -> Option<Going> {
        let Visit { waiting, asked, .. } = &self.visit;
        (self.enabled && !waiting.is_empty()).then(|| Going {
            asked: *asked,
            of: asked + waiting.len(),
            rests: match self.phase {
                Phase::Resting(rests) => rests,
                Phase::Idle | Phase::Asking { .. } => None,
            },
        })
    }

    /// What is known of the lyrics of `track`, whose file has none.
    pub(super) fn shown(&self, track: i64) -> Shown {
        if self.enabled && matches!(self.phase, Phase::Asking { track: asked, .. } if asked == track) {
            return Shown::LookingUp;
        }
        match self.subject.as_ref().filter(|subject| subject.track == track) {
            Some(subject) if subject.found() == Some(&Found::Instrumental) => Shown::Instrumental,
            _ => Shown::Missing,
        }
    }

    /// The library told something: the tags of the current track may be
    /// others, and those of the tracks it read again.
    pub(super) fn library_changed(&mut self, event: &LibraryEvent) {
        if let Some(subject) = &mut self.subject {
            subject.stale = true;
        }
        if let LibraryEvent::MetadataBatch(tracks) = event {
            for track in tracks {
                self.visit.answered.remove(&track.id);
            }
        }
    }

    /// Asks `question` about `track`, with none out.
    fn ask(&mut self, track: i64, question: Question) -> Effect {
        self.phase = Phase::Asking {
            track,
            question: question.clone(),
        };
        Effect::LyricsLookup(Work::Ask(question))
    }
}

impl Subject {
    /// What was kept of looking the track up, while its tags are the ones
    /// it was looked up by.
    fn lookup(&self) -> Option<&Lookup> {
        match &self.known {
            Known::Told(Some(lookup)) => Some(lookup),
            Known::Told(None) | Known::Awaited => None,
        }
        .filter(|lookup| lookup.is_of(self.question.as_ref()))
    }

    fn found(&self) -> Option<&Found> {
        self.lookup().map(|lookup| &lookup.found)
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::Chosen(enabled) => {
            if model.lyrics_lookup.enabled != enabled {
                model.lyrics_lookup.enabled = enabled;
                return vec![Effect::LyricsLookup(Work::Save(enabled))];
            }
        }
        Message::Answered(answer) => return answered(model, answer),
        Message::Rested => model.lyrics_lookup.phase = Phase::Idle,
    }
    Vec::new()
}

/// The library told what it has kept of looking `track` up. An answer that
/// came meanwhile is newer.
pub(super) fn told(model: &mut Model, track: i64, lookup: Option<Lookup>) {
    if let Some(subject) = &mut model.lyrics_lookup.subject
        && subject.track == track
        && subject.known == Known::Awaited
    {
        subject.known = Known::Told(lookup);
    }
}

/// Takes up the answer to the question that was out. It is kept for the
/// track it was asked about, whichever plays by now; but not once the user
/// has turned the lookup off, nor for a track whose tags were put right
/// meanwhile, which is asked about anew.
fn answered(model: &mut Model, answer: Answer) -> Vec<Effect> {
    let (found, rests, after) = match answer {
        Answer::Found(found) => (Some(found), None, PAUSE),
        Answer::Later(after) => (None, Some(Rests::Asked), after),
        Answer::Failed(error) => {
            eprintln!("Lyrics lookup failed: {error}");
            (None, Some(Rests::Unreached), FAILURE_REST)
        }
    };
    let state = &mut model.lyrics_lookup;
    let phase = std::mem::replace(&mut state.phase, Phase::Resting(rests));
    let mut effects = vec![Effect::LyricsLookup(Work::Rest(after))];
    let Phase::Asking { track, question } = phase else {
        return effects;
    };
    let Some(found) = found else {
        // It goes behind the others, as [`Subject::failed`] says.
        if rests == Some(Rests::Unreached) {
            if state.visit.waiting.front() == Some(&track) {
                state.visit.waiting.rotate_left(1);
            }
            if let Some(subject) = &mut state.subject
                && subject.track == track
            {
                subject.failed = true;
            }
        }
        return effects;
    };
    let stands = model.track(track).and_then(Question::of).as_ref() == Some(&question);
    if model.lyrics_lookup.enabled && stands {
        let lookup = Lookup::new(question, found, (model.clock)().utc_ms);
        let finds = model.lyric_finder.has_index();
        let State { subject, visit, .. } = &mut model.lyrics_lookup;
        if let Some(subject) = subject
            && subject.track == track
        {
            subject.known = Known::Told(Some(lookup.clone()));
        }
        // The first of them, unless it was asked about because it plays.
        if let Some(at) = visit.waiting.iter().position(|&waiting| waiting == track) {
            visit.waiting.remove(at);
        }
        if finds {
            visit.asked += 1;
            visit.answered.insert(track);
            if let Found::Words(words) = &lookup.found {
                effects.push(model.lyric_finder.gets(track, words.clone()));
            }
        }
        effects.push(Effect::Library(LibraryCommand::KeepLyricsLookup {
            track,
            lookup,
        }));
    }
    effects
}

/// Has the next question asked: about the song that plays, else about the
/// next of the Lyric Finder's.
pub(super) fn sync(model: &mut Model) -> Option<Effect> {
    sync_current(model).or_else(|| ask_next(model))
}

/// Asks about the next song of the Lyric Finder's that can be asked about.
/// It is not asked about for being listened to, so it matters neither
/// whether anything plays nor whether a room is what is heard.
fn ask_next(model: &mut Model) -> Option<Effect> {
    if !model.lyrics_lookup.enabled || model.lyrics_lookup.phase != Phase::Idle {
        return None;
    }
    while let Some(&track) = model.lyrics_lookup.visit.waiting.front() {
        if let Some(question) = model.track(track).and_then(Question::of) {
            return Some(model.lyrics_lookup.ask(track, question));
        }
        // It is gone since, or its tags no longer say enough.
        model.lyrics_lookup.visit.waiting.pop_front();
    }
    None
}

/// Has the current track's lyrics, when its file has none, be those that
/// were looked up: what the library kept of an earlier lookup first, then,
/// if the user wants that and the track plays, LRCLIB's. A track whose tags
/// were put right starts over: what was found for the old ones is another
/// song's, unless it is in an `.lrc` beside it, as the library tells.
fn sync_current(model: &mut Model) -> Option<Effect> {
    if !model.lyrics.lacking() {
        return None;
    }
    let id = model.current_track()?.id;
    let subject = model.lyrics_lookup.subject.as_ref();
    let same = subject.is_some_and(|subject| subject.track == id);
    if !same || subject.is_some_and(|subject| subject.stale) {
        let question = model.current_track().and_then(Question::of);
        match &mut model.lyrics_lookup.subject {
            Some(subject) if same && subject.question == question => subject.stale = false,
            subject => {
                *subject = Some(Subject {
                    track: id,
                    question,
                    stale: false,
                    known: Known::Awaited,
                    failed: false,
                });
                model.lyrics.set_found(None);
                return Some(Effect::Library(LibraryCommand::FindLyricsLookup(id)));
            }
        }
    }
    // Some were found, and show.
    if model.lyrics.shown() != Shown::Missing {
        return None;
    }
    let state = &model.lyrics_lookup;
    let subject = state.subject.as_ref()?;
    if subject.known == Known::Awaited {
        return None;
    }
    if let Some(Found::Words(words)) = subject.found()
        && let Some(lyrics) = parse_lyrics(words)
    {
        model.lyrics.set_found(Some(lyrics));
        return None;
    }
    if !state.enabled
        || state.phase != Phase::Idle
        || (subject.failed && !state.visit.waiting.is_empty())
        || model.playback.transport() != Transport::Playing
        || room::showing(model).is_some()
        || (subject.lookup()).is_some_and(|lookup| lookup.holds((model.clock)().utc_ms))
    {
        return None;
    }
    let question = subject.question.clone()?;
    Some(model.lyrics_lookup.ask(id, question))
}

/// Carries out `work`, under the store's owner.
pub(super) fn carry_out(store: Store, work: Work) {
    let tell = move |message| store.dispatch(AppMessage::LyricsLookup(message));
    match work {
        Work::Save(enabled) => save(enabled),
        Work::Ask(question) => {
            spawn(async move { tell(Message::Answered(ask(&question).await)) });
        }
        Work::Rest(after) => {
            spawn(async move {
                timer(after).await;
                tell(Message::Rested);
            });
        }
    }
}

/// Asks LRCLIB. It is told who asks, and no other address is followed to:
/// the user agreed to this one.
async fn ask(question: &Question) -> Answer {
    let answer = match web::get(question.url(), USER_AGENT, false).await {
        Ok(response) => question.answer(
            response.status(),
            response.header("Retry-After"),
            &response.body,
            chrono::Utc::now(),
        ),
        Err(error) => Answer::Failed(error),
    };
    match answer {
        Answer::Later(after) => Answer::Later(spread(after)),
        answer => answer,
    }
}

/// `after` and up to 30% more, so that the players that were turned away
/// at one moment do not all come back at another.
fn spread(after: Duration) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    after + after.mul_f64(0.3 * f64::from(nanos) / 1e9)
}

/// Whether the user turned the lookup on. A file that cannot be read, or
/// says anything else, does not.
fn saved() -> bool {
    load_from(&choice_path())
}

fn save(enabled: bool) {
    if let Err(error) = save_to(&choice_path(), enabled) {
        eprintln!("Lyrics lookup save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/lyrics-lookup-v1.txt")
}

fn load_from(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|contents| {
        let mut lines = contents.lines();
        lines.next() == Some(HEADER) && lines.next() == Some("online=on")
    })
}

fn save_to(path: &Path, enabled: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let online = if enabled { "on" } else { "off" };
    fs::write(path, format!("{HEADER}\nonline={online}\n"))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use tempfile::tempdir;

    use super::super::lyrics::{current_lyrics, Request};
    use super::super::tabs::{Kind, Message as TabMessage};
    use super::super::{lyric_finder, update as app_update, Listing};
    use super::*;
    use crate::library::lyric_index::Command;
    use crate::library::{test_track, LibraryEvent, Moment};
    use crate::platform::room::{test_invite, Entered, Event, Heard, Programme, Song};

    thread_local! {
        /// What the clock of a test's model says: milliseconds since 1970.
        static NOW_MS: Cell<i64> = const { Cell::new(0) };
    }

    const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

    /// A library of five songs of three minutes, with the lookup on or
    /// off.
    fn app(enabled: bool) -> Model {
        let song = |id: i64| {
            let path = PathBuf::from(format!("/music/{id}.flac"));
            let mut track = test_track(id, path, Some("album"));
            track.artist = Some("Someone".to_owned());
            track.duration_ms = Some(180_000);
            track
        };
        let mut app = Model::default();
        let loaded = LibraryEvent::Loaded((1..=5).map(song).collect());
        let _ = app_update(&mut app, AppMessage::LibraryEvent(loaded));
        app.lyrics_lookup.enabled = enabled;
        app.clock = || Moment {
            utc_ms: NOW_MS.get(),
            offset_min: 0,
        };
        NOW_MS.set(1_797_800_400_000);
        app
    }

    fn send(app: &mut Model, message: Message) -> Vec<Effect> {
        app_update(app, AppMessage::LyricsLookup(message))
    }

    fn answer(app: &mut Model, found: Found) -> Vec<Effect> {
        send(app, Message::Answered(Answer::Found(found)))
    }

    /// Plays track `id`, whose file turns out to have no lyrics and of
    /// which the library has kept `lookup`: what is asked for then.
    fn play(app: &mut Model, id: i64, lookup: Option<Lookup>) -> Vec<Effect> {
        let mut effects = app_update(app, AppMessage::TrackPressed(Listing::Library, id));
        let request = effects.iter().find_map(|effect| match effect {
            Effect::LoadLyrics(Request { request_id, .. }) => Some(*request_id),
            _ => None,
        });
        effects.extend(app_update(
            app,
            AppMessage::LyricsLoaded {
                request_id: request.expect("the file's lyrics are read"),
                result: Ok(None),
            },
        ));
        effects.extend(tell(app, id, lookup));
        effects
    }

    fn tell(app: &mut Model, track: i64, lookup: Option<Lookup>) -> Vec<Effect> {
        let event = LibraryEvent::LyricsLookup { track, lookup };
        app_update(app, AppMessage::LibraryEvent(event))
    }

    fn question(app: &Model, id: i64) -> Question {
        Question::of(&app.tracks[app.track_positions[&id]]).unwrap()
    }

    fn lookup(app: &Model, id: i64, found: Found) -> Lookup {
        Lookup::new(question(app, id), found, NOW_MS.get())
    }

    fn words() -> Found {
        Found::Words("[00:01.00]Hello\n".to_owned())
    }

    /// The questions `effects` ask LRCLIB.
    fn asked(effects: &[Effect]) -> Vec<&Question> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::LyricsLookup(Work::Ask(question)) => Some(question),
                _ => None,
            })
            .collect()
    }

    /// What `effects` have the library keep.
    fn kept(effects: &[Effect]) -> Vec<(i64, &Lookup)> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Library(LibraryCommand::KeepLyricsLookup { track, lookup }) => {
                    Some((*track, lookup))
                }
                _ => None,
            })
            .collect()
    }

    fn rests(effects: &[Effect]) -> Vec<Duration> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::LyricsLookup(Work::Rest(after)) => Some(*after),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn nothing_is_asked_until_the_user_turns_it_on_and_then_the_song_that_plays_is() {
        let mut app = app(false);
        assert!(!State::default().enabled());
        for id in [1, 2, 3, 1] {
            assert!(asked(&play(&mut app, id, None)).is_empty());
        }
        assert_eq!(current_lyrics(&app), Shown::Missing);

        let effects = send(&mut app, Message::Chosen(true));
        assert!(effects.contains(&Effect::LyricsLookup(Work::Save(true))));
        assert_eq!(asked(&effects), [&question(&app, 1)]);
        assert_eq!(current_lyrics(&app), Shown::LookingUp);

        // Off again before the answer: it is not taken, and none follows.
        let effects = send(&mut app, Message::Chosen(false));
        assert!(effects.contains(&Effect::LyricsLookup(Work::Save(false))));
        assert_eq!(current_lyrics(&app), Shown::Missing);
        assert!(kept(&answer(&mut app, words())).is_empty());
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());
        assert_eq!(current_lyrics(&app), Shown::Missing);
        assert!(asked(&play(&mut app, 2, None)).is_empty());
    }

    #[test]
    fn words_that_are_found_show_at_once_and_go_to_the_library() {
        let mut app = app(true);
        let effects = play(&mut app, 1, None);
        assert_eq!(asked(&effects), [&question(&app, 1)]);
        let effects = answer(&mut app, words());
        assert_eq!(kept(&effects), [(1, &lookup(&app, 1, words()))]);
        assert_eq!(rests(&effects), [PAUSE]);
        assert!(matches!(current_lyrics(&app), Shown::Ready(lyrics) if lyrics.synced));
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());
    }

    #[test]
    fn a_song_with_lyrics_and_one_that_does_not_play_are_not_asked_about() {
        let mut app = app(true);
        // Its file has some.
        let effects = app_update(&mut app, AppMessage::TrackPressed(Listing::Library, 1));
        let request_id = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::LoadLyrics(request) => Some(request.request_id),
                _ => None,
            })
            .unwrap();
        let result = Ok(parse_lyrics("Its own"));
        let loaded = AppMessage::LyricsLoaded { request_id, result };
        let effects = app_update(&mut app, loaded);
        assert!(asked(&effects).is_empty() && effects.is_empty(), "{effects:?}");

        // Paused before it is known to have none, and played on.
        let _ = app_update(&mut app, AppMessage::TrackPressed(Listing::Library, 2));
        let _ = app_update(&mut app, AppMessage::PlayPausePressed);
        let request_id = request_id + 1;
        let result = Ok(None);
        let _ = app_update(&mut app, AppMessage::LyricsLoaded { request_id, result });
        assert!(asked(&tell(&mut app, 2, None)).is_empty());
        let effects = app_update(&mut app, AppMessage::PlayPausePressed);
        assert_eq!(asked(&effects), [&question(&app, 2)]);
    }

    #[test]
    fn words_the_library_kept_show_without_asking_even_when_it_is_off() {
        for enabled in [true, false] {
            let mut app = app(enabled);
            let kept = lookup(&app, 1, words());
            NOW_MS.set(NOW_MS.get() + 9 * WEEK_MS);
            assert!(asked(&play(&mut app, 1, Some(kept))).is_empty());
            assert!(matches!(current_lyrics(&app), Shown::Ready(_)));
        }
    }

    #[test]
    fn a_song_there_was_nothing_for_is_asked_about_again_after_a_week_or_with_other_tags() {
        for found in [Found::Nothing, Found::Instrumental] {
            let mut app = app(true);
            let _ = play(&mut app, 1, None);
            let effects = answer(&mut app, found.clone());
            let nothing = lookup(&app, 1, found.clone());
            assert_eq!(kept(&effects), [(1, &nothing)]);
            let shown = match found {
                Found::Instrumental => Shown::Instrumental,
                _ => Shown::Missing,
            };
            assert_eq!(current_lyrics(&app), shown);
            assert!(asked(&send(&mut app, Message::Rested)).is_empty());

            // Played again, the library tells what it kept.
            let other = lookup(&app, 2, Found::Nothing);
            let _ = play(&mut app, 2, Some(other));
            assert!(asked(&play(&mut app, 1, Some(nothing.clone()))).is_empty());
            NOW_MS.set(NOW_MS.get() + WEEK_MS);
            let other = lookup(&app, 2, Found::Nothing);
            let _ = play(&mut app, 2, Some(other));
            assert_eq!(asked(&play(&mut app, 1, Some(nothing))).len(), 1);

            // Its title is put right while the question is out: the
            // answer is another song's.
            assert!(looked_for(&retitle(&mut app, 1, "Right"), 1));
            assert!(kept(&answer(&mut app, words())).is_empty());
            assert_eq!(current_lyrics(&app), Shown::Missing);
            assert!(asked(&send(&mut app, Message::Rested)).is_empty());
            let old = nothing_before(&app);
            let effects = tell(&mut app, 1, Some(old));
            assert_eq!(asked(&effects), [&question(&app, 1)]);
        }
    }

    /// That nothing was found for track 1 just now, under its first title.
    fn nothing_before(app: &Model) -> Lookup {
        let mut track = app.tracks[app.track_positions[&1]].clone();
        track.title = "Track 001".to_owned();
        Lookup::new(Question::of(&track).unwrap(), Found::Nothing, NOW_MS.get())
    }

    /// Whether `effects` ask the library what it kept for track `id`.
    fn looked_for(effects: &[Effect], id: i64) -> bool {
        effects.contains(&Effect::Library(LibraryCommand::FindLyricsLookup(id)))
    }

    #[test]
    fn what_was_found_for_other_tags_is_not_the_songs_unless_it_is_beside_it() {
        for found in [words(), Found::Instrumental] {
            // Found under a wrong title in an earlier run.
            let mut app = app(true);
            let wrong = lookup(&app, 1, found.clone());
            let _ = retitle(&mut app, 1, "Right");
            let effects = play(&mut app, 1, Some(wrong));
            assert_eq!(asked(&effects), [&question(&app, 1)]);
            let _ = answer(&mut app, found.clone());
            let _ = send(&mut app, Message::Rested);
            assert_ne!(current_lyrics(&app), Shown::Missing);

            // The title is put right as it plays, and the library has only
            // what was found for the other.
            let wrong = lookup(&app, 1, found);
            assert!(looked_for(&retitle(&mut app, 1, "Right at last"), 1));
            assert_eq!(current_lyrics(&app), Shown::Missing);
            let effects = tell(&mut app, 1, Some(wrong));
            assert_eq!(asked(&effects), [&question(&app, 1)]);
        }

        // An `.lrc` is the song's whatever its tags.
        let mut app = app(true);
        let beside = Lookup::beside("Its own".to_owned());
        assert!(asked(&play(&mut app, 1, Some(beside.clone()))).is_empty());
        assert!(matches!(current_lyrics(&app), Shown::Ready(_)));
        let _ = retitle(&mut app, 1, "Right");
        assert!(asked(&tell(&mut app, 1, Some(beside))).is_empty());
        assert!(matches!(current_lyrics(&app), Shown::Ready(_)));
    }

    #[test]
    fn the_question_is_made_anew_only_when_the_library_told_something() {
        let mut app = app(true);
        let nothing = lookup(&app, 1, Found::Nothing);
        let _ = play(&mut app, 1, Some(nothing));
        // Behind the library's back, so that only making it again shows it.
        let position = app.track_positions[&1];
        app.tracks[position].title = "Unseen".to_owned();
        for _ in 0..3 {
            let effects = app_update(&mut app, AppMessage::VolumeChanged(50));
            assert!(!looked_for(&effects, 1) && asked(&effects).is_empty());
        }
        let event = AppMessage::LibraryEvent(LibraryEvent::Complete);
        assert!(looked_for(&app_update(&mut app, event), 1));
    }

    #[test]
    fn an_answer_is_not_undone_by_what_the_library_kept_before_it() {
        let mut app = app(true);
        let _ = play(&mut app, 1, None);
        // Left and come back to: the library is asked again, and the answer
        // is there before it tells.
        let _ = play(&mut app, 2, None);
        let effects = app_update(&mut app, AppMessage::TrackPressed(Listing::Library, 1));
        let request_id = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::LoadLyrics(request) => Some(request.request_id),
                _ => None,
            })
            .unwrap();
        let result = Ok(None);
        let _ = app_update(&mut app, AppMessage::LyricsLoaded { request_id, result });
        let _ = answer(&mut app, Found::Nothing);
        let _ = tell(&mut app, 1, None);
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());
    }

    /// The tags of track `id` are read again, with another title.
    fn retitle(app: &mut Model, id: i64, title: &str) -> Vec<Effect> {
        let mut track = app.tracks[app.track_positions[&id]].clone();
        track.title = title.to_owned();
        let event = LibraryEvent::MetadataBatch(vec![track]);
        app_update(app, AppMessage::LibraryEvent(event))
    }

    #[test]
    fn a_song_left_before_its_answer_keeps_it_and_the_next_one_waits_its_turn() {
        let mut app = app(true);
        assert_eq!(asked(&play(&mut app, 1, None)).len(), 1);
        // Two more start: the question that is out is the only one.
        assert!(asked(&play(&mut app, 2, None)).is_empty());
        assert!(asked(&play(&mut app, 3, None)).is_empty());
        assert_eq!(current_lyrics(&app), Shown::Missing);

        let effects = answer(&mut app, words());
        assert_eq!(kept(&effects), [(1, &lookup(&app, 1, words()))]);
        assert!(asked(&effects).is_empty());
        assert_eq!(current_lyrics(&app), Shown::Missing, "they are the first song's");

        // The one that plays now is asked about; the one between never is.
        let effects = send(&mut app, Message::Rested);
        assert_eq!(asked(&effects), [&question(&app, 3)]);
    }

    #[test]
    fn a_limit_is_waited_out_whatever_plays_meanwhile() {
        let mut app = app(true);
        let _ = play(&mut app, 1, None);
        let wait = Duration::from_secs(90);
        let effects = send(&mut app, Message::Answered(Answer::Later(wait)));
        assert_eq!(rests(&effects), [wait]);
        assert!(kept(&effects).is_empty() && asked(&effects).is_empty());
        assert!(asked(&play(&mut app, 2, None)).is_empty());
        let _ = send(&mut app, Message::Chosen(false));
        assert!(asked(&send(&mut app, Message::Chosen(true))).is_empty());
        let effects = send(&mut app, Message::Rested);
        assert_eq!(asked(&effects), [&question(&app, 2)]);

        let late = spread(wait);
        assert!(late >= wait && late <= wait.mul_f64(1.3));
    }

    #[test]
    fn offline_nothing_is_kept_of_the_song_and_it_is_asked_about_a_while_later() {
        let mut app = app(true);
        let _ = play(&mut app, 1, None);
        let failed = Answer::Failed("no route to host".to_owned());
        let effects = send(&mut app, Message::Answered(failed));
        assert_eq!(rests(&effects), [FAILURE_REST]);
        assert!(kept(&effects).is_empty());
        assert_eq!(current_lyrics(&app), Shown::Missing);
        let effects = send(&mut app, Message::Rested);
        assert_eq!(asked(&effects), [&question(&app, 1)]);
    }

    /// The Lyric Finder is open, and has these songs asked about.
    fn visit(app: &mut Model, songs: &[i64]) -> Vec<Effect> {
        let _ = app_update(app, AppMessage::Tabs(TabMessage::Open(Kind::LyricFinder)));
        app.lyrics_lookup.ask_about(songs.to_vec());
        app_update(app, AppMessage::VolumeChanged(50))
    }

    fn fail(app: &mut Model) -> Vec<Effect> {
        send(app, Message::Answered(Answer::Failed("no route to host".to_owned())))
    }

    /// How many were asked about, of how many.
    fn going(app: &Model) -> Option<(usize, usize)> {
        app.lyrics_lookup.going().map(|going| (going.asked, going.of))
    }

    /// The tracks whose words `effects` give the finder.
    fn searchable(effects: &[Effect]) -> Vec<i64> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::LyricFinder(lyric_finder::Work::Tell(Command::Found { track, words })) => {
                    assert_eq!(Found::Words(words.clone()), self::words());
                    Some(*track)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_finders_songs_are_asked_about_in_order_though_nothing_plays() {
        let mut app = app(true);
        assert_eq!(asked(&visit(&mut app, &[4, 2, 5])), [&question(&app, 4)]);
        assert_eq!(going(&app), Some((0, 3)));

        let effects = answer(&mut app, words());
        assert_eq!(kept(&effects), [(4, &lookup(&app, 4, words()))]);
        assert_eq!(searchable(&effects), [4]);
        assert_eq!(rests(&effects), [PAUSE]);
        assert!(asked(&effects).is_empty());
        let after_one = Going { asked: 1, of: 3, rests: None };
        assert_eq!(app.lyrics_lookup.going(), Some(after_one));

        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 2)]);
        let effects = answer(&mut app, Found::Nothing);
        assert_eq!(kept(&effects), [(2, &lookup(&app, 2, Found::Nothing))]);
        assert!(searchable(&effects).is_empty());
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 5)]);
        assert_eq!(going(&app), Some((2, 3)));
        let _ = answer(&mut app, words());
        assert_eq!(going(&app), None);
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());
    }

    #[test]
    fn the_finders_songs_are_asked_about_in_a_room_and_while_a_song_is_paused() {
        let mut paused = app(true);
        let _ = app_update(&mut paused, AppMessage::TrackPressed(Listing::Library, 1));
        let _ = app_update(&mut paused, AppMessage::PlayPausePressed);
        assert_eq!(asked(&visit(&mut paused, &[2])), [&question(&paused, 2)]);

        let mut guest = app(true);
        let join = room::Message::JoinPressed(test_invite().to_string());
        let _ = app_update(&mut guest, AppMessage::Room(join));
        let song = Song {
            title: "One".to_owned(),
            artist: "Someone".to_owned(),
            album: String::new(),
            year: None,
        };
        let programme = Programme { playing: Some(song), ..Programme::default() };
        let entered = Entered { sound: false, ..Entered::test("Studio") };
        for heard in [Heard::Joined(Ok(entered)), Heard::Told(programme)] {
            let linked = room::Message::Linked(Event { session: 1, heard });
            let _ = app_update(&mut guest, AppMessage::Room(linked));
        }
        assert!(room::showing(&guest).is_some());
        assert_eq!(asked(&visit(&mut guest, &[2])), [&question(&guest, 2)]);
    }

    #[test]
    fn the_song_that_plays_goes_before_the_finders_and_is_not_asked_about_twice() {
        let mut app = app(true);
        let _ = visit(&mut app, &[2, 3, 4]);
        assert!(asked(&play(&mut app, 4, None)).is_empty(), "one is out");
        let _ = answer(&mut app, Found::Nothing);
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 4)]);
        let _ = answer(&mut app, Found::Nothing);
        assert_eq!(going(&app), Some((2, 3)));
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 3)]);

        // One that is asked about as the finder's shows that as it plays.
        assert!(asked(&play(&mut app, 3, None)).is_empty());
        assert_eq!(current_lyrics(&app), Shown::LookingUp);
        let _ = answer(&mut app, words());
        assert!(matches!(current_lyrics(&app), Shown::Ready(_)));
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());
        assert_eq!(going(&app), None);
    }

    #[test]
    fn a_break_is_said_and_waited_out_and_the_same_song_asked_about_again() {
        let mut app = app(true);
        let _ = visit(&mut app, &[2, 3]);
        let wait = Duration::from_secs(90);
        let effects = send(&mut app, Message::Answered(Answer::Later(wait)));
        assert_eq!(rests(&effects), [wait]);
        let rested = Going { asked: 0, of: 2, rests: Some(Rests::Asked) };
        assert_eq!(app.lyrics_lookup.going(), Some(rested));
        assert!(asked(&visit(&mut app, &[2, 3])).is_empty());
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 2)]);
        assert_eq!(app.lyrics_lookup.going(), Some(Going { rests: None, ..rested }));
    }

    #[test]
    fn a_song_without_an_answer_is_asked_about_again_behind_the_others() {
        let mut app = app(true);
        let _ = visit(&mut app, &[2, 3]);
        assert_eq!(rests(&fail(&mut app)), [FAILURE_REST]);
        let rested = Going { asked: 0, of: 2, rests: Some(Rests::Unreached) };
        assert_eq!(app.lyrics_lookup.going(), Some(rested));
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 3)]);
        let _ = answer(&mut app, Found::Nothing);
        for _ in 0..2 {
            assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 2)]);
            let _ = fail(&mut app);
            assert_eq!(going(&app), Some((1, 2)));
        }
    }

    #[test]
    fn a_song_that_plays_without_an_answer_does_not_hold_up_the_finders() {
        let mut app = app(true);
        assert_eq!(asked(&play(&mut app, 4, None)), [&question(&app, 4)]);
        assert!(asked(&visit(&mut app, &[2, 3])).is_empty());
        let _ = fail(&mut app);
        for id in [2, 3] {
            assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, id)]);
            let _ = answer(&mut app, Found::Nothing);
        }
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 4)]);
    }

    #[test]
    fn turned_off_half_way_nothing_more_is_asked_and_turned_on_it_goes_on() {
        let mut app = app(true);
        let _ = visit(&mut app, &[2, 3, 4]);
        let _ = answer(&mut app, Found::Nothing);
        let _ = send(&mut app, Message::Rested);
        let _ = send(&mut app, Message::Chosen(false));
        assert_eq!(going(&app), None);
        let effects = answer(&mut app, words());
        assert!(kept(&effects).is_empty() && searchable(&effects).is_empty());
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());

        let effects = send(&mut app, Message::Chosen(true));
        assert_eq!(asked(&effects), [&question(&app, 3)]);
        assert_eq!(going(&app), Some((1, 3)));
    }

    #[test]
    fn a_list_told_again_keeps_the_count_and_names_no_song_anew_but_one_with_other_tags() {
        let mut app = app(true);
        let _ = visit(&mut app, &[1, 2, 3]);
        for _ in 0..2 {
            let _ = answer(&mut app, Found::Nothing);
            let _ = send(&mut app, Message::Rested);
        }
        // Made before the library kept the answers, and as 3 is asked about.
        assert!(asked(&visit(&mut app, &[1, 2, 3, 4])).is_empty());
        assert_eq!(going(&app), Some((2, 4)));
        let _ = answer(&mut app, Found::Nothing);
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 4)]);
        assert_eq!(going(&app), Some((3, 4)));

        let _ = retitle(&mut app, 1, "Right");
        let _ = visit(&mut app, &[1, 2, 4]);
        assert_eq!(going(&app), Some((3, 5)));
        let _ = answer(&mut app, Found::Nothing);
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 1)]);

        // Nothing was left for a while, with the tab open.
        let _ = answer(&mut app, Found::Nothing);
        let _ = visit(&mut app, &[]);
        assert_eq!(going(&app), None);
        let _ = visit(&mut app, &[5]);
        assert_eq!(going(&app), Some((5, 6)));
    }

    #[test]
    fn the_finder_closed_the_answer_that_is_out_is_kept_and_nothing_more_is_asked() {
        let mut app = app(true);
        let _ = visit(&mut app, &[2, 3]);
        let _ = answer(&mut app, Found::Nothing);
        let _ = send(&mut app, Message::Rested);
        let _ = app_update(&mut app, AppMessage::Tabs(TabMessage::Close(Kind::LyricFinder)));
        app.lyrics_lookup.closed();
        assert_eq!(going(&app), None);
        let effects = answer(&mut app, words());
        assert_eq!(kept(&effects), [(3, &lookup(&app, 3, words()))]);
        assert!(searchable(&effects).is_empty(), "there is nothing to search");
        assert!(asked(&send(&mut app, Message::Rested)).is_empty());

        // The next visit counts from its own start.
        assert_eq!(asked(&visit(&mut app, &[4])), [&question(&app, 4)]);
        assert_eq!(going(&app), Some((0, 1)));
    }

    #[test]
    fn what_the_finders_songs_are_asked_by_is_what_their_tags_say_at_their_turn() {
        let mut app = app(true);
        let _ = visit(&mut app, &[2, 9, 3, 4]);
        // Put right while it is asked about: the answer is another song's.
        let _ = retitle(&mut app, 2, "Right");
        let effects = answer(&mut app, words());
        assert!(kept(&effects).is_empty() && searchable(&effects).is_empty());
        assert_eq!(going(&app), Some((0, 4)));
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 2)]);

        // 9 is no song of the library, and 3 has no title left to ask by.
        let _ = retitle(&mut app, 3, "");
        let _ = retitle(&mut app, 4, "Right too");
        let _ = answer(&mut app, words());
        assert_eq!(asked(&send(&mut app, Message::Rested)), [&question(&app, 4)]);
        assert_eq!(going(&app), Some((1, 2)));
    }

    #[test]
    fn the_choice_round_trips_and_only_a_file_that_says_so_turns_it_on() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/lyrics-lookup.txt");
        assert!(!load_from(&path));
        for enabled in [true, false] {
            save_to(&path, enabled).unwrap();
            assert_eq!(load_from(&path), enabled);
        }
        for other in ["online=on", "618player-lyrics-lookup-v9\nonline=on\n", HEADER] {
            fs::write(&path, other).unwrap();
            assert!(!load_from(&path), "{other:?}");
        }
    }
}
