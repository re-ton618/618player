//! Mornye, the app that fetches music: which one this app is paired with,
//! what a search found for it, what it is being asked, what came of the
//! last thing it was asked, and how far its downloads are while the Mornye
//! tab shows. The asking is [`crate::platform::mornye`]'s, off the UI
//! thread; what the user types is the views' own.

use std::collections::HashSet;
use std::time::Duration;

use super::Effect;
use crate::library::Track;
use crate::platform::mornye::{Download, Found, Paired, Stage};

/// How soon Mornye is asked for its downloads again: while something is
/// under way, and while nothing is (or it did not answer).
const WATCH_BUSY: Duration = Duration::from_millis(1500);
const WATCH_IDLE: Duration = Duration::from_secs(5);
/// The downloads the tab shows, the newest: as many as Mornye tells of.
const MOST_SHOWN: usize = 200;

/// What is being asked, of Mornye or (a search) of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waiting {
    Pairing,
    /// A link is with Mornye, which reads what it names.
    Queuing,
    Searching,
    /// A track a search found is with Mornye.
    Fetching,
    /// Mornye, on this computer, is being opened.
    Opening,
}

/// What came of the last thing asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Said {
    /// Mornye queued this many tracks.
    Queued(usize),
    /// A search found nothing for this.
    Nothing(String),
    /// Why it did not, or could not be asked.
    Failed(String),
}

/// One of Mornye's downloads, and the library's track it became, once the
/// library has one called the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shown {
    pub(super) download: Download,
    pub(super) track: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct State {
    paired: Option<Paired>,
    waiting: Option<Waiting>,
    /// Mornye was not running when it was asked: it is being opened first.
    opening: bool,
    said: Option<Said>,
    /// What the last search found.
    found: Vec<Found>,
    /// Mornye's downloads since the tab first looked, the newest first.
    downloads: Vec<Shown>,
    /// Mornye's queue as it was last told, the newest last.
    told: Vec<Download>,
    /// The downloads that had ended before the tab first looked, which it
    /// does not show; none until it has looked.
    before: Option<HashSet<String>>,
    /// How many askings for Mornye's downloads are under way: one, and a
    /// second at once when something was just queued.
    watching: u8,
    /// Something was just queued: Mornye is asked for its downloads at
    /// once, not when the asking under way has waited its time.
    nudged: bool,
    /// How many times Mornye was asked for its downloads and answered, or
    /// did not.
    looks: u64,
    /// How many times in a row Mornye did not answer that.
    missed: u64,
    /// What the tab's field is to say, asked for elsewhere, and which such
    /// asking it is.
    filled: Option<(u64, String)>,
    fills: u64,
    /// What the field was last filled with: another player's word, which is
    /// searched for and never Mornye's to queue, whatever it looks like.
    foreign: Option<String>,
    /// Why Mornye did not tell its downloads when last asked.
    silent: Option<String>,
    /// A download that ended has no track yet, and the library or the
    /// downloads changed since one was looked for.
    unmatched: bool,
}

impl State {
    /// The Mornye the last run was paired with.
    pub(super) fn restored() -> Self {
        Self {
            paired: crate::platform::mornye::saved(),
            ..Self::default()
        }
    }

    pub(super) fn paired(&self) -> Option<&Paired> {
        self.paired.as_ref()
    }

    pub(super) fn busy(&self) -> bool {
        self.waiting.is_some()
    }

    pub(super) fn found(&self) -> &[Found] {
        &self.found
    }

    pub(super) fn downloads(&self) -> &[Shown] {
        &self.downloads
    }

    /// Why Mornye does not tell its downloads, while it does not.
    pub(super) fn silent(&self) -> Option<&str> {
        self.silent.as_deref()
    }

