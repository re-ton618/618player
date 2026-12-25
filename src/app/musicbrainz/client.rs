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
/// The longest that is waited for it to be less busy, while the user
/// looks on.
const LONGEST_REST: Duration = Duration::from_secs(60);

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
    let ours = Duration::from_secs(u64::from(tries) + 1);
    said.map_or(ours, |said| said.max(ours))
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
            return Some(question.answer(response.status(), &response.body));
        }
        tries += 1;
        let said = response.header("Retry-After");
        let said = said.and_then(|said| retry_after(said, chrono::Utc::now()));
        let after = patience(tries, said);
        // What it asks for holds for every question, this one's or not.
        pace(|pace| pace.rest(Instant::now(), after));
        if tries == MOST_TRIES || after > LONGEST_REST {
            return Some(Err("it is too busy just now".to_owned()));
        }
        if !wanted() {
            return None;
        }
        busy();
    }
}

/// The front cover of `release`, beside those of the files at `paths`;
/// none when the archive has none.
pub(super) async fn find_cover(
    release: String,
    paths: Vec<PathBuf>,
) -> Result<Option<Found>, String> {
    for side in cover::SIDES {
        // The archive keeps its pictures at another address (archive.org).
        let response = web::get(cover::url(&release, side), USER_AGENT, true).await?;
        match response.status() {
            200 => {
                let bytes = response.body;
                let found = blocking(move || cover::compare(bytes, &paths)).await;
                return found.map_err(|error| error.to_string())?.map(Some);
            }
            404 => {}
            status => return Err(format!("HTTP {status}")),
        }
    }
    Ok(None)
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
    }

    #[test]
    fn it_says_who_asks_and_where_they_are_found() {
        assert!(USER_AGENT.starts_with("618player/"));
        assert!(USER_AGENT.ends_with(" ( https://github.com/re-ton618/618player )"));
    }
}
