//! Looking a song or an album up on MusicBrainz: what is asked, in which
//! order and until when, which of its releases the songs are compared
//! with, and what the user takes of what would change. Which release fits
//! and what differs is the library's to tell
//! ([`crate::library::musicbrainz`]); the asking is [`client`]'s.
//!
//! Choosing it from a menu is what asks: nothing is looked up by itself,
//! and closing it asks nothing more. The ids in the files are asked about
//! first, then a search for what the tags say, then a looser one, and no
//! further than it takes to be sure. A release that is surely or probably
//! the one is compared at once; of any other the user has to say that it
//! is. Nothing that is found is kept once it is closed, and nothing is
//! written here: [`Look::accepted`] is what is to be.

mod client;

use std::collections::VecDeque;
use std::path::PathBuf;

use nsh_core::prelude::*;

use super::store::Store;
use super::{Effect, Message as AppMessage, Model, tag_editor};
use crate::library::musicbrainz::changes::{
    Accepted, Comparison, Field, Filed, Known, Line as Changed,
};
use crate::library::musicbrainz::cover::Found;
use crate::library::musicbrainz::matching::{Match, Song, Subject, Sureness, earlier, weigh};
use crate::library::musicbrainz::{self, Question, Release};
use crate::library::tag_writer::{self, Inspected};
use crate::library::{Track, VARIOUS_ARTISTS};

/// How many releases one search has read whole, at most: each takes a
/// second.
const MOST_READ: u8 = 3;
/// The releases that are offered, the best of those found.
const MOST_OFFERED: usize = 30;

#[derive(Debug, Clone)]
pub(crate) enum Message {
    /// This track is to be looked up.
    TrackPressed(i64),
    /// The album of this identity is.
    AlbumPressed(SharedString),
    /// The files' own tags were read, in the order they were asked.
    Read {
        look: u64,
        files: Vec<Result<Inspected, String>>,
    },
    /// MusicBrainz was too busy for this question, and is asked again.
    Busy(u64),
    /// It answered this question, or did not: why.
    Answered {
        question: u64,
        answer: Result<Vec<Release>, String>,
    },
    /// The cover that was asked for came, or there is none.
    CoverCame {
        question: u64,
        cover: Result<Option<Found>, String>,
    },
    /// The songs are to be compared with the release of this id.
    ReleasePressed(String),
    /// The other releases are to be listed, or not.
    OthersShown(bool),
    /// More of them are to be looked for.
    MorePressed,
    /// The question that failed is to be asked again.
    RetryPressed,
    /// The cover that did not come is.
    CoverRetryPressed,
    /// The change of a line is to be taken, or left out.
    ChangePressed(Changed),
    /// A change all songs share is to be shown under each.
    SplitPressed(Field),
    Closed,
}

/// What an update asks of the world outside the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Work {
    /// Reads the files' own tags; answered with [`Message::Read`].
    Read { look: u64, paths: Vec<PathBuf> },
    /// Asks MusicBrainz; answered with [`Message::Answered`].
    Ask { number: u64, question: Question },
    /// Asks for the front cover of `release`, and compares it with those of
    /// the files; answered with [`Message::CoverCame`].
    Cover {
        number: u64,
        release: String,
        paths: Vec<PathBuf>,
    },
}

/// A release that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) release: Release,
    pub(crate) matched: Match,
}

/// What a line under the title says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) said: String,
    /// It needs a look.
    pub(crate) warning: bool,
    /// A question failed, which can be asked again.
    pub(crate) failed: bool,
}

/// How far the cover is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CoverStep {
    Idle,
    /// It is asked for with the question of this number.
    Asked(u64),
    Failed(String),
}

/// What a line of the panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Line {
    /// The title over the releases.
    Releases,
    /// A release, by its place among the candidates.
    Release(usize),
    /// The title over the changes.
    Changes,
    Changed(Changed),
}

/// A lookup that is open.
#[derive(Debug, Clone)]
pub(crate) struct Look {
    number: u64,
    heading: String,
    subject: Subject,
    known: Vec<Known>,
    paths: Vec<PathBuf>,
    /// The library has no other song of their album.
    whole_album: bool,
    /// What the files say, once they are read.
    files: Option<Vec<Result<Inspected, String>>>,
    /// The questions that are left to ask while nothing fits.
    plan: VecDeque<Question>,
    /// How many more releases are read whole before the next of the plan.
    reads: u8,
    /// The question that is out, and its number.
    asked: Option<(u64, Question)>,
    busy: bool,
    /// The question there was no answer to, and why.
    failed: Option<(Question, String)>,
    /// It looks no further by itself: something fits, there is nothing
    /// left to ask, or the user said which it is.
    settled: bool,
    /// Every release that was found, the best first.
    candidates: Vec<Candidate>,
    /// The id of the one the songs are compared with.
    picked: Option<String>,
    others_shown: bool,
    comparison: Option<Comparison>,
    cover: CoverStep,
    lines: Vec<Line>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    look: Option<Look>,
    /// Numbers the lookups and their questions, so that an answer nobody
    /// waits for is known.
    numbers: u64,
}

impl State {
    pub(crate) fn look(&self) -> Option<&Look> {
        self.look.as_ref()
    }

    /// Whether the answer to the question of this number is waited for.
    fn waits_for(&self, number: u64) -> bool {
        let asked = self.look.as_ref().and_then(|look| look.asked.as_ref());
        asked.is_some_and(|(asked, _)| *asked == number)
    }

    /// Whether the cover that was asked for with this number is.
    fn waits_for_cover(&self, number: u64) -> bool {
        let look = self.look.as_ref();
        look.is_some_and(|look| look.cover == CoverStep::Asked(number))
    }
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    match message {
        Message::TrackPressed(id) => {
            let track = model.playable(id).map(|position| &model.tracks[position]);
            let heading = track.map(|track| track.title.clone());
            return heading.map_or_else(Vec::new, |heading| open(model, heading, vec![id], false));
        }
        Message::AlbumPressed(album) => {
            let tracks = model.album_tracks(&album);
            let first = tracks.first().and_then(|&id| model.playable(id));
            let heading = first.and_then(|position| model.tracks[position].album.clone());
            return open(model, heading.unwrap_or_default(), tracks, true);
        }
        Message::Closed => model.musicbrainz.look = None,
        message => {
            let State { look, numbers } = &mut model.musicbrainz;
            let Some(look) = look else {
                return Vec::new();
            };
            let mut numbered = || {
                *numbers += 1;
                *numbers
            };
            let work = look.take(message, &mut numbered);
            look.relist();
            return work.into_iter().map(Effect::MusicBrainz).collect();
        }
    }
    Vec::new()
}