    /// What there is to say of what was asked: the words, and whether
    /// they tell of something that went wrong. Nothing of tracks that
    /// were queued: their rows say so.
    pub(super) fn line(&self) -> Option<(String, bool)> {
        let plain = |said: &str| Some((said.to_owned(), false));
        match (self.waiting, &self.said) {
            (Some(_), _) if self.opening => plain("Opening Mornye\u{2026}"),
            (Some(Waiting::Pairing), _) => plain("Pairing with Mornye\u{2026}"),
            (Some(Waiting::Queuing), _) => plain("Mornye is reading the link\u{2026}"),
            (Some(Waiting::Searching), _) => plain("Searching\u{2026}"),
            (Some(Waiting::Fetching), _) => plain("Asking Mornye\u{2026}"),
            (Some(Waiting::Opening), _) => plain("Opening Mornye\u{2026}"),
            (None, Some(Said::Queued(0))) => {
                Some(("Mornye found nothing to queue.".to_owned(), true))
            }
            (None, Some(Said::Queued(_))) => None,
            (None, Some(Said::Nothing(query))) => {
                Some((format!("Nothing found for \u{201c}{query}\u{201d}."), false))
            }
            (None, Some(Said::Failed(why))) => Some((why.clone(), true)),
            (None, None) => None,
        }
    }

    /// The tracks Mornye fetched that the library has, the newest first.
    pub(super) fn fetched(&self) -> Vec<i64> {
        self.downloads
            .iter()
            .filter_map(|shown| shown.track)
            .collect()
    }

    /// One thing is asked at a time: `waiting`, with `effect`, unless
    /// something is.
    fn ask(&mut self, waiting: Waiting, effect: Effect) -> Option<Effect> {
        if self.waiting.is_some() {
            return None;
        }
        self.waiting = Some(waiting);
        self.opening = false;
        self.said = None;
        Some(effect)
    }

    fn answered(&mut self, said: Option<Said>) {
        self.waiting = None;
        self.opening = false;
        self.said = said;
    }

    /// The user asked to pair with the Mornye at `address`, which shows
    /// `pin`.
    pub(super) fn pair(&mut self, address: String, pin: String) -> Option<Effect> {
        self.ask(Waiting::Pairing, Effect::PairWithMornye { address, pin })
    }

    /// What came of pairing: a failure leaves the Mornye paired with
    /// before, if one was.
    pub(super) fn pairing_ended(&mut self, result: Result<Paired, String>) {
        match result {
            Ok(paired) => {
                self.forget_downloads();
                self.paired = Some(paired);
                self.answered(None);
            }
            Err(why) => self.answered(Some(Said::Failed(why))),
        }
    }

    /// The user asked to forget the Mornye paired with.
    pub(super) fn forget(&mut self) -> Option<Effect> {
        if self.waiting.is_some() || self.paired.is_none() {
            return None;
        }
        self.paired = None;
        self.said = None;
        self.found.clear();
        self.forget_downloads();
        Some(Effect::ForgetMornye)
    }

    /// Another Mornye's downloads are not this one's.
    fn forget_downloads(&mut self) {
        self.downloads.clear();
        self.told.clear();
        self.before = None;
        self.silent = None;
        self.unmatched = false;
    }

    /// What the tab's field is to say, until something is entered in it.
    pub(super) fn filled(&self) -> Option<&(u64, String)> {
        self.filled.as_ref()
    }

    /// The tab is to have `query` in its field, which another player's song
    /// is called by, over what a search for that `found`. Not while the tab
    /// waits for an answer of its own ([`Self::busy`]).
    pub(super) fn look_for(&mut self, query: String, found: Vec<Found>) {
        self.fills += 1;
        self.filled = Some((self.fills, query.clone()));
        self.foreign = Some(query.clone());
        self.searched(query, Ok(found));
    }

    /// Every download Mornye is known to have or have had, the newest
    /// first: those that had ended before the tab first looked too, which
    /// it does not show.
    pub(super) fn known(&self) -> impl Iterator<Item = &Download> {
        let shown = self.downloads.iter().map(|shown| &shown.download);
        let gone = |download: &&Download| self.told.iter().all(|told| told.id != download.id);
        self.told.iter().rev().chain(shown.filter(gone))
    }

