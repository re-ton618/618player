//! Playlists that fill themselves: rules ([`super::rules`]) tell which
//! songs are in one, then they are sorted, and cut where the playlist ends.
//! What one is made of is kept as text in the playlist's row, never which
//! songs it had: that is worked out where it is shown.

use std::cmp::Ordering;
use std::num::NonZeroU32;

use serde_json::{Value, json};

use super::filter::{SortColumn, SortDirection, compare_tracks};
use super::rules::{Field, Rules, Sieve, UNKNOWN};
use super::{Moment, Track};

/// How the text of a smart playlist is laid out, its rules aside, which
/// have a version of their own. A reader refuses one of another.
const VERSION: u64 = 1;

/// What the songs are sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum By {
    Title,
    Artist,
    Album,
    Year,
    Rating,
    Plays,
    LastPlayed,
    FileChanged,
    Length,
    /// In no order, which is another one each day and for each number.
    Random(u32),
}

impl By {
    /// Every one of them, random under no number yet.
    pub(crate) const ALL: [Self; 10] = [
        Self::Artist,
        Self::Album,
        Self::Title,
        Self::Year,
        Self::Rating,
        Self::Plays,
        Self::LastPlayed,
        Self::FileChanged,
        Self::Length,
        Self::Random(0),
    ];

    /// What it is called where it is kept.
    pub(crate) const fn slug(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Year => "year",
            Self::Rating => "rating",
            Self::Plays => "plays",
            Self::LastPlayed => "last-played",
            Self::FileChanged => "file-changed",
            Self::Length => "length",
            Self::Random(_) => "random",
        }
    }

    /// The one of this slug, random under no number.
    pub(crate) fn called(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|by| by.slug() == slug)
    }

    const fn field(self) -> Option<Field> {
        Some(match self {
            Self::Title => Field::Title,
            Self::Artist => Field::Artist,
            Self::Album => Field::Album,
            Self::Year => Field::Year,
            Self::Rating => Field::Rating,
            Self::Plays => Field::Plays,
            Self::LastPlayed => Field::LastPlayed,
            Self::FileChanged => Field::FileChanged,
            Self::Length => Field::Length,
            Self::Random(_) => return None,
        })
    }
}

/// Where a playlist ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Limit {
    /// After so many songs.
    Songs(NonZeroU32),
    /// When it plays so many minutes: a song that would make it longer is
    /// passed over, but for the first, and so is one of which nothing tells
    /// how long it is.
    Minutes(NonZeroU32),
}

/// What a playlist that fills itself is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Smart {
    pub(crate) rules: Rules,
    pub(crate) by: By,
    /// The last by `by` is first.
    pub(crate) descending: bool,
    pub(crate) limit: Option<Limit>,
}

impl Smart {
    /// Whether what is in it, or in which order, changes with any of
    /// `fields`.
    pub(crate) fn follows(&self, fields: &[Field]) -> bool {
        self.by.field().is_some_and(|by| fields.contains(&by)) || self.rules.follow(fields)
    }

    /// Whether it is another one as the day is.
    pub(crate) fn follows_the_day(&self) -> bool {
        matches!(self.by, By::Random(_)) || self.rules.follow_the_day()
    }

    /// The ids of those of `tracks` that are in it at `now`, in its order:
    /// of songs whose files are there.
    pub(crate) fn fill(&self, tracks: &[Track], now: Moment) -> Vec<i64> {
        self.songs(tracks, now, true).into_iter().map(|track| track.id).collect()
    }

    /// How many songs [`Self::fill`] gives, and how long they play.
    pub(crate) fn count(&self, tracks: &[Track], now: Moment) -> (usize, u64) {
        let songs = self.songs(tracks, now, false);
        (songs.len(), songs.iter().filter_map(|track| track.duration_ms).sum())
    }