/// Looks `tracks` up, those of them the library has files of.
fn open(model: &mut Model, heading: String, tracks: Vec<i64>, album: bool) -> Vec<Effect> {
    if !tag_editor::OFFERED || model.musicbrainz.look.is_some() {
        return Vec::new();
    }
    let positions = tracks.iter().filter_map(|&id| model.playable(id));
    let songs: Vec<&Track> = positions.map(|position| &model.tracks[position]).collect();
    let Some(first) = songs.first() else {
        return Vec::new();
    };
    // A song that is gone comes back with its file, and would be of
    // another album then.
    let identity = first.album_identity();
    let of_it = model.tracks.iter().filter(|track| track.album_identity() == identity);
    let whole_album = !identity.is_empty() && of_it.count() == songs.len();
    let subject = subject(&songs, album);
    let plan = plan(&subject);
    let known = songs.iter().map(|track| Known {
        track: track.id,
        title: track.title.clone(),
        recording: track.recording_id.clone(),
        filed: Filed {
            release: track.release_id.clone(),
            artist: track.album_artist.clone(),
            album: track.album.clone(),
        },
    });
    let known = known.collect();
    let paths: Vec<PathBuf> = songs.iter().map(|track| track.path.clone()).collect();

    let numbers = &mut model.musicbrainz.numbers;
    let mut numbered = || {
        *numbers += 1;
        *numbers
    };
    let mut look = Look {
        number: numbered(),
        heading,
        subject,
        known,
        paths: paths.clone(),
        whole_album,
        files: None,
        plan,
        reads: MOST_READ,
        asked: None,
        busy: false,
        failed: None,
        settled: false,
        candidates: Vec::new(),
        picked: None,
        others_shown: false,
        comparison: None,
        cover: CoverStep::Idle,
        lines: Vec::new(),
    };
    let read = Work::Read {
        look: look.number,
        paths,
    };
    let ask = look.advance(&mut numbered);
    look.relist();
    model.musicbrainz.look = Some(look);
    [Some(read), ask].into_iter().flatten().map(Effect::MusicBrainz).collect()
}

/// The songs as they are looked up. An album is by its album artist, else
/// by the artist all its songs share, or the first of them where some have
/// a guest.
fn subject(songs: &[&Track], album: bool) -> Subject {
    let shared = |of: fn(&Track) -> Option<&str>| {
        let first = of(songs[0]);
        first.filter(|_| songs.iter().all(|song| of(song) == first))
    };
    let several = |artist: &&str| !artist.eq_ignore_ascii_case(VARIOUS_ARTISTS);
    let album_artist = shared(|track| track.album_artist.as_deref());
    let artist = shared(|track| track.artist.as_deref());
    let compilation = songs.iter().any(|song| song.compilation)
        || album_artist.is_some_and(|artist| !several(&artist));
    let artist = if album { album_artist.or(artist) } else { artist.or(album_artist) };
    let artist = artist.filter(several).map(str::to_owned);
    // An artist nobody shares, unless the album is of several.
    let first = || {
        let artists = songs.iter().map(|song| song.artist.as_deref());
        musicbrainz::first_artist(artists.collect::<Option<Vec<_>>>()?)
    };
    let artist = artist.or_else(|| if album_artist.is_none() { first() } else { None });
    Subject {
        album,
        // The songs of an album may spell it in more than one case.
        title: songs[0].album.clone(),
        artist,
        year: songs[0].year.filter(|_| songs.iter().all(|song| song.year == songs[0].year)),
        // Some of an album may have been tagged with it, and some not yet.
        release: songs.iter().find_map(|song| musicbrainz::id(song.release_id.as_deref()?)),
        compilation,
        songs: songs
            .iter()
            .map(|track| Song {
                title: track.title.clone(),
                disc: track.disc_number,
                number: track.track_number,
                duration_ms: track.duration_ms.filter(|&length| length > 0),
                recording: track.recording_id.clone(),
            })
            .collect(),
    }
}

/// What is asked about `subject`, one after the other while nothing fits.
fn plan(subject: &Subject) -> VecDeque<Question> {
    let artist = subject.artist.as_deref();
    let album = subject.title.as_deref();
    let recording = subject.songs.iter().find_map(|song| song.recording.clone());
    let release = subject.release.clone().map(Question::Release);
    let by_name = |loosely| {
        if subject.album {
            musicbrainz::search_releases(album?, artist, subject.songs.len(), loosely)
        } else {
            musicbrainz::search_recordings(&subject.songs[0].title, artist, album, loosely)
        }
    };
    let by_recording = recording.map(|id| {
        if subject.album {
            Question::WithRecording(id)
        } else {
            musicbrainz::search_recording(&id)
        }
    });
    let mut plan: VecDeque<Question> = VecDeque::new();
    for question in [release, by_recording, by_name(false), by_name(true)].into_iter().flatten() {
        if !plan.contains(&question) {
            plan.push_back(question);
        }
    }
    plan
}