    /// How many times Mornye was asked for its downloads until now.
    pub(super) fn looks(&self) -> u64 {
        self.looks
    }

    /// How many of the last of them, in a row, it did not answer.
    pub(super) fn missed(&self) -> u64 {
        self.missed
    }

    /// Mornye took something, and so answers: it is asked for its downloads
    /// at once.
    pub(super) fn nudge(&mut self) {
        self.nudged = true;
        self.missed = 0;
    }

    /// The user entered `typed` in the Mornye tab: a link is Mornye's to
    /// queue, anything else is searched for.
    pub(super) fn enter(&mut self, typed: &str) -> Option<Effect> {
        let typed = typed.trim();
        if self.paired.is_none() || typed.is_empty() {
            return None;
        }
        self.filled = None;
        let foreign = self.foreign.as_ref().is_some_and(|query| query.trim() == typed);
        if !foreign && is_link(typed) {
            self.ask(Waiting::Queuing, Effect::QueueInMornye(typed.to_owned()))
        } else {
            self.ask(
                Waiting::Searching,
                Effect::SearchForMornye(typed.to_owned()),
            )
        }
    }

    /// What a search for `query` found.
    pub(super) fn searched(&mut self, query: String, result: Result<Vec<Found>, String>) {
        match result {
            Ok(found) => {
                let said = found.is_empty().then_some(Said::Nothing(query));
                self.found = found;
                self.answered(said);
            }
            Err(why) => self.answered(Some(Said::Failed(why))),
        }
    }

    /// The user asked for the found track the catalog calls `id`: Mornye
    /// is to fetch it.
    pub(super) fn fetch(&mut self, id: &str) -> Option<Effect> {
        let found = self.found.iter().find(|found| found.id == id)?.clone();
        self.ask(Waiting::Fetching, Effect::FetchInMornye(found))
    }

    /// What came of asking Mornye to queue a link or a found track.
    pub(super) fn queued(&mut self, result: Result<usize, String>) {
        self.nudged = matches!(result, Ok(tracks) if tracks > 0);
        self.answered(Some(match result {
            Ok(tracks) => Said::Queued(tracks),
            Err(why) => Said::Failed(why),
        }));
    }

    /// Mornye was not running when it was asked: it is being opened.
    pub(super) fn opening(&mut self) {
        self.opening = self.waiting.is_some();
    }

    /// The user asked to open the Mornye on this computer.
    pub(super) fn open(&mut self) -> Option<Effect> {
        self.paired.as_ref()?;
        self.ask(Waiting::Opening, Effect::OpenMornye)
    }

    /// What came of opening Mornye.
    pub(super) fn opened(&mut self, result: Result<(), String>) {
        self.answered(result.err().map(Said::Failed));
    }

    /// Asks Mornye for its downloads while they are looked at (`shown`: the
    /// tab shows, or a room's row says how far one is) and one is paired
    /// with: at once the first time and when something was just queued,
    /// then sooner while something is under way than while nothing is.
    /// One asking waits at a time, beside the one a queuing brings.
    pub(super) fn watch(&mut self, shown: bool) -> Option<Effect> {
        if !shown || self.paired.is_none() {
            return None;
        }
        if self.nudged && self.watching < 2 {
            self.nudged = false;
            self.watching += 1;
            return Some(Effect::WatchMornye(Duration::ZERO));
        }
        if self.watching > 0 {
            return None;
        }
        self.watching = 1;
        let under_way = self.waiting.is_some()
            || self
                .downloads
                .iter()
                .any(|shown| !shown.download.stage.ended());
        Some(Effect::WatchMornye(
            if self.before.is_none() && self.silent.is_none() {
                Duration::ZERO
            } else if under_way && self.silent.is_none() {
                WATCH_BUSY
            } else {
                WATCH_IDLE
            },
        ))
    }

