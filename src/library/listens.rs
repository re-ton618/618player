//! What was listened to, and when: one row a listen, kept in the library
//! database. A listen is one stretch of one track, from where it was
//! started to where it was left; what of it was heard is only what played
//! (pauses, seeks and jumps add nothing).
//!
//! The row is written while the listen is under way, so that a crash loses
//! a few seconds of it at most, and once more when it ends, saying how.

use std::borrow::Cow;
use std::io::{self, Write};

use chrono::{DateTime, Local, NaiveDateTime};

use super::Track;

/// A moment, as the clock on the wall said it where it was: UTC, and the
/// offset of the time zone then. Days and hours are of the place a listen
/// was heard in, whatever zone the stats are read in later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Moment {
    pub(crate) utc_ms: i64,
    /// Minutes east of UTC.
    pub(crate) offset_min: i32,
}

impl Moment {
    pub(crate) fn now() -> Self {
        let now = Local::now();
        Self {
            utc_ms: now.timestamp_millis(),
            offset_min: now.offset().local_minus_utc() / 60,
        }
    }

    /// `ms` before this.
    pub(crate) fn earlier(self, ms: u64) -> Self {
        Self {
            utc_ms: self
                .utc_ms
                .saturating_sub(i64::try_from(ms).unwrap_or(i64::MAX)),
            ..self
        }
    }

    /// Milliseconds since 1970 on the wall clock where it was.
    pub(crate) fn local_ms(self) -> i64 {
        self.utc_ms
            .saturating_add(i64::from(self.offset_min) * 60_000)
    }

    /// The date and time on the wall clock where it was.
    pub(crate) fn local(self) -> NaiveDateTime {
        DateTime::from_timestamp_millis(self.local_ms())
            .unwrap_or_default()
            .naive_utc()
    }
}

/// How a listen ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListenEnd {
    /// The track played to its end.
    Finished,
    /// The user went on to another track before it ended.
    Skipped,
    /// Playback stopped, or the app closed, with the track under way.
    Stopped,
}

impl ListenEnd {
    pub(super) fn code(self) -> i64 {
        match self {
            Self::Finished => 1,
            Self::Skipped => 2,
            Self::Stopped => 3,
        }
    }

    pub(super) fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Finished),
            2 => Some(Self::Skipped),
            3 => Some(Self::Stopped),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Skipped => "skipped",
            Self::Stopped => "stopped",
        }
    }
}

/// One listen as the app tells it: again and again while it is under way,
/// each time with more heard, and last with how it ended. The track and
/// the moment it started name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listen {
    pub(crate) track_id: i64,
    pub(crate) started: Moment,
    pub(crate) heard_ms: u64,
    /// Enough of it was heard to count as a play of the track.
    pub(crate) counted: bool,
    /// None while it is under way.
    pub(crate) end: Option<ListenEnd>,
}

impl Listen {
    /// It was left before it counted: the user did not want it.
    pub(crate) fn skipped(&self) -> bool {
        self.end == Some(ListenEnd::Skipped) && !self.counted
    }
}

/// Writes the listening history to `out` as CSV, oldest first: what a
/// user takes away of it, with the names of each listen's `track`, if the
/// library still knows it, beside its id. A line at a time: the history is
/// never held as text.
pub(super) fn csv<'a>(
    out: &mut impl Write,
    listens: &[Listen],
    track: impl Fn(i64) -> Option<&'a Track>,
) -> io::Result<()> {
    out.write_all(
        b"started_at_utc,local_time,utc_offset_min,heard_ms,counted,ended,track_id,title,artist,album\n",
    )?;
    for listen in listens {
        let track = track(listen.track_id);
        let started = DateTime::from_timestamp_millis(listen.started.utc_ms).unwrap_or_default();
        writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{}",
            started.format("%Y-%m-%dT%H:%M:%SZ"),
            listen.started.local().format("%Y-%m-%d %H:%M:%S"),
            listen.started.offset_min,
            listen.heard_ms,
            u8::from(listen.counted),
            listen.end.map_or("", ListenEnd::name),
            listen.track_id,
            field(track.map_or("", |track| track.title.as_str())),
            field(
                track
                    .and_then(|track| track.artist.as_deref())
                    .unwrap_or_default()
            ),
            field(
                track
                    .and_then(|track| track.album.as_deref())
                    .unwrap_or_default()
            ),
        )?;
    }
    Ok(())
}

/// A CSV field: quoted when it holds a comma, a quote or a line break. A
/// field that a spreadsheet would read as a formula is led by a quote.
fn field(value: &str) -> Cow<'_, str> {
    let value = if value.starts_with(['=', '+', '-', '@']) {
        Cow::Owned(format!("'{value}"))
    } else {
        Cow::Borrowed(value)
    };
    if value.contains([',', '"', '\n', '\r']) {
        Cow::Owned(format!("\"{}\"", value.replace('"', "\"\"")))
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_reads_on_the_wall_clock_where_it_was() {
        // 2024-03-10 23:30 UTC, in a zone two hours east: the next day.
        let moment = Moment {
            utc_ms: 1_710_113_400_000,
            offset_min: 120,
        };
        assert_eq!(
            moment.local().format("%Y-%m-%d %H:%M").to_string(),
            "2024-03-11 01:30"
        );
        assert_eq!(
            moment
                .earlier(90 * 60_000)
                .local()
                .format("%H:%M")
                .to_string(),
            "00:00"
        );
    }

    #[test]
    fn the_history_exports_as_csv_that_spreadsheets_read_safely() {
        let listen = Listen {
            track_id: 7,
            started: Moment {
                utc_ms: 1_710_113_400_000,
                offset_min: -300,
            },
            heard_ms: 61_000,
            counted: true,
            end: Some(ListenEnd::Skipped),
        };
        let mut track = crate::library::test_track(7, "/music/hello.flac".into(), None);
        track.title = "Hello, \"World\"".to_owned();
        track.artist = Some("=SUM(A1)".to_owned());
        let mut written = Vec::new();
        csv(&mut written, &[listen], |_| Some(&track)).unwrap();
        let csv = String::from_utf8(written).unwrap();
        let line = csv.lines().nth(1).unwrap();
        assert_eq!(
            line,
            "2024-03-10T23:30:00Z,2024-03-10 18:30:00,-300,61000,1,skipped,7,\"Hello, \"\"World\"\"\",'=SUM(A1),"
        );
    }
}