impl Look {
    /// Takes `message`; `numbered` gives the next question its number.
    fn take(&mut self, message: Message, numbered: &mut impl FnMut() -> u64) -> Option<Work> {
        match message {
            Message::Read { look, files } => {
                if look == self.number && files.len() == self.paths.len() {
                    self.files = Some(files);
                    return self.compare(numbered);
                }
            }
            Message::Busy(number) => {
                self.busy = self.asked.as_ref().is_some_and(|(asked, _)| *asked == number);
            }
            Message::Answered { question, answer } => {
                let (_, asked) = self.asked.take_if(|(number, _)| *number == question)?;
                self.busy = false;
                match answer {
                    Ok(releases) => return self.found(&asked, releases, numbered),
                    Err(why) => return self.unanswered(asked, why, numbered),
                }
            }
            Message::CoverCame { question, cover } => {
                if self.cover != CoverStep::Asked(question) {
                    return None;
                }
                self.cover = CoverStep::Idle;
                match cover {
                    Ok(Some(cover)) => {
                        if let Some(comparison) = &mut self.comparison {
                            comparison.set_cover(cover);
                        }
                    }
                    Ok(None) => {}
                    Err(why) => self.cover = CoverStep::Failed(why),
                }
            }
            Message::ReleasePressed(id) => return self.pick(id, numbered),
            Message::OthersShown(shown) => self.others_shown = shown,
            Message::MorePressed => {
                if self.offers_more() {
                    self.others_shown = true;
                    let next = self.plan.pop_front()?;
                    return Some(self.ask(next, numbered));
                }
            }
            Message::RetryPressed => {
                let (question, _) = self.failed.take()?;
                return Some(self.ask(question, numbered));
            }
            Message::CoverRetryPressed => {
                if matches!(self.cover, CoverStep::Failed(_)) {
                    return self.ask_cover(numbered);
                }
            }
            Message::ChangePressed(line) => {
                let comparison = self.comparison.as_mut()?;
                match line {
                    Changed::Release => comparison.toggle_release(),
                    Changed::Shared(field) => comparison.toggle_shared(field),
                    Changed::Song(song) => comparison.toggle_song(song),
                    Changed::Change(song, field) => comparison.toggle(song, field),
                }
            }
            Message::SplitPressed(field) => self.comparison.as_mut()?.split(field),
            Message::TrackPressed(_) | Message::AlbumPressed(_) | Message::Closed => {}
        }
        None
    }

    fn ask(&mut self, question: Question, numbered: &mut impl FnMut() -> u64) -> Work {
        let number = numbered();
        self.failed = None;
        self.busy = false;
        self.asked = Some((number, question.clone()));
        Work::Ask { number, question }
    }

    /// `asked` got no answer. What was found by then is not lost: it is
    /// compared when it fits well enough without, and listed otherwise.
    fn unanswered(
        &mut self,
        asked: Question,
        why: String,
        numbered: &mut impl FnMut() -> u64,
    ) -> Option<Work> {
        let fits = self.best().filter(|best| best.matched.sureness >= Sureness::Likely);
        if let Some(best) = fits.filter(|_| !self.settled) {
            self.picked = Some(best.release.id.clone());
            self.settled = true;
            return self.compare(numbered);
        }
        self.failed = Some((asked, why));
        None
    }

    /// `asked` was answered with `releases`.
    fn found(
        &mut self,
        asked: &Question,
        releases: Vec<Release>,
        numbered: &mut impl FnMut() -> u64,
    ) -> Option<Work> {
        if let Question::Release(id) = asked {
            // The files may say the id of one that was merged into another.
            if self.subject.release.as_ref() == Some(id)
                && let Some(release) = releases.first()
            {
                self.subject.release = Some(release.id.clone());
            }
            // It is gone from there, or goes by another id by now.
            let place = self.candidates.iter().position(|known| known.release.id == *id);
            let known = place.map(|place| self.candidates.remove(place));
            if self.picked.as_ref() == Some(id) {
                self.picked = releases.first().map(|release| release.id.clone());
                if self.picked.is_none() {
                    let name = known.map_or_else(String::new, |known| known.release.title);
                    let why = format!("it has \u{201c}{name}\u{201d} no longer");
                    self.failed = Some((asked.clone(), why));
                }
            }
        }
        for release in releases {
            let matched = weigh(&self.subject, &release);
            // None of the songs is on it, or not the one.
            let has_tracks = release.tracks().next().is_some();
            if has_tracks && matched.matched() == 0 && self.picked.as_ref() != Some(&release.id) {
                continue;
            }
            let candidate = Candidate { release, matched };
            let id = &candidate.release.id;
            let known = self.candidates.iter_mut().find(|known| known.release.id == *id);
            match known {
                Some(known) if known.release.whole && !candidate.release.whole => {}
                Some(known) => *known = candidate,
                None => self.candidates.push(candidate),
            }
        }
        // Those whose songs are known before those of which only the name
        // is, each kind the best first.
        self.candidates.sort_by(|left, right| {
            let rank = |of: &Candidate| (of.release.tracks().next().is_none(), -of.matched.score);
            rank(left)
                .cmp(&rank(right))
                .then_with(|| earlier(&left.release, &right.release))
        });
        // The best of them, and the one the user looks at wherever it is.
        let picked = self.picked.as_ref();
        let mut place = 0;
        self.candidates.retain(|found| {
            place += 1;
            place <= MOST_OFFERED || picked == Some(&found.release.id)
        });
        if self.picked.is_some() {
            return self.compare(numbered);
        }
        self.advance(numbered)
    }

    /// The next question, until a release is surely the one or nothing is
    /// left to ask; then the best is compared, when it fits.
    fn advance(&mut self, numbered: &mut impl FnMut() -> u64) -> Option<Work> {
        if self.settled || self.asked.is_some() {
            return None;
        }
        let best = self.best().map_or(Sureness::Unsure, |best| best.matched.sureness);
        if best < Sureness::Sure
            && self.reads > 0
            && let Some(id) = self.worth_reading()
        {
            self.reads -= 1;
            return Some(self.ask(Question::Release(id), numbered));
        }
        if best < Sureness::Likely
            && let Some(question) = self.plan.pop_front()
        {
            self.reads = MOST_READ;
            return Some(self.ask(question, numbered));
        }
        self.settled = true;
        let fits = self.best().filter(|best| best.matched.sureness >= Sureness::Likely)?;
        self.picked = Some(fits.release.id.clone());
        self.compare(numbered)
    }

    /// The best release that was read whole.
    fn best(&self) -> Option<&Candidate> {
        let whole = self.candidates.iter().filter(|found| found.release.whole);
        whole.max_by(|left, right| {
            let of = |found: &Candidate| (found.matched.sureness, found.matched.score);
            of(left).cmp(&of(right)).then_with(|| earlier(&right.release, &left.release))
        })
    }

