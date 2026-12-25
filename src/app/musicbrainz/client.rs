//! Asking MusicBrainz and the Cover Art Archive, at the pace MusicBrainz
//! asks for: at most one question a second for the whole app, and fewer
//! while it says it is busy. It is that often, for everyone and most of all
//! for searches, so a question is asked again for as long as two minutes
//! while somebody looks on. What was answered is kept while the app runs.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nsh_core::prelude::*;

use crate::library::musicbrainz::cover::{self, Found};
use crate::library::musicbrainz::{Question, Release};
use crate::library::web::retry_after;
use crate::platform::web;

/// Who asks, written as MusicBrainz wants to be told.
const USER_AGENT: &str = concat!(
    "618player/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/re-ton618/618player )"
);
/// The least time from one question, and from its answer, to the next: a
/// second, and a little for the clocks and the way there.
const SPACING: Duration = Duration::from_millis(1_100);
/// How long a question is asked again that MusicBrainz is too busy for.
const PATIENCE: Duration = Duration::from_secs(120);
/// The longest it is left alone: a day, whatever it says.
const MOST_REST: Duration = Duration::from_secs(24 * 60 * 60);
/// The answers that are kept, some ten kilobytes each, and the covers, some
/// hundred.
const MOST_ANSWERS: usize = 500;
const MOST_COVERS: usize = 20;

/// Said as it is, where MusicBrainz was too busy all along.
pub(super) const OVERLOADED: &str = "MusicBrainz did not answer in two minutes. That is on its \
                                     side: try again later.";

/// When the next question may be asked.
#[derive(Debug, Clone, Copy, Default)]
struct Pace {
    free_at: Option<Instant>,
}

impl Pace {
    /// Takes the turn at `now`; or tells how long it is until there is one.
    fn take(&mut self, now: Instant) -> Result<(), Duration> {
        match self.free_at {
            Some(at) if at > now => Err(at - now),
            _ => {
                self.free_at = Some(now + SPACING);
                Ok(())
            }
        }
    }

    /// Nothing is asked for this long from `now`.
    fn rest(&mut self, now: Instant, after: Duration) {
        let at = now + after;
        if self.free_at.is_none_or(|free| free < at) {
            self.free_at = Some(at);
        }
    }
}

thread_local! {
    /// The one pace of the app: whoever asks, asks on the UI thread.
    static PACE: Cell<Pace> = const { Cell::new(Pace { free_at: None }) };
}

fn pace<T>(with: impl FnOnce(&mut Pace) -> T) -> T {
    let mut pace = PACE.get();
    let done = with(&mut pace);
    PACE.set(pace);
    done
}

thread_local! {
    /// What was answered, by where it was asked, until there are
    /// too many. Not that nothing was found, which somebody may add there meanwhile.
    static ANSWERS: RefCell<HashMap<String, Vec<Release>>> = RefCell::default();
    /// The pictures of the archive's covers, by the release; none of one
    /// that has none.
    static COVERS: RefCell<VecDeque<(String, Option<Vec<u8>>)>> = RefCell::default();
}

fn keep(url: String, releases: &[Release]) {
    if releases.is_empty() {
        return;
    }
    ANSWERS.with_borrow_mut(|answers| {
        if answers.len() >= MOST_ANSWERS {
            answers.clear();
        }
        answers.insert(url, releases.to_vec());
    });
}

/// Whether a question that ended so is one MusicBrainz is too busy for: it
/// says so, or what stands before it does, or it leaves it unanswered.
fn too_busy(ended: Result<u16, &str>) -> bool {
    matches!(ended, Ok(429 | 502..=504) | Err(web::NO_ANSWER))
}

/// How long to wait after the `tries`th time MusicBrainz was too busy, when
/// it `said` how long, and was asked for `waited` by now; or why it is not
/// asked again. The first times as soon as it allows: it is free again
/// from one moment to the next.
fn patience(tries: u32, said: Option<Duration>, waited: Duration) -> Result<Duration, String> {
    const AT_ONCE: u32 = 4;

    let ours = match tries {
        ..=AT_ONCE => SPACING,
        // Three to five seconds, so that not everyone who waits comes back
        // together.
        tries => Duration::from_secs(3 + u64::from(tries % 3)),
    };
    let after = said.unwrap_or(ours).clamp(ours, MOST_REST);
    outlasts(after, waited).map(|()| after)
}

/// Whether it is worth to wait for `after` more, having `waited`; or why not.
fn outlasts(after: Duration, waited: Duration) -> Result<(), String> {
    if after > PATIENCE {
        let minutes = after.as_secs().div_ceil(60);
        return Err(format!("it asks to be left alone for {minutes} minutes"));
    }
    if waited + after > PATIENCE {
        return Err(OVERLOADED.to_owned());
    }
    Ok(())
}

