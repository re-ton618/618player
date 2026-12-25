//! Rules over the library's tracks: what the filters of a search say
//! ([`super::query`]), and what a playlist that fills itself keeps
//! ([`super::smart`]). A track is let through when all of the conditions
//! hold of it, or any, as the rules say.
//!
//! What a track does not tell holds for no condition: a song without a
//! year is neither before 1990 nor after it. One that is `not` to hold is
//! the other way round, so such a song is among those that are not before
//! 1990.

use chrono::{Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone};
use serde_json::{Map, Value, json};

use super::Moment;
use super::search::Words;
use super::track::Track;

/// How the text of rules is laid out. A reader refuses one of another.
const VERSION: u64 = 1;
const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// What of a track a condition is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Field {
    /// Any of its tags, or its path, as a word typed into a search is
    /// looked for ([`Test::Has`] alone).
    Any,
    /// Any of its artists.
    Artist,
    AlbumArtist,
    Album,
    Title,
    /// Any of its genres.
    Genre,
    /// What the file is coded as ([`Track::format`]).
    Format,
    Year,
    /// How many stars the user gave it. One without any has none of them:
    /// a condition finds it when it asks from 0 on.
    Rating,
    /// It is one of the user's favourites.
    Favourite,
    /// How many times it was listened to.
    Plays,
    /// How long it is, in whole seconds.
    Length,
    /// The last listen that counted as a play.
    LastPlayed,
    /// When its file was last changed: when it came into the library, for
    /// as long as it was not written to since.
    FileChanged,
}

/// What a field may be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Number,
    Time,
    /// It is so or not.
    Flag,
}

impl Field {
    pub(crate) const ALL: [Self; 14] = [
        Self::Any,
        Self::Artist,
        Self::AlbumArtist,
        Self::Album,
        Self::Title,
        Self::Genre,
        Self::Format,
        Self::Year,
        Self::Rating,
        Self::Favourite,
        Self::Plays,
        Self::Length,
        Self::LastPlayed,
        Self::FileChanged,
    ];

    pub(crate) const fn kind(self) -> Kind {
        match self {
            Self::Any
            | Self::Artist
            | Self::AlbumArtist
            | Self::Album
            | Self::Title
            | Self::Genre
            | Self::Format => Kind::Text,
            Self::Year | Self::Rating | Self::Plays | Self::Length => Kind::Number,
            Self::Favourite => Kind::Flag,
            Self::LastPlayed | Self::FileChanged => Kind::Time,
        }
    }

    /// The one of this [`Self::slug`].
    pub(crate) fn called(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.slug() == slug)
    }

    /// What it is called where rules are kept.
    pub(crate) const fn slug(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Artist => "artist",
            Self::AlbumArtist => "album-artist",
            Self::Album => "album",
            Self::Title => "title",
            Self::Genre => "genre",
            Self::Format => "format",
            Self::Year => "year",
            Self::Rating => "rating",
            Self::Favourite => "favourite",
            Self::Plays => "plays",
            Self::Length => "length",
            Self::LastPlayed => "last-played",
            Self::FileChanged => "file-changed",
        }
    }

    /// Whether `any` holds of one of the values `track` has of a text
    /// field, as a condition on it asks of them.
    pub(crate) fn values(self, track: &Track, mut any: impl FnMut(&str) -> bool) -> bool {
        match self {
            Self::Artist => track.artists().any(any),
            Self::AlbumArtist => track.album_artists().any(any),
            Self::Album => track.album.as_deref().is_some_and(any),
            Self::Title => any(&track.title),
            Self::Genre => track.genres().any(any),
            Self::Format => track.format().is_some_and(|format| any(&format)),
            _ => false,
        }
    }

    fn number(self, track: &Track) -> Option<u32> {
        match self {
            Self::Year => track.year,
            Self::Rating => Some(track.opinion.rating.value.map_or(0, |rating| rating.stars().into())),
            Self::Plays => Some(track.play_count),
            // As the lists show it.
            Self::Length => track
                .duration_ms
                .map(|ms| u32::try_from(ms / 1_000).unwrap_or(u32::MAX)),
            _ => None,
        }
    }

    /// When it was, in milliseconds since 1970.
    fn time(self, track: &Track) -> Option<i64> {
        match self {
            Self::LastPlayed => track.last_played_ms,
            Self::FileChanged => Some(track.modified_ns / 1_000_000),
            _ => None,
        }
    }
}