    /// The best release that was not read yet, when it may be better than
    /// those that were: another edition with as many tracks as one that has
    /// every song by its name has the same songs.
    fn worth_reading(&self) -> Option<String> {
        let read = |release: &Release| {
            self.candidates.iter().any(|known| {
                known.release.whole
                    && known.matched.fits_by_name()
                    && known.release.group == release.group
                    && known.release.track_count == release.track_count
            })
        };
        // Of one whose track of the song is known, so is how well it fits.
        let best = self.best().map(|best| best.matched.score);
        let behind = |found: &Candidate| {
            found.release.tracks().next().is_some() && Some(found.matched.score) <= best
        };
        // Once one probably fits, only what may be the album itself is read.
        let fits = self.best().is_some_and(|best| best.matched.sureness >= Sureness::Likely);
        let other = |found: &Candidate| fits && !found.matched.against.is_empty();
        let unread = self.candidates.iter().filter(|found| !found.release.whole);
        let mut worth = unread
            .filter(|found| !read(&found.release) && !behind(found) && !other(found));
        worth.next().map(|found| found.release.id.clone())
    }

    /// The user says it is this release, whatever speaks against it.
    fn pick(&mut self, id: String, numbered: &mut impl FnMut() -> u64) -> Option<Work> {
        let known = self.candidates.iter().any(|known| known.release.id == id);
        if !known || self.picked.as_ref() == Some(&id) {
            return None;
        }
        self.settled = true;
        self.asked = None;
        self.failed = None;
        self.picked = Some(id);
        self.compare(numbered)
    }

    /// Compares the songs with the release that is picked, once it is read
    /// whole and so are the files; then asks for its cover.
    fn compare(&mut self, numbered: &mut impl FnMut() -> u64) -> Option<Work> {
        let picked = self.picked.as_ref()?;
        let place = self.candidates.iter().position(|known| known.release.id == *picked)?;
        let Candidate { release, matched } = &self.candidates[place];
        let current = self.comparison.as_ref().is_some_and(|known| known.release() == *picked);
        if current {
            return None;
        }
        self.comparison = None;
        self.cover = CoverStep::Idle;
        if !release.whole {
            let question = Question::Release(release.id.clone());
            if self.asked.as_ref().is_some_and(|(_, asked)| *asked == question) {
                return None;
            }
            return Some(self.ask(question, numbered));
        }
        let files = self.files.as_ref()?;
        self.comparison = Some(Comparison::of(
            &self.known,
            files,
            release,
            matched,
            self.whole_album,
        ));
        if release.front == Some(false) {
            return None;
        }
        self.ask_cover(numbered)
    }

    /// Asks for the cover of the release that is compared.
    fn ask_cover(&mut self, numbered: &mut impl FnMut() -> u64) -> Option<Work> {
        let release = self.comparison.as_ref()?.release().to_owned();
        let number = numbered();
        self.cover = CoverStep::Asked(number);
        Some(Work::Cover {
            number,
            release,
            paths: self.paths.clone(),
        })
    }

    /// Makes the lines again, after anything changed.
    fn relist(&mut self) {
        self.lines.clear();
        if !self.candidates.is_empty() {
            self.lines.push(Line::Releases);
            for (place, found) in self.candidates.iter().enumerate() {
                let picked = self.picked.as_ref() == Some(&found.release.id);
                if picked || self.others_listed() {
                    self.lines.push(Line::Release(place));
                }
            }
        }
        if let Some(comparison) = &self.comparison {
            self.lines.push(Line::Changes);
            self.lines.extend(comparison.lines().into_iter().map(Line::Changed));
        }
    }

    // What the view shows.

    /// What it is open on.
    pub(crate) fn title(&self) -> String {
        format!("MusicBrainz \u{2014} {}", self.heading)
    }

    pub(crate) fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub(crate) fn candidate(&self, place: usize) -> Option<&Candidate> {
        self.candidates.get(place)
    }

    pub(crate) fn is_picked(&self, candidate: &Candidate) -> bool {
        self.picked.as_ref() == Some(&candidate.release.id)
    }

    /// How many releases there are beside the one that is picked.
    pub(crate) fn others(&self) -> usize {
        self.candidates.len() - usize::from(self.picked.is_some()).min(self.candidates.len())
    }

    /// Whether all of them are listed: when the user wants that, and while
    /// the user is to say which it is, or nothing more is asked by itself.
    pub(crate) fn others_listed(&self) -> bool {
        self.others_shown || ((self.settled || self.failed.is_some()) && self.picked.is_none())
    }

    /// Whether they can be listed or not: there is one beside them.
    pub(crate) fn foldable(&self) -> bool {
        self.picked.is_some() && self.others() > 0
    }

    /// Whether more releases can be looked for.
    pub(crate) fn offers_more(&self) -> bool {
        self.settled && self.asked.is_none() && !self.plan.is_empty()
    }