/// Asks MusicBrainz, once it is this question's turn: the releases it
/// answers with, or why it did not. `busy` is told when it has to be asked
/// again, and for how long it was by then. None once nobody `wants` the
/// answer any more: what was not asked by then is not.
pub(super) async fn ask(
    question: Question,
    wanted: impl Fn() -> bool,
    busy: impl Fn(Duration),
) -> Option<Result<Vec<Release>, String>> {
    let url = question.url();
    if let Some(known) = ANSWERS.with_borrow(|answers| answers.get(&url).cloned()) {
        return Some(Ok(known));
    }
    let started = Instant::now();
    let mut tries = 0;
    loop {
        while let Err(left) = pace(|pace| pace.take(Instant::now())) {
            if let Err(why) = outlasts(left, started.elapsed()) {
                return Some(Err(why));
            }
            timer(left).await;
            if !wanted() {
                return None;
            }
        }
        let response = web::get(url.clone(), USER_AGENT, false).await;
        pace(|pace| pace.rest(Instant::now(), SPACING));
        let status = response.as_ref().map(HttpResponse::status);
        if !too_busy(status.map_err(String::as_str)) {
            let response = match response {
                Ok(response) => response,
                Err(error) => return Some(Err(error)),
            };
            let read = move || question.answer(response.status(), &response.body);
            let answer = blocking(read).await;
            let answer = answer.unwrap_or_else(|error| Err(error.to_string()));
            if let Ok(releases) = &answer {
                keep(url, releases);
            }
            return Some(answer);
        }
        tries += 1;
        let said = response.as_ref().ok().and_then(|response| response.header("Retry-After"));
        let said = said.and_then(|said| retry_after(said, chrono::Utc::now()));
        let after = patience(tries, said, started.elapsed());
        // What it asks for holds for every question, this one's or not.
        let rest = after.as_ref().copied().unwrap_or(said.unwrap_or(SPACING));
        pace(|pace| pace.rest(Instant::now(), rest.min(MOST_REST)));
        if let Err(why) = after {
            return Some(Err(why));
        }
        if !wanted() {
            return None;
        }
        busy(started.elapsed());
    }
}

/// The front cover of `release`, beside those of the files at `paths`;
/// none when the archive has none. None at all once nobody `wants` it: the
/// next size is not asked for then, nor any file read.
pub(super) async fn find_cover(
    release: String,
    paths: Vec<PathBuf>,
    wanted: impl Fn() -> bool,
) -> Option<Result<Option<Found>, String>> {
    let known = COVERS.with_borrow(|covers| {
        covers.iter().find(|(of, _)| *of == release).map(|(_, picture)| picture.clone())
    });
    let get = async |side| {
        if let Some(picture) = &known {
            return Ok(Answered::kept(picture.clone()));
        }
        // The archive keeps its pictures at another address (archive.org).
        web::get(cover::url(&release, side), USER_AGENT, true).await.map(Answered::from)
    };
    let picture = |picture: Option<&[u8]>| {
        if known.is_none() {
            COVERS.with_borrow_mut(|covers| {
                covers.truncate(MOST_COVERS - 1);
                covers.push_front((release.clone(), picture.map(<[u8]>::to_vec)));
            });
        }
    };
    find_cover_with(get, paths, wanted, picture).await
}

/// [`find_cover`], with the asking for one of a size given, and who is told
/// the picture there is, or that there is none.
async fn find_cover_with(
    get: impl AsyncFn(u32) -> Result<Answered, String>,
    paths: Vec<PathBuf>,
    wanted: impl Fn() -> bool,
    picture: impl Fn(Option<&[u8]>),
) -> Option<Result<Option<Found>, String>> {
    for side in cover::SIDES {
        if !wanted() {
            return None;
        }
        let Answered { status, body } = match get(side).await {
            Ok(answer) => answer,
            Err(error) => return Some(Err(error)),
        };
        match status {
            200 if !wanted() => return None,
            200 => {
                picture(Some(&body));
                let found = blocking(move || cover::compare(body, &paths)).await;
                let found = found.unwrap_or_else(|error| Err(error.to_string()));
                return Some(found.map(Some));
            }
            404 => {}
            status => return Some(Err(format!("HTTP {status}"))),
        }
    }
    picture(None);
    Some(Ok(None))
}

/// What is read of a response.
struct Answered {
    status: u16,
    body: Vec<u8>,
}

impl Answered {
    fn kept(picture: Option<Vec<u8>>) -> Self {
        Self {
            status: if picture.is_some() { 200 } else { 404 },
            body: picture.unwrap_or_default(),
        }
    }
}