    /// What Mornye told of its queue, the newest last. What had ended in
    /// it before the first look is left out for good. Mornye takes a
    /// download out of its queue as it completes: one that was under way
    /// and is told no more is fetched, and stays shown (one taken out by
    /// hand there reads the same; the library then never has it). A
    /// download keeps the track it was matched to.
    pub(super) fn watched(&mut self, result: Result<Vec<Download>, String>) {
        self.watching = self.watching.saturating_sub(1);
        self.looks += 1;
        let told = match result {
            Ok(told) => told,
            Err(why) => {
                self.silent = Some(why);
                self.missed += 1;
                return;
            }
        };
        self.silent = None;
        self.missed = 0;
        let before = self.before.get_or_insert_with(|| {
            told.iter()
                .filter(|download| download.stage.ended())
                .map(|download| download.id.clone())
                .collect()
        });
        // What is new goes first, the newest of it leading; what was shown
        // keeps its place, so a row never moves under the pointer.
        let mut shown: Vec<Shown> = told
            .iter()
            .rev()
            .filter(|download| !before.contains(&download.id))
            .filter(|download| {
                self.downloads
                    .iter()
                    .all(|shown| shown.download.id != download.id)
            })
            .cloned()
            .map(|download| Shown {
                download,
                track: None,
            })
            .collect();
        for was in &self.downloads {
            let now = told.iter().find(|download| download.id == was.download.id);
            match now {
                Some(download) => shown.push(Shown {
                    download: download.clone(),
                    track: was.track,
                }),
                // What failed or was skipped, and is told no more, was
                // cleared there.
                None if was.download.stage.ended() && was.download.stage != Stage::Completed => {}
                None => {
                    let mut fetched = was.clone();
                    fetched.download.stage = Stage::Completed;
                    fetched.download.percent = 100;
                    shown.push(fetched);
                }
            }
        }
        shown.truncate(MOST_SHOWN);
        self.told = told;
        if shown != self.downloads {
            self.downloads = shown;
            self.library_changed();
        }
    }

    /// The library's tracks changed: a download that ended may have its
    /// track now.
    pub(super) fn library_changed(&mut self) {
        self.unmatched = self.downloads.iter().any(Shown::lacks_track);
    }

    /// Gives each download that ended and has no track the one `tracks`
    /// has for it, when a track is to be looked for.
    pub(super) fn match_tracks(&mut self, tracks: &[Track]) {
        if !std::mem::take(&mut self.unmatched) {
            return;
        }
        for shown in self
            .downloads
            .iter_mut()
            .filter(|shown| shown.lacks_track())
        {
            shown.track = in_library(tracks, &shown.download);
        }
    }
}

impl Shown {
    fn lacks_track(&self) -> bool {
        self.track.is_none() && self.download.stage == Stage::Completed
    }
}

