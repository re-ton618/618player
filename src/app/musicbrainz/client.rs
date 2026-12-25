//! Asking MusicBrainz and the Cover Art Archive, at the pace MusicBrainz
//! asks for: at most one question a second for the whole app, and fewer
//! while it says it is busy.

use std::cell::Cell;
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
/// How often a question is asked that MusicBrainz is too busy for. It says
/// so of every other question at times, and to come back in a second.
const MOST_TRIES: u32 = 8;
/// The longest a turn is waited for while the user looks on: beyond that it
/// is said that MusicBrainz is too busy.
const LONGEST_REST: Duration = Duration::from_secs(60);

const TOO_BUSY: &str = "it is too busy just now";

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

/// How long to wait after the `tries`th time MusicBrainz was too busy: as
/// long as it says, and a second longer each time.
fn patience(tries: u32, said: Option<Duration>) -> Duration {
    /// No longer than a day, whatever it says.
    const MOST: Duration = Duration::from_secs(24 * 60 * 60);

    let ours = Duration::from_secs(u64::from(tries) + 1);
    said.map_or(ours, |said| said.clamp(ours, MOST))
}

/// Asks MusicBrainz, once it is this question's turn: the releases it
/// answers with, or why it did not. `busy` is told when it has to be asked
/// again. None once nobody `wants` the answer any more: what was not asked
/// by then is not.
pub(super) async fn ask(
    question: Question,
    wanted: impl Fn() -> bool,
    busy: impl Fn(),
) -> Option<Result<Vec<Release>, String>> {
    let mut tries = 0;
    loop {
        while let Err(left) = pace(|pace| pace.take(Instant::now())) {
            if left > LONGEST_REST {
                return Some(Err(TOO_BUSY.to_owned()));
            }
            timer(left).await;
            if !wanted() {
                return None;
            }
        }
        let response = web::get(question.url(), USER_AGENT, false).await;
        pace(|pace| pace.rest(Instant::now(), SPACING));
        let response = match response {
            Ok(response) => response,
            Err(error) => return Some(Err(error)),
        };
        if !matches!(response.status(), 429 | 503) {
            let read = move || question.answer(response.status(), &response.body);
            let answer = blocking(read).await;
            return Some(answer.unwrap_or_else(|error| Err(error.to_string())));
        }
        tries += 1;
        let said = response.header("Retry-After");
        let said = said.and_then(|said| retry_after(said, chrono::Utc::now()));
        let after = patience(tries, said);
        // What it asks for holds for every question, this one's or not.
        pace(|pace| pace.rest(Instant::now(), after));
        if tries == MOST_TRIES || after > LONGEST_REST {
            return Some(Err(TOO_BUSY.to_owned()));
        }
        if !wanted() {
            return None;
        }
        busy();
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
    let get = |side| {
        // The archive keeps its pictures at another address (archive.org).
        web::get(cover::url(&release, side), USER_AGENT, true)
    };
    find_cover_with(get, paths, wanted).await
}

/// [`find_cover`], with the asking for one of a size given.
async fn find_cover_with<A: Future<Output = Result<impl Into<Answered>, String>>>(
    get: impl Fn(u32) -> A,
    paths: Vec<PathBuf>,
    wanted: impl Fn() -> bool,
) -> Option<Result<Option<Found>, String>> {
    for side in cover::SIDES {
        if !wanted() {
            return None;
        }
        let Answered { status, body } = match get(side).await {
            Ok(answer) => answer.into(),
            Err(error) => return Some(Err(error)),
        };
        match status {
            200 if !wanted() => return None,
            200 => {
                let found = blocking(move || cover::compare(body, &paths)).await;
                let found = found.unwrap_or_else(|error| Err(error.to_string()));
                return Some(found.map(Some));
            }
            404 => {}
            status => return Some(Err(format!("HTTP {status}"))),
        }
    }
    Some(Ok(None))
}

/// What is read of a response.
struct Answered {
    status: u16,
    body: Vec<u8>,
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
    fn a_busy_server_is_left_alone_as_long_as_it_says_and_longer_each_time() {
        let seconds = Duration::from_secs;
        assert_eq!(patience(1, Some(seconds(1))), seconds(2));
        assert_eq!(patience(1, Some(seconds(9))), seconds(9));
        let waits: Vec<_> = (1..MOST_TRIES).map(|tries| patience(tries, None)).collect();
        assert_eq!(waits, [2, 3, 4, 5, 6, 7, 8].map(seconds));
        assert_eq!(patience(1, Some(seconds(3_600))), seconds(3_600));
        // No clock goes as far as this.
        let forever = patience(1, Some(seconds(u64::MAX)));
        assert_eq!(forever, seconds(86_400));
        let mut pace = Pace::default();
        pace.rest(Instant::now(), forever);
        assert!(pace.take(Instant::now()).is_err());
    }

    #[test]
    fn a_question_that_would_wait_too_long_is_said_to_at_once() {
        pace(|pace| pace.rest(Instant::now(), Duration::from_secs(3_600)));
        let question = Question::Release(String::new());
        let asked = ask(question, || true, || panic!("it is not asked again"));
        assert_eq!(now(asked), Some(Err(TOO_BUSY.to_owned())));
    }

    #[test]
    fn a_cover_nobody_waits_for_is_not_asked_for_in_another_size() {
        let sides = Cell::new(0);
        let none = |_| {
            sides.set(sides.get() + 1);
            std::future::ready(Ok(Answered {
                status: 404,
                body: Vec::new(),
            }))
        };
        assert_eq!(now(find_cover_with(none, Vec::new(), || true)), Some(Ok(None)));
        assert_eq!(sides.take(), 2);
        // Closed while the first is on its way, and one that comes late.
        assert_eq!(now(find_cover_with(none, Vec::new(), || sides.get() == 0)), None);
        assert_eq!(sides.take(), 1);
        let late = |_| {
            sides.set(1);
            std::future::ready(Ok(Answered {
                status: 200,
                body: Vec::new(),
            }))
        };
        assert_eq!(now(find_cover_with(late, Vec::new(), || sides.get() == 0)), None);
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