impl From<HttpResponse> for Answered {
    fn from(response: HttpResponse) -> Self {
        Self {
            status: response.status(),
            body: response.body,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_question_a_second_goes_out_whoever_asks() {
        let start = Instant::now();
        let mut pace = Pace::default();
        assert_eq!(pace.take(start), Ok(()));
        assert_eq!(pace.take(start), Err(SPACING));
        assert!(SPACING > Duration::from_secs(1));
        let second = start + Duration::from_secs(1);
        assert_eq!(pace.take(second), Err(SPACING - Duration::from_secs(1)));
        assert_eq!(pace.take(start + SPACING), Ok(()));
        // An answer that took long is followed by a rest too, and a longer
        // rest is not cut short by a shorter one.
        let answered = start + SPACING + Duration::from_secs(5);
        pace.rest(answered, Duration::from_secs(20));
        pace.rest(answered, SPACING);
        assert_eq!(pace.take(answered), Err(Duration::from_secs(20)));
        assert_eq!(pace.take(answered + Duration::from_secs(20)), Ok(()));
    }

    #[test]
    fn a_busy_server_is_asked_again_as_soon_as_it_says_then_slower_and_for_two_minutes() {
        let seconds = Duration::from_secs;
        assert_eq!(patience(1, Some(seconds(1)), seconds(0)), Ok(SPACING));
        assert_eq!(patience(1, Some(seconds(9)), seconds(0)), Ok(seconds(9)));
        assert_eq!(patience(9, Some(seconds(30)), seconds(0)), Ok(seconds(30)));
        // As it is most of the time: "in a second", and still too busy.
        let (mut waited, mut waits) = (Duration::ZERO, Vec::new());
        let ends = loop {
            match patience(waits.len() as u32 + 1, Some(seconds(1)), waited) {
                Ok(after) => {
                    waited += after;
                    waits.push(after);
                }
                Err(why) => break why,
            }
        };
        assert_eq!(ends, OVERLOADED);
        assert!(waited > seconds(110) && waited <= PATIENCE, "{waited:?}");
        assert!(waits[..4].iter().all(|wait| *wait == SPACING));
        assert!(waits[4..].iter().all(|wait| (seconds(3)..=seconds(5)).contains(wait)));
        // No clock goes as far as this.
        let forever = patience(1, Some(seconds(u64::MAX)), seconds(0));
        assert_eq!(forever, Err("it asks to be left alone for 1440 minutes".to_owned()));
        let mut pace = Pace::default();
        pace.rest(Instant::now(), MOST_REST);
        assert!(pace.take(Instant::now()).is_err());
    }

    #[test]
    fn a_server_that_does_not_answer_is_as_busy_as_one_that_says_so() {
        for ended in [Ok(503), Ok(502), Ok(504), Ok(429), Err(web::NO_ANSWER)] {
            assert!(too_busy(ended), "{ended:?}");
        }
        for ended in [Ok(200), Ok(301), Ok(404), Ok(500), Err("offline")] {
            assert!(!too_busy(ended), "{ended:?}");
        }
    }

    #[test]
    fn a_question_that_would_wait_too_long_is_said_to_at_once() {
        pace(|pace| pace.rest(Instant::now(), Duration::from_secs(3_600)));
        let question = Question::Release(String::new());
        let asked = ask(question, || true, |_| panic!("it is not asked again"));
        let said = now(asked).unwrap().unwrap_err();
        assert_eq!(said, "it asks to be left alone for 60 minutes");
    }

    #[test]
    fn what_was_answered_is_not_asked_for_again() {
        use crate::library::musicbrainz::answers::{DISCOVERY_CD, whole};

        let question = |id: &str| Question::Release(id.to_owned());
        // Nothing can be asked: whatever is answered was kept.
        pace(|pace| pace.rest(Instant::now(), Duration::from_secs(3_600)));
        let ask = |id| now(ask(question(id), || true, |_| {})).unwrap();
        keep(question("a").url(), &[whole(DISCOVERY_CD)]);
        assert_eq!(ask("a"), Ok(vec![whole(DISCOVERY_CD)]));
        // That there is nothing may be otherwise the next time.
        keep(question("b").url(), &[]);
        assert!(ask("b").is_err());

        // A release that has no cover has none the next time.
        COVERS.with_borrow_mut(|covers| covers.push_front(("a".to_owned(), None)));
        assert_eq!(now(find_cover("a".to_owned(), Vec::new(), || true)), Some(Ok(None)));
    }

    #[test]
    fn a_cover_nobody_waits_for_is_not_asked_for_in_another_size() {
        let sides = Cell::new(0);
        let none = async |_| {
            sides.set(sides.get() + 1);
            Ok(Answered::kept(None))
        };
        let picture = |_: Option<&[u8]>| {};
        assert_eq!(now(find_cover_with(none, Vec::new(), || true, picture)), Some(Ok(None)));
        assert_eq!(sides.take(), 2);
        // Closed while the first is on its way, and one that comes late.
        assert_eq!(now(find_cover_with(none, Vec::new(), || sides.get() == 0, picture)), None);
        assert_eq!(sides.take(), 1);
        let late = async |_| {
            sides.set(1);
            Ok(Answered::kept(Some(Vec::new())))
        };
        assert_eq!(now(find_cover_with(late, Vec::new(), || sides.get() == 0, picture)), None);
    }

    /// What `future` comes to, which waits for nothing.
    fn now<T>(future: impl Future<Output = T>) -> T {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(done) => done,
            std::task::Poll::Pending => panic!("it waits"),
        }
    }

    #[test]
    fn it_says_who_asks_and_where_they_are_found() {
        assert!(USER_AGENT.starts_with("618player/"));
        assert!(USER_AGENT.ends_with(" ( https://github.com/re-ton618/618player )"));
    }
}