    pub(crate) fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }

    pub(crate) fn songs(&self) -> usize {
        self.known.len()
    }

    /// The length of a song, beside that of the track it is.
    pub(crate) fn length(&self, song: usize) -> Option<u64> {
        self.subject.songs.get(song)?.duration_ms
    }

    /// What the user took: what a save is to write.
    pub(crate) fn accepted(&self) -> Vec<Accepted> {
        self.comparison.as_ref().map_or_else(Vec::new, Comparison::accepted)
    }

    /// What came of the cover, when there is none to show for it.
    pub(crate) fn cover_said(&self) -> Option<Status> {
        let (said, failed) = match &self.cover {
            CoverStep::Idle => return None,
            CoverStep::Asked(_) => ("Looking for the cover\u{2026}".to_owned(), false),
            CoverStep::Failed(why) => (format!("The cover did not come: {why}"), true),
        };
        Some(Status {
            said,
            warning: failed,
            failed,
        })
    }

    /// The songs that are called something else than the track they are
    /// given, by name: they may be other songs.
    fn renamed_said(&self, Candidate { release, matched }: &Candidate) -> Option<String> {
        /// How many are named; the rest are counted.
        const MOST_NAMED: usize = 3;

        let tracks: Vec<_> = release.tracks().collect();
        let mut named = matched.renamed.iter().filter_map(|&song| {
            let (_, track) = tracks.get((*matched.counterparts.get(song)?)?)?;
            let ours = &self.known.get(song)?.title;
            Some(format!("\u{201c}{ours}\u{201d} is \u{201c}{}\u{201d} there", track.title))
        });
        let mut said: Vec<String> = named.by_ref().take(MOST_NAMED).collect();
        let more = named.count();
        if more > 0 {
            said.push(format!("{more} more differ"));
        }
        (!said.is_empty()).then(|| said.join(", "))
    }

    /// Where the lookup is, or how surely the release is the one.
    pub(crate) fn status(&self) -> Status {
        let says = |said: String, warning| Status {
            said,
            warning,
            failed: false,
        };
        if let Some((_, why)) = &self.failed {
            return Status {
                said: format!("MusicBrainz did not answer: {why}"),
                warning: true,
                failed: true,
            };
        }
        if let Some((_, question)) = &self.asked {
            return says(
                match question {
                    _ if self.busy => "MusicBrainz is busy. Asking again\u{2026}",
                    Question::Release(_) => "Reading a release\u{2026}",
                    _ => "Searching MusicBrainz\u{2026}",
                }
                .to_owned(),
                false,
            );
        }
        let what = if self.subject.album { "album" } else { "song" };
        let picked = self.candidates.iter().find(|found| self.is_picked(found));
        let Some(found @ Candidate { matched, .. }) = picked else {
            return if self.candidates.is_empty() {
                says(format!("MusicBrainz knows no {what} like this."), true)
            } else {
                says(
                    format!(
                        "None of these is surely where the {what} is from. Press one to see \
                         what it would change."
                    ),
                    true,
                )
            };
        };
        if self.files.is_none() {
            return says("Reading the files\u{2026}".to_owned(), false);
        }
        let (count, songs) = (matched.matched(), self.songs());
        let how_many = match songs {
            1 => String::new(),
            _ if count == songs => ": every song has its track".to_owned(),
            _ => format!(": {count} of {songs} songs have their track"),
        };
        let sure = match matched.sureness {
            Sureness::Sure => "This is",
            Sureness::Likely => "This is probably",
            Sureness::Unsure => "This may not be",
        };
        let mut said = format!("{sure} the {what}{how_many}.");
        let renamed = self.renamed_said(found);
        if let Some(renamed) = &renamed {
            said.push_str(&format!(" But {renamed}: see that it is the same song."));
        }
        if self.comparison.as_ref().is_some_and(Comparison::guessed) {
            said.push_str(" Its file names no album, so this one is a guess: only what is the song's own is ticked.");
        }
        says(said, matched.sureness == Sureness::Unsure || renamed.is_some())
    }
}

