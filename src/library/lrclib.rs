//! The words of a song that has none, from LRCLIB (<https://lrclib.net>), a
//! library of lyrics anyone may ask and anyone may add to. Here is what it
//! is asked about a track, what its answer comes to, and what the database
//! keeps of the answers: that there was nothing, so that a song is not
//! asked about each time it plays, and words that found no place beside the
//! song. Asking is the app's (`crate::app::lyrics_lookup`), and only when
//! the user said it may.

use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use super::{lyrics, Track};

const ADDRESS: &str = "https://lrclib.net/api/get";
/// The lengths LRCLIB takes a question of, in seconds.
const LENGTHS: std::ops::RangeInclusive<u64> = 1..=3_600;
/// How far the length of the song LRCLIB answers with may be from the
/// track's: further off it is another recording, whose times are not the
/// track's.
const LENGTH_MARGIN_MS: f64 = 2_000.0;
/// The most of an answer that is read: lyrics are a few kilobytes.
const MOST_ANSWER: usize = 1 << 20;
/// How long LRCLIB is left alone when it says it is asked too much, and
/// not for how long.
const UNSAID_REST: Duration = Duration::from_secs(60);
/// The shortest and the longest it is left alone for, whatever it says.
const SHORTEST_REST: Duration = Duration::from_secs(5);
const LONGEST_REST: Duration = Duration::from_secs(24 * 60 * 60);
/// How long an answer without words holds: LRCLIB is added to, and is
/// asked again once this has passed.
const HOLDS_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// What LRCLIB is asked about a track: its title, artist (the first of
/// several), album and length, and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Question {
    query: String,
    duration_ms: u64,
}

impl Question {
    /// The question about `track`, or none when it cannot be told apart
    /// well enough to ask: without a title, an artist or a length.
    pub(crate) fn of(track: &Track) -> Option<Self> {
        let title = track.title.trim();
        let artist = track.artists().next()?;
        let duration_ms = track.duration_ms?;
        let seconds = (duration_ms + 500) / 1_000;
        if title.is_empty() || !LENGTHS.contains(&seconds) {
            return None;
        }
        let mut query = String::from("track_name=");
        encode(title, &mut query);
        query.push_str("&artist_name=");
        encode(artist, &mut query);
        let album = track.album.as_deref().map(str::trim);
        if let Some(album) = album.filter(|album| !album.is_empty()) {
            query.push_str("&album_name=");
            encode(album, &mut query);
        }
        query.push_str(&format!("&duration={seconds}"));
        Some(Self { query, duration_ms })
    }

    /// Where it is asked.
    pub(crate) fn url(&self) -> String {
        format!("{ADDRESS}?{}", self.query)
    }

    /// What LRCLIB's response comes to, received at `now`.
    pub(crate) fn answer(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
        now: DateTime<Utc>,
    ) -> Answer {
        match status {
            200 if body.len() > MOST_ANSWER => Answer::Failed("the answer is over 1 MiB".to_owned()),
            200 => match serde_json::from_slice(body) {
                Ok(record) => Answer::Found(self.read(&record)),
                Err(error) => Answer::Failed(error.to_string()),
            },
            // Not known, or a question it does not take: asked again as it
            // is, it would answer the same.
            400 | 404 => Answer::Found(Found::Nothing),
            429 | 503 => Answer::Later(
                retry_after
                    .and_then(|after| rest(after, now))
                    .unwrap_or(UNSAID_REST)
                    .clamp(SHORTEST_REST, LONGEST_REST),
            ),
            status => Answer::Failed(format!("HTTP {status}")),
        }
    }

    /// What `record` has for the track: its timed words, else its plain
    /// ones.
    fn read(&self, record: &Value) -> Found {
        let near = record["duration"].as_f64().is_some_and(|seconds| {
            (seconds * 1_000.0 - self.duration_ms as f64).abs() <= LENGTH_MARGIN_MS
        });
        if !near {
            return Found::Nothing;
        }
        let words = ["syncedLyrics", "plainLyrics"]
            .into_iter()
            .filter_map(|field| record[field].as_str())
            .map(clean)
            .find(|words| lyrics::parse(words).is_some());
        match words {
            Some(words) => Found::Words(words),
            None if record["instrumental"].as_bool() == Some(true) => Found::Instrumental,
            None => Found::Nothing,
        }
    }
}

/// What came of asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Found(Found),
    /// It is asked too much: nothing more is to be asked for this long.
    Later(Duration),
    /// There was no answer to go by: why.
    Failed(String),
}

/// What LRCLIB has for a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Nothing,
    /// It is known, and has no words.
    Instrumental,
    /// The words, as an `.lrc` file holds them.
    Words(String),
}

/// An answer that is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lookup {
    /// When it was asked for, in milliseconds since 1970.
    asked_at: i64,
    /// What was asked: a track whose tags were put right since is another
    /// question. Empty for what an `.lrc` says, which was not asked.
    query: String,
    pub(crate) found: Found,
}