    /// Those of `tracks` that are in it: in its order where that is
    /// `ordered`, else in it only as far as the limit asks for it.
    fn songs<'t>(&self, tracks: &'t [Track], now: Moment, ordered: bool) -> Vec<&'t Track> {
        let sieve = Sieve::of(&self.rules, now);
        let present = tracks.iter().filter(|track| track.present && sieve.lets(track));
        let limit = self.limit;
        let present: Vec<&Track> = present.collect();
        let whole = match limit {
            None => true,
            Some(Limit::Songs(most)) => present.len() <= most.get() as usize,
            Some(Limit::Minutes(_)) => false,
        };
        if whole && !ordered {
            return present;
        }
        let mut order = match self.by {
            By::Random(number) => {
                let day = u64::from(now.local().date().to_epoch_days().unsigned_abs());
                let of = mixed(day << 32 | u64::from(number));
                let mut drawn: Vec<(u64, &Track)> =
                    present.into_iter().map(|track| (mixed(of ^ track.id.cast_unsigned()), track)).collect();
                sort_first(&mut drawn, limit, |left, right| {
                    left.0.cmp(&right.0).then_with(|| left.1.id.cmp(&right.1.id))
                });
                drawn.into_iter().map(|(_, track)| track).collect()
            }
            _ => {
                let mut order = present;
                sort_first(&mut order, limit, |left, right| self.compare(left, right));
                order
            }
        };
        if let Some(Limit::Minutes(minutes)) = limit {
            let mut left_ms = u64::from(minutes.get()) * 60_000;
            // A limit shorter than every song still leaves one.
            let mut first = true;
            order.retain(|track| {
                let fits = track.duration_ms.filter(|&ms| first || ms <= left_ms);
                left_ms = left_ms.saturating_sub(fits.unwrap_or(0));
                first &= fits.is_none();
                fits.is_some()
            });
        }
        order
    }

    fn compare(&self, left: &Track, right: &Track) -> Ordering {
        let direction = if self.descending {
            SortDirection::Descending
        } else {
            SortDirection::Ascending
        };
        let column = match self.by {
            By::Title => SortColumn::Title,
            By::Artist => SortColumn::Artist,
            By::Album => SortColumn::Album,
            By::Year => SortColumn::Year,
            By::Rating => SortColumn::Rating,
            By::Plays => SortColumn::Plays,
            By::FileChanged => SortColumn::Added,
            By::Length => SortColumn::Duration,
            // Never is longer ago than any day.
            By::LastPlayed | By::Random(_) => {
                return direction
                    .apply(left.last_played_ms.cmp(&right.last_played_ms))
                    .then_with(|| left.title_key().cmp(right.title_key()))
                    .then_with(|| left.id.cmp(&right.id));
            }
        };
        compare_tracks(left, right, column, direction)
            // An artist's songs by album, as they are listed elsewhere.
            .then_with(|| match self.by {
                By::Artist | By::Year => {
                    compare_tracks(left, right, SortColumn::Album, SortDirection::Ascending)
                }
                _ => Ordering::Equal,
            })
            .then_with(|| left.id.cmp(&right.id))
    }

    /// It as it is kept.
    fn value(&self) -> Value {
        let mut sort = json!({ "by": self.by.slug(), "descending": self.descending });
        if let By::Random(number) = self.by {
            sort["number"] = number.into();
        }
        let limit = match self.limit {
            None => Value::Null,
            Some(Limit::Songs(songs)) => json!({ "songs": songs }),
            Some(Limit::Minutes(minutes)) => json!({ "minutes": minutes }),
        };
        json!({ "version": VERSION, "rules": self.rules.value(), "sort": sort, "limit": limit })
    }

    /// Reads one that was kept: all of it, or why not.
    fn read(text: &str) -> Result<Self, String> {
        let kept: Value =
            serde_json::from_str(text).map_err(|_| "they are damaged".to_owned())?;
        super::rules::version(&kept, VERSION)?;
        let sort = &kept["sort"];
        let number = |value: &Value| u32::try_from(value.as_u64()?).ok();
        let by = match sort["by"].as_str().and_then(By::called) {
            Some(By::Random(_)) => number(&sort["number"]).map(By::Random),
            by => by,
        };
        let descending = sort["descending"].as_bool();
        let limit = &kept["limit"];
        let some = |value: &Value| number(value).and_then(NonZeroU32::new);
        let limit = if limit.is_null() {
            Some(None)
        } else if limit.get("songs").is_some() {
            some(&limit["songs"]).map(|songs| Some(Limit::Songs(songs)))
        } else {
            some(&limit["minutes"]).map(|minutes| Some(Limit::Minutes(minutes)))
        };
        let (Some(by), Some(descending), Some(limit)) = (by, descending, limit) else {
            return Err(UNKNOWN.to_owned());
        };
        let smart = Self {
            rules: Rules::from_value(&kept["rules"])?,
            by,
            descending,
            limit,
        };
        // What more is said there would make it another playlist.
        if smart.value() == kept { Ok(smart) } else { Err(UNKNOWN.to_owned()) }
    }
}

/// Sorts `order` as `compare` has it: under a limit of so many, no further
/// than those, and the rest go.
fn sort_first<T>(order: &mut Vec<T>, limit: Option<Limit>, compare: impl Fn(&T, &T) -> Ordering) {
    #[cfg(test)]
    tests::SORTS.set(tests::SORTS.get() + 1);
    if let Some(Limit::Songs(most)) = limit {
        let most = most.get() as usize;
        if most < order.len() {
            order.select_nth_unstable_by(most, &compare);
            order.truncate(most);
        }
    }
    order.sort_unstable_by(compare);
}