/// Carries out `work`, under the store's owner.
pub(super) fn carry_out(store: Store, work: Work) {
    let tell = move |message| store.dispatch(AppMessage::MusicBrainz(message));
    match work {
        Work::Read { look, paths } => {
            spawn(async move {
                let asked = paths.len();
                let files = blocking(move || tag_writer::inspect_all(&paths))
                    .await
                    .unwrap_or_else(|error| vec![Err(error.to_string()); asked]);
                tell(Message::Read { look, files });
            });
        }
        Work::Ask { number, question } => {
            spawn(async move {
                let wanted = || store.peek(|model| model.musicbrainz.waits_for(number));
                let busy = || tell(Message::Busy(number));
                if let Some(answer) = client::ask(question, wanted, busy).await {
                    tell(Message::Answered {
                        question: number,
                        answer,
                    });
                }
            });
        }
        Work::Cover {
            number,
            release,
            paths,
        } => {
            spawn(async move {
                let wanted = || store.peek(|model| model.musicbrainz.waits_for_cover(number));
                if let Some(cover) = client::find_cover(release, paths, wanted).await {
                    tell(Message::CoverCame {
                        question: number,
                        cover,
                    });
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::update as app_update;
    use super::*;
    use crate::library::musicbrainz::answers::*;
    use crate::library::musicbrainz::changes::Stays;
    use crate::library::tag_writer::Tags;
    use crate::library::test_track;

    /// A library with the album of `answer` as tracks 1 and on, tagged as
    /// MusicBrainz has it but for `change`, and another song.
    fn app(answer: &str, change: impl Fn(&mut Track)) -> Model {
        let release = whole(answer);
        let song = |(id, (disc, track)): (i64, (&musicbrainz::Disc, &musicbrainz::Track))| {
            let path = PathBuf::from(format!("/music/album/{id:02}.flac"));
            let mut song = test_track(id, path, Some(&release.title));
            song.title = track.title.clone();
            song.artist = Some("Daft Punk".to_owned());
            song.year = release.year();
            song.disc_number = Some(disc.position);
            song.track_number = Some(track.position);
            song.duration_ms = track.length_ms;
            change(&mut song);
            song
        };
        let mut songs: Vec<Track> = (1..).zip(release.tracks()).map(song).collect();
        songs.push(test_track(99, PathBuf::from("/music/other/99.flac"), Some("other")));
        let mut app = Model::default();
        let _ = app.set_tracks(songs);
        app
    }

    fn send(app: &mut Model, message: Message) -> Vec<Work> {
        let effects = app_update(app, AppMessage::MusicBrainz(message));
        let work = effects.into_iter().filter_map(|effect| match effect {
            Effect::MusicBrainz(work) => Some(work),
            Effect::Library(command) => panic!("the library is asked for {command:?}"),
            _ => None,
        });
        work.collect()
    }

    fn open_album(app: &mut Model) -> Vec<Work> {
        let album = app.tracks[app.track_positions[&1]].album_identity().to_owned();
        let work = send(app, Message::AlbumPressed(album.into()));
        read_files(app, &work);
        work
    }

    /// The files say what the library does.
    fn read_files(app: &mut Model, work: &[Work]) {
        let Some(Work::Read { look, paths }) = work.first() else {
            panic!("the files are not read: {work:?}");
        };
        let files = paths.iter().map(|path| {
            let track = app.tracks.iter().find(|track| track.path == *path).unwrap();
            Ok(Inspected {
                tags: Tags {
                    title: Some(track.title.clone()),
                    artist: track.artist.clone(),
                    album: track.album.clone(),
                    ..Tags::default()
                },
                unwritable: None,
            })
        });
        let files = files.collect();
        assert!(send(app, Message::Read { look: *look, files }).is_empty());
    }

    /// The one question of `work`, and its number.
    fn asked(work: &[Work]) -> (u64, Question) {
        let mut asked = work.iter().filter_map(|work| match work {
            Work::Ask { number, question } => Some((*number, question.clone())),
            _ => None,
        });
        let first = asked.next().unwrap_or_else(|| panic!("nothing is asked: {work:?}"));
        assert_eq!(asked.next(), None, "one question at a time");
        first
    }

    fn answer(app: &mut Model, work: &[Work], releases: Vec<Release>) -> Vec<Work> {
        let (question, _) = asked(work);
        let answer = Ok(releases);
        send(app, Message::Answered { question, answer })
    }

    /// Answers a question for a release with `body`, as the release that
    /// was asked for.
    fn answer_release(app: &mut Model, work: &[Work], body: &str) -> Vec<Work> {
        let (_, Question::Release(id)) = asked(work) else {
            panic!("no release is asked for: {work:?}");
        };
        let mut release = whole(body);
        release.id = id;
        answer(app, work, vec![release])
    }

    fn look(app: &Model) -> &Look {
        app.musicbrainz.look().expect("it is open")
    }

    #[test]
    fn an_album_is_searched_read_compared_and_its_cover_asked_for_and_no_more() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        assert!(matches!(asked(&work).1, Question::Releases(query) if query.contains("Discovery")));
        assert_eq!(look(&app).status().said, "Searching MusicBrainz\u{2026}");

        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let (_, Question::Release(first)) = asked(&work) else {
            panic!("no release is read: {work:?}");
        };
        let candidate = look(&app).candidate(0).unwrap();
        assert_eq!((&candidate.release.id, candidate.release.year()), (&first, Some(2001)));
        let work = answer_release(&mut app, &work, DISCOVERY_CD);
        let [Work::Cover { number, release, paths }] = &work[..] else {
            panic!("the cover is not asked for: {work:?}");
        };
        assert_eq!((release, paths.len()), (&first, 14));
        assert_eq!(look(&app).status().said, "This is the album: every song has its track.");
        assert_eq!(look(&app).others(), 24);
        assert!(!look(&app).others_listed());
        // The ids are new to every song, and there is no cover.
        assert_eq!(look(&app).accepted().len(), 14);
        let none = Message::CoverCame {
            question: *number,
            cover: Ok(None),
        };
        assert!(send(&mut app, none).is_empty());
        assert_eq!(look(&app).cover_said(), None);
    }

    #[test]
    fn the_ids_in_the_files_are_asked_about_before_their_names() {
        let mut app = app(DISCOVERY_CD, |track| {
            track.release_id = Some(DISCOVERY_CD_ID.to_uppercase());
        });
        let work = open_album(&mut app);
        assert_eq!(asked(&work).1, Question::Release(DISCOVERY_CD_ID.to_owned()));
        let _ = answer_release(&mut app, &work, DISCOVERY_CD);
        assert!(look(&app).comparison().is_some());

        // Others are searched for only once the user wants them, and take
        // nothing from what is compared.
        assert!(look(&app).offers_more());
        let work = send(&mut app, Message::MorePressed);
        assert!(!look(&app).offers_more());
        assert!(answer(&mut app, &work, found(DISCOVERY_SEARCH)).is_empty());
        assert!(look(&app).others_listed());
        assert_eq!(look(&app).others(), 24);
        assert!(look(&app).comparison().is_some());

        // An id that is gone, and a recording's.
        let id = ONE_MORE_TIME_ID;
        let mut app = self::app(DISCOVERY_CD, |track| {
            track.release_id = Some(ALIVE_ID.to_owned());
            track.recording_id = (track.track_number == Some(1)).then(|| id.to_owned());
        });
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, Vec::new());
        assert_eq!(asked(&work).1, Question::WithRecording(id.to_owned()));
        let work = answer(&mut app, &work, Vec::new());
        assert!(matches!(asked(&work).1, Question::Releases(_)));
    }

    #[test]
    fn a_release_that_is_something_else_waits_for_the_user_to_say_it_is_the_one() {
        // An album called as the concert is, of songs a little shorter.
        let mut app = app(ALIVE, |track| {
            track.duration_ms = track.duration_ms.map(|length| length - 5_000);
        });
        let mut work = open_album(&mut app);
        let mut read = 0;
        while !work.is_empty() {
            work = match asked(&work).1 {
                Question::Release(_) => {
                    read += 1;
                    answer_release(&mut app, &work, ALIVE)
                }
                _ => answer(&mut app, &work, found(ALIVE_SEARCH)),
            };
        }
        // Its other editions have the same songs, and are not read.
        assert_eq!(read, 1);
        assert!(look(&app).comparison().is_none());
        assert!(look(&app).status().warning);
        assert!(look(&app).others_listed());
        assert!(look(&app).accepted().is_empty());

        let candidate = look(&app).candidate(0).unwrap();
        assert_eq!(candidate.matched.against, ["A live recording"]);
        let (first, second) = (
            candidate.release.id.clone(),
            look(&app).candidate(1).unwrap().release.id.clone(),
        );
        // It is known to have no cover: none is asked for.
        assert!(send(&mut app, Message::ReleasePressed(first)).is_empty());
        assert!(look(&app).comparison().is_some());
        assert_eq!(
            look(&app).status().said,
            "This may not be the album: every song has its track."
        );
        // Another is read before it is compared.
        let work = send(&mut app, Message::ReleasePressed(second.clone()));
        assert!(look(&app).comparison().is_none());
        assert_eq!(asked(&work).1, Question::Release(second.clone()));
        let _ = answer_release(&mut app, &work, ALIVE);
        assert_eq!(look(&app).comparison().unwrap().release(), second);
    }

    #[test]
    fn a_song_is_compared_with_its_track_and_never_given_the_albums_id() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = send(&mut app, Message::TrackPressed(1));
        read_files(&mut app, &work);
        assert!(matches!(asked(&work).1, Question::Recordings(query) if query.contains("One More Time")));
        let work = answer(&mut app, &work, found(ONE_MORE_TIME_SEARCH));
        let _ = answer_release(&mut app, &work, DISCOVERY_CD);
        assert_eq!(look(&app).status().said, "This is the song.");
        let accepted = look(&app).accepted();
        assert_eq!(accepted.len(), 1);
        assert_eq!((accepted[0].track, &accepted[0].release), (1, &None));
        assert_eq!(accepted[0].recording.as_deref(), Some(ONE_MORE_TIME_ID));
    }

    #[test]
    fn an_album_with_a_song_whose_file_is_gone_is_not_all_of_it() {
        for gone in [false, true] {
            let mut app = app(DISCOVERY_CD, |track| track.present = !(gone && track.id == 14));
            let work = open_album(&mut app);
            let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
            let _ = answer_release(&mut app, &work, DISCOVERY_CD);
            let comparison = look(&app).comparison().unwrap();
            assert_eq!(comparison.release_withheld().is_some(), gone);
            let accepted = look(&app).accepted();
            assert_eq!(accepted.len(), if gone { 13 } else { 14 });
            assert!(accepted.iter().all(|song| song.release.is_some() != gone));
        }
    }

    #[test]
    fn a_song_the_release_has_not_stays_as_it_is() {
        let mut app = app(DISCOVERY_CD, |track| {
            if track.id == 14 {
                track.title = "A Bonus".to_owned();
                track.duration_ms = Some(90_000);
            }
        });
        let work = open_album(&mut app);
        let mut work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        while !matches!(work[..], [Work::Cover { .. }]) {
            work = match asked(&work).1 {
                Question::Release(_) => answer_release(&mut app, &work, DISCOVERY_CD),
                other => panic!("{other:?}"),
            };
        }
        let look = look(&app);
        assert_eq!(
            look.status().said,
            "This is probably the album: 13 of 14 songs have their track."
        );
        let song = &look.comparison().unwrap().songs[13];
        assert_eq!(song.stays, Some(Stays::NoCounterpart));
        assert!(look.accepted().iter().all(|song| song.track != 14 && song.release.is_none()));
    }

    #[test]
    fn closed_it_asks_nothing_more_and_takes_no_answer_of_before() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        let (first, _) = asked(&work);
        assert!(app.musicbrainz.waits_for(first));
        assert!(send(&mut app, Message::Closed).is_empty());
        assert!(!app.musicbrainz.waits_for(first), "it is not even sent");
        let late = |question| Message::Answered {
            question,
            answer: Ok(found(DISCOVERY_SEARCH)),
        };
        assert!(send(&mut app, late(first)).is_empty());
        assert!(app.musicbrainz.look().is_none());

        // Nor does the next lookup, which is told from the first.
        let second = open_album(&mut app);
        assert!(send(&mut app, late(first)).is_empty());
        assert_eq!(look(&app).others(), 0);
        assert!(!send(&mut app, late(asked(&second).0)).is_empty());
        // Nothing else opens over one that is open.
        assert!(send(&mut app, Message::TrackPressed(99)).is_empty());
    }

    #[test]
    fn a_question_without_an_answer_can_be_asked_again() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        let (number, question) = asked(&work);
        assert!(send(&mut app, Message::Busy(number)).is_empty());
        assert_eq!(look(&app).status().said, "MusicBrainz is busy. Asking again\u{2026}");
        let failed = Message::Answered {
            question: number,
            answer: Err("offline".to_owned()),
        };
        assert!(send(&mut app, failed).is_empty());
        let status = look(&app).status();
        assert!(status.failed && status.said.contains("offline"));
        let work = send(&mut app, Message::RetryPressed);
        assert_eq!(asked(&work).1, question);
        assert!(!look(&app).status().failed);
        assert!(!answer(&mut app, &work, found(DISCOVERY_SEARCH)).is_empty());
    }

    #[test]
    fn what_musicbrainz_has_not_is_searched_loosely_and_then_said() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, Vec::new());
        assert!(matches!(asked(&work).1, Question::Releases(query) if query.contains("discovery")));
        assert!(answer(&mut app, &work, Vec::new()).is_empty());
        let status = look(&app).status();
        assert_eq!(status.said, "MusicBrainz knows no album like this.");
        assert!(look(&app).lines().is_empty());
        let _ = send(&mut app, Message::Closed);

        // A song with no artist has too little to be asked by.
        let work = send(&mut app, Message::TrackPressed(99));
        assert!(matches!(work[..], [Work::Read { .. }]));
    }

    #[test]
    fn a_cover_of_a_release_that_was_left_is_not_taken() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let work = answer_release(&mut app, &work, DISCOVERY_CD);
        let [Work::Cover { number, .. }] = work[..] else {
            panic!("the cover is not asked for");
        };
        let other = look(&app).candidate(1).unwrap().release.id.clone();
        let work = send(&mut app, Message::ReleasePressed(other));
        let late = Message::CoverCame {
            question: number,
            cover: Err("late".to_owned()),
        };
        let _ = send(&mut app, late);
        assert_eq!(look(&app).cover_said(), None);
        let work = answer_release(&mut app, &work, DISCOVERY_VINYL);
        assert!(matches!(work[..], [Work::Cover { .. }]));
        assert!(look(&app).cover_said().is_some_and(|status| !status.failed));

        // One that does not come can be asked for again.
        let [Work::Cover { number, .. }] = work[..] else {
            panic!("the cover is not asked for");
        };
        assert!(app.musicbrainz.waits_for_cover(number));
        let failed = Message::CoverCame {
            question: number,
            cover: Err("offline".to_owned()),
        };
        let _ = send(&mut app, failed);
        assert!(look(&app).cover_said().is_some_and(|status| status.failed));
        let work = send(&mut app, Message::CoverRetryPressed);
        let [Work::Cover { number, .. }] = work[..] else {
            panic!("the cover is not asked for again");
        };
        // Closed, it is not wanted any more.
        assert!(app.musicbrainz.waits_for_cover(number));
        let _ = send(&mut app, Message::Closed);
        assert!(!app.musicbrainz.waits_for_cover(number));
    }

    #[test]
    fn an_id_that_was_merged_into_another_is_followed() {
        let mut app = app(MERGED, |track| {
            track.artist = Some("Martin Eve".to_owned());
            track.release_id = Some(MERGED_ID.to_owned());
        });
        let work = open_album(&mut app);
        assert_eq!(asked(&work).1, Question::Release(MERGED_ID.to_owned()));
        let _ = answer(&mut app, &work, vec![whole(MERGED)]);
        let comparison = look(&app).comparison().expect("it is compared");
        assert_ne!(comparison.release(), MERGED_ID);
        assert!(look(&app).status().said.starts_with("This is the album"));
        assert_eq!(comparison.release_change().unwrap().0, Some(MERGED_ID));
    }

    #[test]
    fn an_edition_with_another_bonus_track_has_the_others_read_and_is_said_to_differ() {
        let mut app = app(DISCOVERY_CD, |track| {
            if track.id == 14 {
                track.title = "Horizon".to_owned();
            }
        });
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let second = answer_release(&mut app, &work, DISCOVERY_CD);
        let (_, Question::Release(right)) = asked(&second) else {
            panic!("no other edition is read: {second:?}");
        };
        // The next one has it.
        let mut release = whole(DISCOVERY_CD);
        release.id = right.clone();
        release.discs[0].tracks[13].title = "Horizon".to_owned();
        let _ = answer(&mut app, &second, vec![release]);
        assert_eq!(look(&app).comparison().unwrap().release(), right);
        assert!(!look(&app).status().warning);
        let _ = send(&mut app, Message::Closed);

        // None has: the best is compared, and the song named.
        let work = open_album(&mut app);
        let mut work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        while !matches!(work[..], [Work::Cover { .. }]) {
            work = answer_release(&mut app, &work, DISCOVERY_CD);
        }
        let status = look(&app).status();
        assert!(status.warning && status.said.starts_with("This is probably the album"));
        assert!(
            status.said.contains("\u{201c}Horizon\u{201d} is \u{201c}Too Long\u{201d} there"),
            "{}",
            status.said
        );
    }

    #[test]
    fn what_was_found_before_a_question_failed_is_compared_or_listed() {
        let fail = |app: &mut Model, work: &[Work]| {
            let answer = Err("offline".to_owned());
            let question = asked(work).0;
            send(app, Message::Answered { question, answer })
        };
        // One read and probably it, and another that does not come.
        let mut app = app(DISCOVERY_CD, |track| {
            if track.id == 14 {
                track.title = "Horizon".to_owned();
            }
        });
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let work = answer_release(&mut app, &work, DISCOVERY_CD);
        let work = fail(&mut app, &work);
        assert!(matches!(work[..], [Work::Cover { .. }]));
        assert!(look(&app).comparison().is_some() && !look(&app).status().failed);

        // None read: they are listed, and it can be asked again.
        let mut app = self::app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        assert!(fail(&mut app, &work).is_empty());
        assert!(look(&app).status().failed);
        assert_eq!(look(&app).lines().len(), 26, "the title and each of them");
        let work = send(&mut app, Message::RetryPressed);
        assert!(!answer_release(&mut app, &work, DISCOVERY_CD).is_empty());
    }

    #[test]
    fn an_album_with_a_guest_is_searched_by_the_artist_of_all_its_songs() {
        let guest = |track: &mut Track| {
            if track.id == 1 {
                track.artist = Some("Daft Punk feat. Romanthony".to_owned());
            }
        };
        let mut app = app(DISCOVERY_CD, guest);
        let work = open_album(&mut app);
        assert!(matches!(asked(&work).1, Question::Releases(query) if query.contains("daft punk")));
        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let _ = answer_release(&mut app, &work, DISCOVERY_CD);
        assert!(look(&app).status().said.starts_with("This is the album"));
    }

    #[test]
    fn the_release_the_user_looks_at_is_kept_however_many_are_found() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let work = open_album(&mut app);
        let work = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let _ = answer_release(&mut app, &work, DISCOVERY_CD);
        let last = look(&app).candidate(24).unwrap().release.id.clone();
        let work = send(&mut app, Message::ReleasePressed(last.clone()));
        let _ = answer_release(&mut app, &work, DISCOVERY_CD);
        // It falls behind forty better ones.
        {
            let look = app.musicbrainz.look.as_mut().unwrap();
            let picked = look.candidates.iter_mut().find(|found| found.release.id == last);
            picked.unwrap().matched.score = -5_000;
        }
        let more = (0..40).map(|number| {
            let mut release = whole(DISCOVERY_CD);
            release.id = format!("00000000-0000-4000-8000-0000000000{number:02}");
            release
        });
        let more = more.collect();
        let work = send(&mut app, Message::MorePressed);
        let _ = answer(&mut app, &work, more);
        let look = look(&app);
        assert!((0..=30).any(|at| look.candidate(at).is_some_and(|found| look.is_picked(found))));
        assert_eq!(look.others(), 30);
        assert!(!look.status().said.starts_with("None of these"));
    }

    #[test]
    fn a_release_is_asked_for_once_though_the_files_are_read_meanwhile() {
        let mut app = app(DISCOVERY_CD, |_| {});
        let album = app.tracks[app.track_positions[&1]].album_identity().to_owned();
        let work = send(&mut app, Message::AlbumPressed(album.into()));
        let _ = answer(&mut app, &work, found(DISCOVERY_SEARCH));
        let other = look(&app).candidate(5).unwrap().release.id.clone();
        assert_eq!(send(&mut app, Message::ReleasePressed(other)).len(), 1);
        // Nothing more is asked by reading them.
        read_files(&mut app, &work);
    }
}