impl Lookup {
    pub(crate) fn new(question: Question, found: Found, now_ms: i64) -> Self {
        Self {
            asked_at: now_ms,
            query: question.query,
            found,
        }
    }

    /// What an `.lrc` that is beside the track says.
    pub(crate) fn beside(words: String) -> Self {
        Self {
            asked_at: 0,
            query: String::new(),
            found: Found::Words(words),
        }
    }

    /// Whether what was found is of a track that `question` is about now:
    /// found for other tags, it is another song's. What an `.lrc` beside the
    /// track says is the track's, whatever its tags.
    pub(crate) fn is_of(&self, question: Option<&Question>) -> bool {
        self.query.is_empty() || question.is_some_and(|question| self.query == question.query)
    }

    /// Whether it is recent enough that the same is not asked again.
    pub(crate) fn holds(&self, now_ms: i64) -> bool {
        now_ms.abs_diff(self.asked_at) < HOLDS_MS
    }
}

/// Keeps `lookup` as the last answer about the track, a track of the
/// database.
pub(super) fn keep(connection: &Connection, track: i64, lookup: &Lookup) -> rusqlite::Result<()> {
    let words = match &lookup.found {
        Found::Words(words) => Some(words),
        Found::Nothing | Found::Instrumental => None,
    };
    connection.execute(
        "INSERT OR REPLACE INTO lyrics_lookups (track_id, asked_at, query, instrumental, words)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            track,
            lookup.asked_at,
            lookup.query,
            lookup.found == Found::Instrumental,
            words
        ],
    )?;
    Ok(())
}

/// The last answer about the track that was kept.
pub(super) fn kept(connection: &Connection, track: i64) -> rusqlite::Result<Option<Lookup>> {
    connection
        .query_row(
            "SELECT asked_at, query, instrumental, words FROM lyrics_lookups WHERE track_id = ?1",
            [track],
            |row| {
                let found = match row.get::<_, Option<String>>(3)? {
                    Some(words) => Found::Words(words),
                    None if row.get(2)? => Found::Instrumental,
                    None => Found::Nothing,
                };
                Ok(Lookup {
                    asked_at: row.get(0)?,
                    query: row.get(1)?,
                    found,
                })
            },
        )
        .optional()
}

/// How long a `Retry-After` says to wait: seconds, or until a date.
fn rest(after: &str, now: DateTime<Utc>) -> Option<Duration> {
    let after = after.trim();
    if let Ok(seconds) = after.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let until = DateTime::parse_from_rfc2822(after).ok()?;
    Some((until.to_utc() - now).to_std().unwrap_or_default())
}

/// Words anyone may have written, without the characters that are no part
/// of a text, and with line feeds alone.
fn clean(words: &str) -> String {
    let kept = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    words.trim_end().chars().filter(kept).chain(['\n']).collect()
}