/// What a condition asks of its field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Test {
    /// A value has this text in it, accents, case and punctuation aside.
    Has(String),
    /// A value is this text, those aside.
    Is(String),
    /// The number is from `least` to `most`, both among them; a side that
    /// is none is open.
    Between {
        least: Option<u32>,
        most: Option<u32>,
    },
    /// It was in the last so many days.
    Within(u32),
    /// It was before the last so many days.
    Before(u32),
    /// It was from one day to another, both among them, by the clock on
    /// this wall; a side that is none is open.
    Dates {
        first: Option<NaiveDate>,
        last: Option<NaiveDate>,
    },
    /// It was today, whichever day that is.
    Today,
    /// It was the day before today.
    Yesterday,
    /// It never was.
    Never,
    /// It is so.
    Yes,
}

impl Test {
    const fn kind(&self) -> Kind {
        match self {
            Self::Has(_) | Self::Is(_) => Kind::Text,
            Self::Between { .. } => Kind::Number,
            Self::Within(_)
            | Self::Before(_)
            | Self::Dates { .. }
            | Self::Today
            | Self::Yesterday
            | Self::Never => Kind::Time,
            Self::Yes => Kind::Flag,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Condition {
    pub(crate) field: Field,
    /// It is not to hold.
    pub(crate) not: bool,
    pub(crate) test: Test,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rules {
    /// All of the conditions are to hold, not any.
    pub(crate) all: bool,
    pub(crate) conditions: Vec<Condition>,
}

impl Rules {
    /// Whether they ask something of any of `fields`.
    pub(crate) fn follow(&self, fields: &[Field]) -> bool {
        self.conditions.iter().any(|condition| fields.contains(&condition.field))
    }

    /// Whether they let other tracks through as the days go by.
    pub(crate) fn follow_the_day(&self) -> bool {
        self.conditions.iter().any(|condition| {
            matches!(
                condition.test,
                Test::Within(_) | Test::Before(_) | Test::Today | Test::Yesterday
            )
        })
    }

    /// The rules as they are kept.
    pub(super) fn value(&self) -> Value {
        let conditions: Vec<Value> = self.conditions.iter().map(Condition::value).collect();
        json!({ "version": VERSION, "all": self.all, "conditions": conditions })
    }

    /// Reads rules that were kept: all of them, or none. Rules without one
    /// this build knows would let other tracks through than were meant.
    pub(super) fn from_value(kept: &Value) -> Result<Self, String> {
        version(kept, VERSION)?;
        let all = kept["all"].as_bool().ok_or("they are damaged")?;
        let conditions = kept["conditions"]
            .as_array()
            .ok_or("they are damaged")?
            .iter()
            .map(|condition| {
                Condition::read(condition).ok_or(UNKNOWN)
            })
            .collect::<Result<_, _>>()?;
        let rules = Self { all, conditions };
        // What more is said there would change what they let through.
        if rules.value() == *kept { Ok(rules) } else { Err(UNKNOWN.to_owned()) }
    }
}

/// Why what was kept cannot be read, when it says more than is known here.
pub(super) const UNKNOWN: &str = "they ask something this version does not know";

/// Whether what was kept says it is of the version `known`; if not, why it
/// cannot be read.
pub(super) fn version(kept: &Value, known: u64) -> Result<(), String> {
    match kept["version"].as_u64() {
        Some(version) if version == known => Ok(()),
        Some(version) if version > known => Err("they are of a newer version of the app".to_owned()),
        _ => Err("they are damaged".to_owned()),
    }
}

impl Condition {
    fn value(&self) -> Value {
        let mut value = Map::new();
        let mut put = |key: &str, of: Value| drop(value.insert(key.to_owned(), of));
        put("field", self.field.slug().into());
        if self.not {
            put("not", true.into());
        }
        let day = |day: &NaiveDate| Value::from(day.to_string());
        match &self.test {
            Test::Has(text) => put("has", text.as_str().into()),
            Test::Is(text) => put("is", text.as_str().into()),
            Test::Between { least, most } => {
                put("least", (*least).into());
                put("most", (*most).into());
            }
            Test::Within(days) => put("within-days", (*days).into()),
            Test::Before(days) => put("before-days", (*days).into()),
            Test::Dates { first, last } => {
                put("first", first.as_ref().map(day).into());
                put("last", last.as_ref().map(day).into());
            }
            Test::Today => put("day", "today".into()),
            Test::Yesterday => put("day", "yesterday".into()),
            Test::Never => put("never", true.into()),
            Test::Yes => put("yes", true.into()),
        }
        Value::Object(value)
    }

    fn read(value: &Value) -> Option<Self> {
        let field = Field::called(value["field"].as_str()?)?;
        let not = match value.get("not") {
            Some(not) => not.as_bool()?,
            None => false,
        };
        let text = |key: &str| value.get(key).map(|text| text.as_str().map(str::to_owned));
        // A number that is there is one, and one that is null is open.
        let number = |key: &str| match value.get(key)? {
            Value::Null => Some(None),
            number => Some(Some(u32::try_from(number.as_u64()?).ok()?)),
        };
        let day = |key: &str| match value.get(key)? {
            Value::Null => Some(None),
            day => Some(Some(day.as_str()?.parse().ok()?)),
        };
        let test = if let Some(text) = text("has") {
            Test::Has(text?)
        } else if let Some(text) = text("is") {
            Test::Is(text?)
        } else if value.get("least").is_some() {
            Test::Between {
                least: number("least")?,
                most: number("most")?,
            }
        } else if value.get("within-days").is_some() {
            Test::Within(number("within-days")??)
        } else if value.get("before-days").is_some() {
            Test::Before(number("before-days")??)
        } else if value.get("first").is_some() {
            Test::Dates {
                first: day("first")?,
                last: day("last")?,
            }
        } else if value["day"] == "today" {
            Test::Today
        } else if value["day"] == "yesterday" {
            Test::Yesterday
        } else if value["never"] == true {
            Test::Never
        } else if value["yes"] == true {
            Test::Yes
        } else {
            return None;
        };
        // What is any of the tags is not all of one.
        let fits = field.kind() == test.kind()
            && !(field == Field::Any && matches!(test, Test::Is(_)));
        fits.then_some(Self { field, not, test })
    }
}

/// Rules ready to be asked of many tracks.
#[derive(Debug)]
pub(crate) struct Sieve {
    all: bool,
    conditions: Vec<Ready>,
}

#[derive(Debug)]
struct Ready {
    field: Field,
    not: bool,
    test: ReadyTest,
}

#[derive(Debug)]
enum ReadyTest {
    Has(Words),
    Is(Words),
    Between(u32, u32),
    /// In milliseconds since 1970: from the first, before the second.
    Times(i64, i64),
    Never,
    Yes,
}

impl Sieve {
    /// `rules` as they are at `now`, which "the last 30 days" are before.
    pub(crate) fn of(rules: &Rules, now: Moment) -> Self {
        let today = now.local().date();
        let conditions = rules.conditions.iter().map(|condition| {
            let ago = |days: u32| now.utc_ms.saturating_sub(i64::from(days) * DAY_MS);
            let starts = |day: NaiveDate| starts_ms(day.and_time(chrono::NaiveTime::MIN));
            Ready {
                field: condition.field,
                not: condition.not,
                test: match &condition.test {
                    Test::Has(text) => ReadyTest::Has(Words::of(text)),
                    Test::Is(text) => ReadyTest::Is(Words::of(text)),
                    Test::Between { least, most } => {
                        // Two stars or fewer are one or two.
                        let lowest = u32::from(condition.field == Field::Rating);
                        ReadyTest::Between(least.unwrap_or(lowest), most.unwrap_or(u32::MAX))
                    }
                    // A clock that was set back leaves files changed in
                    // what is the future now: lately, all the same.
                    Test::Within(days) => ReadyTest::Times(ago(*days), i64::MAX),
                    Test::Before(days) => ReadyTest::Times(i64::MIN, ago(*days)),
                    Test::Dates { first, last } => ReadyTest::Times(
                        first.map_or(i64::MIN, starts),
                        last.and_then(|day| day.succ_opt()).map_or(i64::MAX, starts),
                    ),
                    Test::Today => ReadyTest::Times(starts(today), i64::MAX),
                    Test::Yesterday => ReadyTest::Times(
                        today.pred_opt().map_or(i64::MIN, starts),
                        starts(today),
                    ),
                    Test::Never => ReadyTest::Never,
                    Test::Yes => ReadyTest::Yes,
                },
            }
        });
        Self {
            all: rules.all,
            conditions: conditions.collect(),
        }
    }

    /// Whether the rules let `track` through; no conditions let every track.
    pub(crate) fn lets(&self, track: &Track) -> bool {
        let mut conditions = self.conditions.iter();
        if self.all || self.conditions.is_empty() {
            conditions.all(|condition| condition.holds(track))
        } else {
            conditions.any(|condition| condition.holds(track))
        }
    }

    /// Whether something called `name`, one value of `field`, is what any
    /// of the conditions about that field ask for, or there are none:
    /// those that are not to hold tell of songs, not of names.
    pub(crate) fn lets_name(&self, field: Field, name: &str) -> bool {
        let mut about = self
            .conditions
            .iter()
            .filter(|condition| condition.field == field && !condition.not)
            .peekable();
        about.peek().is_none()
            || about.any(|condition| match &condition.test {
                ReadyTest::Has(words) => words.finds_in(name),
                ReadyTest::Is(words) => words.is(name),
                _ => true,
            })
    }

    /// Whether what it lets through changes with any of `fields`.
    pub(crate) fn follows(&self, fields: &[Field]) -> bool {
        self.conditions.iter().any(|condition| fields.contains(&condition.field))
    }
}

impl Ready {
    fn holds(&self, track: &Track) -> bool {
        let field = self.field;
        // What no tag of the track has, none of its values has: most tracks
        // are told by that alone, and no value of theirs is folded.
        let tagged = |words: &Words| field == Field::Format || words.finds(track);
        let holds = match &self.test {
            ReadyTest::Has(words) => {
                tagged(words)
                    && (field == Field::Any || field.values(track, |value| words.finds_in(value)))
            }
            ReadyTest::Is(words) => tagged(words) && field.values(track, |value| words.is(value)),
            ReadyTest::Between(least, most) => field
                .number(track)
                .is_some_and(|number| (*least..=*most).contains(&number)),
            ReadyTest::Times(from, to) => {
                field.time(track).is_some_and(|time| *from <= time && time < *to)
            }
            // Plays from before listens were kept have no time.
            ReadyTest::Never => {
                field == Field::LastPlayed && track.last_played_ms.is_none() && track.play_count == 0
            }
            ReadyTest::Yes => field == Field::Favourite && track.opinion.favourite.value,
        };
        holds != self.not
    }
}

/// `local`, a time on the wall here, in milliseconds since 1970. One the
/// clock went over as summer time began is taken for an hour later.
fn starts_ms(local: NaiveDateTime) -> i64 {
    let here = |local: NaiveDateTime| Local.from_local_datetime(&local).earliest();
    here(local)
        .or_else(|| here(local + TimeDelta::hours(1)))
        .map_or_else(|| local.and_utc().timestamp_millis(), |time| time.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Rating;
    use crate::library::track::Metadata;
    use crate::library::track::tests::track_at;

    const NOW: Moment = Moment {
        utc_ms: 1_700_000_000_000,
        offset_min: 0,
    };

    fn song(change: impl FnOnce(&mut Metadata)) -> Track {
        let mut metadata = Metadata {
            title: "Jóga".into(),
            artist: Some("Björk; Thom Yorke".into()),
            album: Some("Homogenic".into()),
            album_artist: Some("Björk".into()),
            genre: Some("Art Pop; Trip-Hop".into()),
            year: Some(1997),
            duration_ms: Some(305_900),
            codec: Some("FLAC".into()),
            ..Metadata::default()
        };
        change(&mut metadata);
        track_at(1, "Björk/Rock/01.flac", metadata)
    }

    fn read(text: &str) -> Result<Rules, String> {
        let value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        Rules::from_value(&value)
    }

    fn condition(field: Field, test: Test) -> Condition {
        Condition {
            field,
            not: false,
            test,
        }
    }

    fn lets(field: Field, test: Test, track: &Track) -> bool {
        let rules = Rules {
            all: true,
            conditions: vec![condition(field, test)],
        };
        Sieve::of(&rules, NOW).lets(track)
    }

    fn between(least: impl Into<Option<u32>>, most: impl Into<Option<u32>>) -> Test {
        Test::Between {
            least: least.into(),
            most: most.into(),
        }
    }

    #[test]
    fn every_value_of_a_field_counts_and_of_that_field_alone() {
        let track = song(|_| {});
        let has = |field, text: &str| lets(field, Test::Has(text.into()), &track);
        let is = |field, text: &str| lets(field, Test::Is(text.into()), &track);
        assert!(has(Field::Artist, "bjork") && has(Field::Artist, "yorke"));
        assert!(has(Field::Genre, "trip hop") && has(Field::Genre, "POP"));
        assert!(has(Field::Format, "flac") && has(Field::Title, "joga"));
        // Not what another field says, or the path, nor from one value into
        // the next.
        assert!(!has(Field::Genre, "rock") && !has(Field::Title, "bjork"));
        assert!(!has(Field::AlbumArtist, "yorke") && !has(Field::Artist, "bjork thom"));
        assert!(is(Field::Artist, "BJORK") && is(Field::Genre, "TripHop"));
        assert!(!is(Field::Artist, "Thom") && !is(Field::Genre, "Pop"));
    }

    #[test]
    fn numbers_are_from_one_to_another_both_among_them_and_unknown_ones_are_none() {
        let track = song(|_| {});
        assert!(lets(Field::Year, between(1997, 1997), &track));
        assert!(lets(Field::Year, between(None, 1997), &track));
        assert!(!lets(Field::Year, between(1998, None), &track));
        // 5:05.9 is shown as 5:05.
        assert!(lets(Field::Length, between(305, 305), &track));
        assert!(lets(Field::Plays, between(0, 0), &track));

        let untold = song(|metadata| metadata.year = None);
        assert!(!lets(Field::Year, between(None, 2_000), &untold));
        let not_old = Rules {
            all: true,
            conditions: vec![Condition {
                not: true,
                ..condition(Field::Year, between(None, 2_000))
            }],
        };
        assert!(Sieve::of(&not_old, NOW).lets(&untold));
        assert!(!Sieve::of(&not_old, NOW).lets(&track));
    }

    #[test]
    fn a_song_without_stars_is_found_only_when_asked_from_none_on() {
        let mut track = song(|_| {});
        let rated = |least: Option<u32>, most: Option<u32>, track: &Track| {
            lets(Field::Rating, between(least, most), track)
        };
        assert!(rated(Some(0), Some(0), &track) && rated(Some(0), Some(2), &track));
        assert!(!rated(None, Some(2), &track) && !rated(Some(1), None, &track));
        track.opinion.rating.value = Rating::of(2);
        assert!(rated(None, Some(2), &track) && rated(Some(2), None, &track));
        assert!(!rated(Some(0), Some(0), &track) && !rated(Some(3), None, &track));

        assert!(!lets(Field::Favourite, Test::Yes, &track));
        track.opinion.favourite.value = true;
        assert!(lets(Field::Favourite, Test::Yes, &track));
    }

    #[test]
    fn times_are_told_from_now_and_by_the_days_here() {
        let mut track = song(|_| {});
        track.last_played_ms = Some(NOW.utc_ms - 10 * DAY_MS);
        track.play_count = 1;
        let played = |test, track: &Track| lets(Field::LastPlayed, test, track);
        assert!(played(Test::Within(10), &track) && !played(Test::Within(9), &track));
        assert!(played(Test::Before(9), &track) && !played(Test::Before(10), &track));
        assert!(!played(Test::Never, &track));

        let day = |text: &str| Some(text.parse::<NaiveDate>().unwrap());
        let midnight = starts_ms("2024-05-12T00:00:00".parse().unwrap());
        let on_the_day = Test::Dates {
            first: day("2024-05-12"),
            last: day("2024-05-12"),
        };
        for (at, on) in [(-1, false), (0, true), (DAY_MS - 1, true), (DAY_MS + 2, false)] {
            track.last_played_ms = Some(midnight + at);
            assert_eq!(played(on_the_day.clone(), &track), on, "{at}");
        }

        // Today and yesterday are days, not so many hours.
        let today = starts_ms(NOW.local().date().and_time(chrono::NaiveTime::MIN));
        for (at, is_today, is_yesterday) in [
            (today, true, false),
            (today - 1, false, true),
            (today - DAY_MS - 1, false, false),
        ] {
            track.last_played_ms = Some(at);
            assert_eq!(played(Test::Today, &track), is_today, "{at}");
            assert_eq!(played(Test::Yesterday, &track), is_yesterday, "{at}");
        }

        track.last_played_ms = None;
        // Plays without a time: not never, and at no time known.
        assert!(!played(Test::Never, &track) && !played(Test::Before(0), &track));
        track.play_count = 0;
        assert!(played(Test::Never, &track));

        track.modified_ns = (NOW.utc_ms - DAY_MS) * 1_000_000;
        assert!(lets(Field::FileChanged, Test::Within(1), &track));
        assert!(!lets(Field::FileChanged, Test::Before(1), &track));
    }

    #[test]
    fn all_of_the_conditions_hold_or_any_as_the_rules_say() {
        let track = song(|_| {});
        let mut rules = Rules {
            all: true,
            conditions: vec![
                condition(Field::Artist, Test::Has("björk".into())),
                condition(Field::Year, between(2_000, None)),
            ],
        };
        assert!(!Sieve::of(&rules, NOW).lets(&track));
        rules.all = false;
        assert!(Sieve::of(&rules, NOW).lets(&track));
        rules.conditions.remove(0);
        assert!(!Sieve::of(&rules, NOW).lets(&track));
        rules.conditions.clear();
        assert!(Sieve::of(&rules, NOW).lets(&track));
    }

    #[test]
    fn rules_are_read_as_they_were_kept_and_never_in_part() {
        let day = "2024-02-29".parse().ok();
        let tests = [
            (Field::Artist, Test::Has("Björk \"x\"; y".into())),
            (Field::Genre, Test::Is(String::new())),
            (Field::Year, between(1_990, None)),
            (Field::Plays, between(None, 0)),
            (Field::Length, between(None, None)),
            (Field::Rating, between(4, 5)),
            (Field::Favourite, Test::Yes),
            (Field::LastPlayed, Test::Within(30)),
            (Field::LastPlayed, Test::Never),
            (Field::LastPlayed, Test::Today),
            (Field::FileChanged, Test::Yesterday),
            (Field::Any, Test::Has("live".into())),
            (Field::FileChanged, Test::Before(7)),
            (Field::FileChanged, Test::Dates { first: day, last: None }),
        ];
        let conditions = tests.into_iter().enumerate().map(|(at, (field, test))| Condition {
            field,
            not: at % 2 == 1,
            test,
        });
        for all in [true, false] {
            let rules = Rules {
                all,
                conditions: conditions.clone().collect(),
            };
            assert_eq!(read(&rules.value().to_string()), Ok(rules));
        }
        // As a build kept them once: what is on disk stays readable.
        let kept = r#"{"version":1,"all":true,"conditions":[{"field":"artist","has":"a"}]}"#;
        assert_eq!(
            read(kept).unwrap().conditions,
            [condition(Field::Artist, Test::Has("a".into()))]
        );

        assert!(read(&kept.replace(":1", ":2")).unwrap_err().contains("newer"));
        for bad in [
            "",
            "[]",
            r#"{"version":1,"all":true}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"mood","has":"a"}]}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"year","has":"a"}]}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"any","is":"a"}]}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"year","least":-1,"most":null}]}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"year","least":1}]}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"artist","has":"a","from":1}]}"#,
            r#"{"version":1,"all":true,"conditions":[],"least":1}"#,
            r#"{"version":1,"all":true,"conditions":[{"field":"file-changed","first":"x","last":null}]}"#,
        ] {
            assert!(read(bad).is_err(), "read {bad}");
        }
    }

    #[test]
    fn a_field_is_kept_under_a_name_of_its_own() {
        for (at, field) in Field::ALL.into_iter().enumerate() {
            let named = Field::ALL.iter().position(|other| other.slug() == field.slug());
            assert_eq!(named, Some(at));
        }
    }
}