/// Whether what was typed names something for Mornye to read: a web
/// address, or a service's own scheme (`spotify:track:…`).
pub(super) fn is_link(typed: &str) -> bool {
    let scheme = typed.split_once(':').map(|(scheme, _)| scheme);
    !typed.contains(char::is_whitespace)
        && scheme.is_some_and(|scheme| {
            scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// The library's track that `download` became: one that is there and
/// called the same, by the same artist when both name one (either may name
/// more of them than the other).
fn in_library(tracks: &[Track], download: &Download) -> Option<i64> {
    let lower = |told: &str| told.trim().to_lowercase();
    let title = lower(&download.title);
    let artist = lower(&download.artist);
    let first = artist
        .split([',', ';', '&'])
        .next()
        .map(str::trim)
        .unwrap_or_default();
    tracks
        .iter()
        .filter(|track| track.present && lower(&track.title) == title)
        .find(|track| {
            let by = track.artist.as_deref().map(lower).unwrap_or_default();
            artist.is_empty()
                || by.is_empty()
                || by.contains(&artist)
                || artist.contains(&by)
                || by.contains(first)
                // "A feat. B", which the file has as A and B.
                || track.artists().any(|one| artist.contains(&lower(one)))
        })
        .map(|track| track.id)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::library::test_track;

    fn studio() -> Paired {
        Paired {
            name: "Studio".to_owned(),
            address: "192.168.1.20:47710".to_owned(),
            code: "f7a3 1a56".to_owned(),
        }
    }

    fn paired() -> State {
        let mut state = State::default();
        state.pairing_ended(Ok(studio()));
        state
    }

    fn found(id: &str, title: &str) -> Found {
        Found {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: "Daft Punk".to_owned(),
            album: "Discovery".to_owned(),
            seconds: 224,
            cover: None,
            thumb: None,
        }
    }

    fn download(id: &str, title: &str, stage: Stage, percent: u8) -> Download {
        Download {
            id: id.to_owned(),
            title: title.to_owned(),
            artist: "Daft Punk".to_owned(),
            stage,
            percent,
        }
    }

    fn said(state: &State) -> Option<String> {
        state.line().map(|(said, _)| said)
    }

    #[test]
    fn pairing_is_asked_once_and_a_failure_keeps_who_was_paired() {
        let mut state = State::default();
        // Nobody to ask yet.
        assert_eq!(state.enter("https://music.example/album/1"), None);
        assert_eq!(state.enter("daft punk"), None);
        assert_eq!(state.forget(), None);
        assert_eq!(state.watch(true), None);

        let asked = state.pair("192.168.1.20".to_owned(), "428113".to_owned());
        assert_eq!(
            asked,
            Some(Effect::PairWithMornye {
                address: "192.168.1.20".to_owned(),
                pin: "428113".to_owned(),
            })
        );
        assert_eq!(said(&state).as_deref(), Some("Pairing with Mornye\u{2026}"));
        assert_eq!(state.pair("other".to_owned(), "000000".to_owned()), None);

        state.pairing_ended(Ok(studio()));
        assert_eq!(state.paired(), Some(&studio()));
        assert_eq!((state.busy(), state.line()), (false, None));

        assert!(
            state
                .pair("elsewhere".to_owned(), "111111".to_owned())
                .is_some()
        );
        state.pairing_ended(Err("That is not the code Mornye shows.".to_owned()));
        assert_eq!(state.paired(), Some(&studio()));
        assert_eq!(
            state.line(),
            Some(("That is not the code Mornye shows.".to_owned(), true))
        );

        assert_eq!(state.forget(), Some(Effect::ForgetMornye));
        assert_eq!((state.paired(), state.line()), (None, None));
    }

    #[test]
    fn what_is_entered_is_a_link_for_mornye_or_a_search_one_at_a_time() {
        let mut state = paired();

        assert_eq!(state.enter("   "), None);
        assert_eq!(
            state.enter(" https://music.example/album/1 "),
            Some(Effect::QueueInMornye(
                "https://music.example/album/1".to_owned()
            ))
        );
        assert_eq!(
            said(&state).as_deref(),
            Some("Mornye is reading the link\u{2026}")
        );
        // Mornye is still reading the first.
        assert_eq!(state.enter("https://music.example/album/2"), None);
        assert_eq!(state.forget(), None);
        // It was not running: it is opened, then asked.
        state.opening();
        assert_eq!(said(&state).as_deref(), Some("Opening Mornye\u{2026}"));

        state.queued(Ok(12));
        // The rows of what was queued say so: nothing else does.
        assert_eq!(state.line(), None);

        assert_eq!(
            state.enter("spotify:track:4uLU6hMCjMI75M1A2tKUQC"),
            Some(Effect::QueueInMornye(
                "spotify:track:4uLU6hMCjMI75M1A2tKUQC".to_owned()
            ))
        );
        // What the last came to goes as the next is asked.
        assert_eq!(
            said(&state).as_deref(),
            Some("Mornye is reading the link\u{2026}")
        );
        state.queued(Err("Mornye: No extension handles this link".to_owned()));
        assert_eq!(
            state.line(),
            Some(("Mornye: No extension handles this link".to_owned(), true))
        );

        // Words, a title with a colon in it too, are searched for.
        for words in ["daft punk discovery", "Re: Stacks", "a:b c"] {
            assert_eq!(
                state.enter(words),
                Some(Effect::SearchForMornye(words.to_owned())),
            );
            state.searched(words.to_owned(), Ok(Vec::new()));
        }
        assert_eq!(
            said(&state).as_deref(),
            Some("Nothing found for \u{201c}a:b c\u{201d}.")
        );
    }

    #[test]
    fn a_found_track_is_fetched_by_what_the_catalog_calls_it() {
        let mut state = paired();
        assert!(state.enter("harder better").is_some());
        let tracks = vec![
            found("3135556", "Harder, Better, Faster, Stronger"),
            found("9", "Other"),
        ];
        state.searched("harder better".to_owned(), Ok(tracks.clone()));
        assert_eq!(state.found(), tracks);
        assert_eq!(state.line(), None);

        // Not one of them.
        assert_eq!(state.fetch("1"), None);
        assert_eq!(
            state.fetch("3135556"),
            Some(Effect::FetchInMornye(tracks[0].clone()))
        );
        assert_eq!(state.fetch("9"), None);
        state.queued(Ok(1));
        assert_eq!(state.line(), None);
        // What was found stays, to fetch another of.
        assert_eq!(state.found().len(), 2);

        // A search that failed leaves what the last one found.
        assert!(state.enter("else").is_some());
        state.searched(
            "else".to_owned(),
            Err("The catalog did not answer.".to_owned()),
        );
        assert_eq!(state.found().len(), 2);
        assert_eq!(
            state.line(),
            Some(("The catalog did not answer.".to_owned(), true))
        );
    }

    #[test]
    fn mornye_is_watched_while_the_tab_shows_and_what_leaves_its_queue_is_fetched() {
        let mut state = paired();
        assert_eq!(state.watch(false), None);
        // At once the first time, and one asking at a time.
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(Duration::ZERO)));
        assert_eq!(state.watch(true), None);

        state.watched(Ok(vec![
            download("gone", "Unfound", Stage::Failed, 0),
            download("a", "Aerodynamic", Stage::Downloading, 40),
            download("b", "Digital Love", Stage::Queued, 0),
        ]));
        let shown = |state: &State| -> Vec<(String, Stage)> {
            state
                .downloads()
                .iter()
                .map(|shown| (shown.download.id.clone(), shown.download.stage))
                .collect()
        };
        let ids =
            |state: &State| -> Vec<String> { shown(state).into_iter().map(|(id, _)| id).collect() };
        // The newest first; what had ended before is not this tab's.
        assert_eq!(ids(&state), ["b", "a"]);
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(WATCH_BUSY)));

        // Mornye takes what completes out of its queue: "a" is fetched.
        state.watched(Ok(vec![
            download("gone", "Unfound", Stage::Failed, 0),
            download("b", "Digital Love", Stage::Skipped, 0),
        ]));
        assert_eq!(
            shown(&state),
            [
                ("b".to_owned(), Stage::Skipped),
                ("a".to_owned(), Stage::Completed)
            ]
        );
        // Nothing is under way: Mornye is asked less often.
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(WATCH_IDLE)));

        // Something is queued while that asking waits: Mornye is asked at
        // once beside it, and by no third.
        assert!(state.enter("https://music.example/track/1").is_some());
        state.queued(Ok(1));
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(Duration::ZERO)));
        assert_eq!(state.watch(true), None);
        state.watched(Ok(vec![
            download("b", "Digital Love", Stage::Skipped, 0),
            download("c", "Voyager", Stage::Queued, 0),
        ]));
        assert_eq!(ids(&state), ["c", "b", "a"]);
        // The asking that waited is still out.
        assert_eq!(state.watch(true), None);
        // What was skipped is cleared there; what was fetched stays here.
        state.watched(Ok(vec![download("c", "Voyager", Stage::Downloading, 70)]));
        assert_eq!(ids(&state), ["c", "a"]);
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(WATCH_BUSY)));
        state.watched(Ok(Vec::new()));
        assert_eq!(
            shown(&state),
            [
                ("c".to_owned(), Stage::Completed),
                ("a".to_owned(), Stage::Completed)
            ]
        );
        // Nothing was queued: nothing asks at once.
        assert!(state.enter("https://music.example/nothing").is_some());
        state.queued(Ok(0));
        assert_eq!(
            state.line(),
            Some(("Mornye found nothing to queue.".to_owned(), true))
        );
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(WATCH_IDLE)));

        // It stopped answering: what it last told stays, and why is told.
        state.watched(Err("Nothing answers at 192.168.1.20:47710.".to_owned()));
        assert_eq!(ids(&state), ["c", "a"]);
        assert_eq!(
            state.silent(),
            Some("Nothing answers at 192.168.1.20:47710.")
        );
        assert_eq!(state.watch(true), Some(Effect::WatchMornye(WATCH_IDLE)));
        state.watched(Ok(Vec::new()));
        assert_eq!((state.silent(), ids(&state).len()), (None, 2));

        assert_eq!(state.open(), Some(Effect::OpenMornye));
        assert_eq!(said(&state).as_deref(), Some("Opening Mornye\u{2026}"));
        state.opened(Err("Mornye could not be opened from here.".to_owned()));
        assert_eq!(
            state.line(),
            Some(("Mornye could not be opened from here.".to_owned(), true))
        );
        assert!(state.open().is_some());
        state.opened(Ok(()));
        assert_eq!(state.line(), None);
    }

    #[test]
    fn a_download_that_ended_gets_the_librarys_track_called_the_same() {
        let track = |id: i64, title: &str, artist: Option<&str>| {
            let mut track = test_track(id, PathBuf::from(format!("/music/{id}.flac")), None);
            track.title = title.to_owned();
            track.artist = artist.map(str::to_owned);
            track
        };
        let mut state = paired();
        assert!(state.watch(true).is_some());
        state.watched(Ok(vec![
            download("a", "Aerodynamic", Stage::Downloading, 40),
            download("b", "Digital Love", Stage::Completed, 100),
        ]));
        // "b" had ended before the tab looked.
        state.watched(Ok(vec![
            download("a", " aerodynamic ", Stage::Completed, 100),
            download("c", "Voyager", Stage::Completed, 100),
            download("d", "Veridis Quo", Stage::Downloading, 10),
        ]));

        // Mornye's folder is not in the library yet.
        let other = vec![track(1, "Aerodynamic", Some("Somebody Else"))];
        state.match_tracks(&other);
        assert_eq!(state.fetched(), Vec::<i64>::new());
        // Nothing changed since: nothing is looked for.
        let library = vec![
            track(1, "Aerodynamic", Some("Somebody Else")),
            track(2, "Aerodynamic", Some("Daft Punk; Someone")),
            track(3, "Veridis Quo", Some("Daft Punk")),
            {
                let mut gone = track(4, "Voyager", Some("Daft Punk"));
                gone.present = false;
                gone
            },
        ];
        state.match_tracks(&library);
        assert_eq!(state.fetched(), Vec::<i64>::new());

        state.library_changed();
        state.match_tracks(&library);
        // What still downloads and what is not there have none.
        assert_eq!(state.fetched(), [2]);
        // The track stays its download's as Mornye tells them again.
        state.watched(Ok(vec![
            download("a", " aerodynamic ", Stage::Completed, 100),
            download("c", "Voyager", Stage::Completed, 100),
            download("d", "Veridis Quo", Stage::Finalizing, 100),
        ]));
        assert_eq!(state.fetched(), [2]);

        // A credit, whose artists the file has one by one.
        let mut credited = download("e", "Get Lucky", Stage::Completed, 100);
        credited.artist = "Daft Punk feat. Pharrell Williams".to_owned();
        let library = [
            track(5, "Get Lucky", Some("Somebody; Else")),
            track(6, "Get Lucky", Some("Pharrell Williams; Daft Punk")),
        ];
        assert_eq!(in_library(&library, &credited), Some(6));

        // Another Mornye's downloads are not this one's.
        state.pairing_ended(Ok(studio()));
        assert!(state.downloads().is_empty());
    }
}