/// Writes `value` behind `query` as a value of a URL's query.
fn encode(value: &str, query: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            query.push(char::from(byte));
        } else {
            query.push('%');
            query.push(char::from(HEX[usize::from(byte >> 4)]));
            query.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::library::test_track;

    const NOW: DateTime<Utc> = DateTime::UNIX_EPOCH;

    /// A track of 3:53.4.
    fn track() -> Track {
        let path = PathBuf::from("/home/ada/Music/secret folder/song.flac");
        let mut track = test_track(1, path, Some("Baldur's Gate 3 (OST)"));
        track.title = "I Want to Live & Björk".to_owned();
        track.artist = Some("Borislav Slavov".to_owned());
        track.duration_ms = Some(233_400);
        track
    }

    fn answer(status: u16, body: &str) -> Answer {
        let question = Question::of(&track()).unwrap();
        question.answer(status, None, body.as_bytes(), NOW)
    }

    /// A record as LRCLIB sends one.
    fn record(duration: &str, instrumental: bool, plain: &str, synced: &str) -> String {
        format!(
            r#"{{"id":3396226,"name":"I Want to Live","trackName":"I Want to Live",
                "artistName":"Borislav Slavov","albumName":"Baldur's Gate 3","duration":{duration},
                "instrumental":{instrumental},"hasWordSync":false,"plainLyrics":{plain},
                "syncedLyrics":{synced},"lyricsfile":"version: '1.0'\n"}}"#
        )
    }

    #[test]
    fn a_question_holds_the_title_artist_album_and_length_and_nothing_else() {
        let mut track = track();
        assert_eq!(
            Question::of(&track).unwrap().url(),
            "https://lrclib.net/api/get?track_name=I%20Want%20to%20Live%20%26%20Bj%C3%B6rk\
             &artist_name=Borislav%20Slavov&album_name=Baldur%27s%20Gate%203%20%28OST%29\
             &duration=233"
        );
        track.album = Some("  ".to_owned());
        assert!(!Question::of(&track).unwrap().url().contains("album_name"));
        // Of several artists, the first.
        track.artist = Some("Björk; Sigur Rós".to_owned());
        assert!(Question::of(&track).unwrap().url().contains("artist_name=Bj%C3%B6rk&duration"));
    }

    #[test]
    fn a_track_that_cannot_be_told_apart_is_not_asked_about() {
        let without = |change: fn(&mut Track)| {
            let mut track = track();
            change(&mut track);
            Question::of(&track)
        };
        assert!(without(|_| {}).is_some());
        assert_eq!(without(|track| track.title = " ".to_owned()), None);
        assert_eq!(without(|track| track.artist = None), None);
        assert_eq!(without(|track| track.artist = Some(String::new())), None);
        assert_eq!(without(|track| track.duration_ms = None), None);
        assert_eq!(without(|track| track.duration_ms = Some(300)), None);
        assert_eq!(without(|track| track.duration_ms = Some(3_601_000)), None);
    }

    #[test]
    fn timed_words_are_taken_before_plain_ones_and_plain_ones_when_there_are_no_others() {
        let plain = r#""I feel your breath\nUpon my neck\n""#;
        let synced = r#""[00:17.12] I feel your breath\r\n[00:20.00] Upon\u0000 my neck\n""#;
        assert_eq!(
            answer(200, &record("233", false, plain, synced)),
            Answer::Found(Found::Words(
                "[00:17.12] I feel your breath\n[00:20.00] Upon my neck\n".to_owned()
            ))
        );
        for none in ["null", r#""""#, r#"" \n""#] {
            assert_eq!(
                answer(200, &record("233.0", false, plain, none)),
                Answer::Found(Found::Words("I feel your breath\nUpon my neck\n".to_owned()))
            );
        }
    }

    #[test]
    fn an_instrumental_song_is_told_from_one_that_is_not_known() {
        assert_eq!(
            answer(200, &record("233", true, "null", "null")),
            Answer::Found(Found::Instrumental)
        );
        assert_eq!(
            answer(200, &record("233", false, "null", "null")),
            Answer::Found(Found::Nothing)
        );
        let unknown = r#"{"message":"Failed to find specified track","name":"TrackNotFound","statusCode":404}"#;
        assert_eq!(answer(404, unknown), Answer::Found(Found::Nothing));
    }

    #[test]
    fn a_recording_more_than_two_seconds_longer_or_shorter_is_not_the_track() {
        let found = |duration| answer(200, &record(duration, false, r#""Words""#, "null"));
        let words = Answer::Found(Found::Words("Words\n".to_owned()));
        assert_eq!(found("231.4"), words);
        assert_eq!(found("235.4"), words);
        assert_eq!(found("231.3"), Answer::Found(Found::Nothing));
        assert_eq!(found("235.5"), Answer::Found(Found::Nothing));
        assert_eq!(found("null"), Answer::Found(Found::Nothing));
    }

    #[test]
    fn a_limit_says_how_long_to_wait_in_seconds_or_until_a_date() {
        let question = Question::of(&track()).unwrap();
        // A refusal at the network's edge need not be JSON.
        let limited = |status, after| question.answer(status, after, b"<html>", NOW);
        let later = |seconds| Answer::Later(Duration::from_secs(seconds));
        assert_eq!(limited(429, Some("17")), later(17));
        assert_eq!(limited(503, Some("1")), later(5));
        assert_eq!(limited(429, Some("Thu, 01 Jan 1970 00:02:00 GMT")), later(120));
        assert_eq!(limited(429, Some("Wed, 31 Dec 1969 23:00:00 GMT")), later(5));
        assert_eq!(limited(429, Some("0")), later(5));
        assert_eq!(limited(429, None), later(60));
        assert_eq!(limited(429, Some("soon")), later(60));
        assert_eq!(limited(429, Some("18446744073709551615")), later(86_400));
    }

    #[test]
    fn what_is_no_answer_is_a_failure_and_not_that_there_are_no_lyrics() {
        for (status, body) in [(500, "{}"), (302, ""), (403, ""), (200, "<html>sign in</html>")] {
            assert!(
                matches!(answer(status, body), Answer::Failed(_)),
                "{status} {body}"
            );
        }
        let huge = format!("\"{}\"", "a".repeat(MOST_ANSWER));
        assert!(matches!(answer(200, &huge), Answer::Failed(_)));
    }

    #[test]
    fn an_answer_holds_for_a_week_and_only_for_the_tags_it_was_asked_with() {
        let mut track = track();
        let asked = Question::of(&track).unwrap();
        let lookup = Lookup::new(asked.clone(), Found::Nothing, 1_000);
        let week = 7 * 24 * 60 * 60 * 1_000;
        assert!(lookup.holds(1_000) && lookup.holds(week));
        assert!(!lookup.holds(1_000 + week));
        assert!(lookup.is_of(Some(&asked)));
        track.title = "I Want to Live".to_owned();
        let other = Question::of(&track);
        assert!(!lookup.is_of(other.as_ref()) && !lookup.is_of(None));
        let beside = Lookup::beside("Words".to_owned());
        assert!(beside.is_of(other.as_ref()) && beside.is_of(None));
    }
}