/// `number` with its bits mixed, so that numbers beside each other are far
/// apart (splitmix64).
fn mixed(number: u64) -> u64 {
    let mut number = number.wrapping_add(0x9e37_79b9_7f4a_7c15);
    number = (number ^ (number >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    number = (number ^ (number >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    number ^ (number >> 31)
}

/// What a playlist that fills itself is made of, as the library keeps it:
/// the text, and what this build reads of it. What it cannot read, of a
/// newer build or damaged, stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    text: String,
    read: Result<Smart, String>,
}

impl Kept {
    pub(crate) fn read(text: String) -> Self {
        Self {
            read: Smart::read(&text),
            text,
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn smart(&self) -> Option<&Smart> {
        self.read.as_ref().ok()
    }

    /// Why it cannot be read.
    pub(crate) fn why(&self) -> Option<&str> {
        self.read.as_ref().err().map(String::as_str)
    }
}

impl From<Smart> for Kept {
    fn from(smart: Smart) -> Self {
        Self {
            text: smart.value().to_string(),
            read: Ok(smart),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Rating;
    use crate::library::rules::{Condition, Test};
    use crate::library::track::Metadata;
    use crate::library::track::tests::track_at;

    thread_local! {
        /// How many playlists were sorted.
        pub(super) static SORTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
    /// 14 November 2023, 12:00 UTC.
    const NOW: Moment = Moment {
        utc_ms: 1_699_963_200_000,
        offset_min: 0,
    };

    fn song(id: i64, title: &str, minutes: Option<u64>) -> Track {
        track_at(
            id,
            &format!("{id}.flac"),
            Metadata {
                title: title.into(),
                duration_ms: minutes.map(|minutes| minutes * 60_000),
                ..Metadata::default()
            },
        )
    }

    fn by(by: By, descending: bool) -> Smart {
        Smart {
            rules: Rules {
                all: true,
                conditions: Vec::new(),
            },
            by,
            descending,
            limit: None,
        }
    }

    fn some(number: u32) -> NonZeroU32 {
        NonZeroU32::new(number).unwrap()
    }

    #[test]
    fn it_holds_the_songs_that_are_there_and_the_rules_let_through_in_its_order() {
        let mut tracks =
            [song(1, "C", None), song(2, "A", None), song(3, "B", None), song(4, "D", None)];
        tracks[3].present = false;
        tracks[0].play_count = 4;
        tracks[0].last_played_ms = Some(5_000);
        tracks[1].play_count = 9;
        tracks[1].last_played_ms = Some(3_000);
        tracks[2].opinion.rating.value = Rating::of(3);
        assert_eq!(by(By::Title, false).fill(&tracks, NOW), [2, 3, 1]);
        assert_eq!(by(By::Plays, true).fill(&tracks, NOW), [2, 1, 3]);
        // Without stars, last either way; never played, longest ago.
        assert_eq!(by(By::Rating, false).fill(&tracks, NOW), [3, 2, 1]);
        assert_eq!(by(By::LastPlayed, false).fill(&tracks, NOW), [3, 2, 1]);
        assert_eq!(by(By::LastPlayed, true).fill(&tracks, NOW), [1, 2, 3]);

        let mut played = by(By::Title, false);
        played.rules.conditions.push(Condition {
            field: Field::Plays,
            not: false,
            test: Test::Between { least: Some(1), most: None },
        });
        assert_eq!(played.fill(&tracks, NOW), [2, 1]);
    }

    #[test]
    fn it_ends_after_so_many_songs_or_so_many_minutes() {
        let tracks = [
            song(1, "A", Some(6)),
            song(2, "B", Some(5)),
            song(3, "C", None),
            song(4, "D", Some(4)),
            song(5, "E", Some(1)),
        ];
        let mut smart = by(By::Title, false);
        smart.limit = Some(Limit::Songs(some(2)));
        assert_eq!(smart.fill(&tracks, NOW), [1, 2]);
        smart.descending = true;
        assert_eq!(smart.fill(&tracks, NOW), [5, 4]);
        smart.limit = Some(Limit::Songs(some(50)));
        assert_eq!(smart.fill(&tracks, NOW), [5, 4, 3, 2, 1]);
        // What does not fit is passed over, and what tells no length.
        smart.descending = false;
        smart.limit = Some(Limit::Minutes(some(10)));
        assert_eq!(smart.fill(&tracks, NOW), [1, 4]);
        smart.limit = Some(Limit::Minutes(some(12)));
        assert_eq!(smart.fill(&tracks, NOW), [1, 2, 5]);
        // The first that tells its length is in it however long it is.
        smart.limit = Some(Limit::Minutes(some(3)));
        assert_eq!(smart.fill(&tracks, NOW), [1]);
        assert_eq!(smart.fill(&tracks[2..], NOW), [4]);
        smart.descending = true;
        assert_eq!(smart.fill(&tracks, NOW), [5]);
    }

    #[test]
    fn what_it_holds_is_counted_as_it_is_filled_and_sorted_only_for_its_limit() {
        let tracks: Vec<Track> =
            (1..=9).map(|id| song(id, "A", (id != 4).then_some(id as u64))).collect();
        let limits = [
            (None, 0),
            (Some(Limit::Songs(some(9))), 0),
            (Some(Limit::Songs(some(3))), 1),
            (Some(Limit::Minutes(some(12))), 1),
        ];
        for by_what in [By::Length, By::Random(3)] {
            for (limit, sorts) in limits {
                let smart = Smart { limit, ..by(by_what, true) };
                let before = SORTS.get();
                let counted = smart.count(&tracks, NOW);
                assert_eq!(SORTS.get() - before, sorts, "{limit:?}");
                let songs = smart.fill(&tracks, NOW);
                let ms = songs.iter().filter_map(|&id| tracks[id as usize - 1].duration_ms).sum();
                assert_eq!(counted, (songs.len(), ms), "{limit:?}");
            }
        }
    }

    #[test]
    fn a_random_order_stays_until_the_day_or_its_number_is_another() {
        let mut tracks: Vec<Track> = (1..=40).map(|id| song(id, "A", None)).collect();
        let order = by(By::Random(7), false).fill(&tracks, NOW);
        let later = |ms| Moment { utc_ms: NOW.utc_ms + ms, ..NOW };
        assert_eq!(by(By::Random(7), false).fill(&tracks, later(DAY_MS / 3)), order);
        assert_ne!(by(By::Random(7), false).fill(&tracks, later(DAY_MS)), order);
        assert_ne!(by(By::Random(8), false).fill(&tracks, NOW), order);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (1..=40).collect::<Vec<_>>());
        assert_ne!(order, sorted);
        // A song that goes leaves the rest as they are.
        tracks.remove(4);
        let without: Vec<i64> = order.iter().copied().filter(|&id| id != 5).collect();
        assert_eq!(by(By::Random(7), false).fill(&tracks, NOW), without);
    }

    #[test]
    fn it_follows_what_its_rules_and_its_order_are_of() {
        let plays = [Field::Plays, Field::LastPlayed];
        assert!(by(By::LastPlayed, true).follows(&plays));
        assert!(!by(By::Title, true).follows(&plays));
        let mut smart = by(By::Title, true);
        smart.rules = super::super::query::rules("rating:5 plays:0");
        assert!(smart.follows(&plays) && smart.follows(&[Field::Rating]));
        assert!(!smart.follows(&[Field::Favourite]) && !smart.follows_the_day());
        smart.rules = super::super::query::rules("played:30d");
        assert!(smart.follows_the_day() && by(By::Random(1), false).follows_the_day());
        smart.rules = super::super::query::rules("played:2024-05");
        assert!(!smart.follows_the_day());
    }

    #[test]
    fn it_is_read_as_it_was_kept_or_kept_with_why_it_cannot_be() {
        let mut smart = by(By::Random(3), false);
        smart.rules = super::super::query::rules("genre:rock played:today");
        for limit in [None, Some(Limit::Songs(some(25))), Some(Limit::Minutes(some(60)))] {
            smart.limit = limit;
            let kept = Kept::from(smart.clone());
            assert_eq!(Kept::read(kept.text().to_owned()), kept);
        }
        // As a build kept one once: what is on disk stays readable.
        let text = r#"{"version":1,"rules":{"version":1,"all":false,"conditions":[]},"sort":{"by":"plays","descending":true},"limit":{"songs":50}}"#;
        let read = Kept::read(text.to_owned());
        let read = read.smart().unwrap();
        assert_eq!((read.by, read.descending), (By::Plays, true));
        assert_eq!(read.limit, Some(Limit::Songs(some(50))));

        let why = |text: String| {
            let kept = Kept::read(text.clone());
            assert_eq!(kept.text(), text);
            assert!(kept.smart().is_none(), "read {text}");
            kept.why().unwrap().to_owned()
        };
        assert!(why(text.replacen(":1", ":2", 1)).contains("newer"));
        assert!(why(text.replace(r#"{"version":1,"all"#, r#"{"version":9,"all"#)).contains("newer"));
        for (from, to) in [
            ("plays", "mood"),
            (":50", ":0"),
            ("songs", "gigabytes"),
            (r#""conditions":[]"#, r#""conditions":[{}]"#),
            ("}", ""),
            (r#""limit""#, r#""skip":2,"limit""#),
            (r#""descending""#, r#""then":"title","descending""#),
            (r#""songs":50"#, r#""songs":50,"minutes":5"#),
        ] {
            let _ = why(text.replace(from, to));
        }
        let _ = why(String::new());
    }

    #[test]
    fn every_order_has_a_name_of_its_own() {
        for by in By::ALL {
            assert_eq!(By::called(by.slug()), Some(by));
        }
    }
}
