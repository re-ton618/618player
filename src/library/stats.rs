//! Listening stats and the recap of a period, worked out of the listens
//! ([`super::listens`]). Everything is ranked by the time heard, not by how
//! often a track was started; time is put in the hour, the day and the
//! month it was heard in, on the wall clock where it was.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Datelike, Days, Months, NaiveDate, NaiveDateTime, Timelike, Weekday};

use super::listens::{Listen, Moment};
use super::Track;

const TOP_ARTISTS: usize = 10;
const TOP_TRACKS: usize = 20;
const TOP_ALBUMS: usize = 10;
const MOST_SKIPPED: usize = 5;
/// The artists new in the period that are named; the rest are counted.
const NEW_ARTISTS_NAMED: usize = 5;
/// The farthest a time zone is from UTC, which a day's listens may be
/// stamped in.
const MAX_OFFSET_MS: i64 = 14 * 3_600_000;
const HOUR_MS: i64 = 3_600_000;

/// The stretch of days the stats are of, up to today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) enum Period {
    #[default]
    Week,
    Month,
    Quarter,
    HalfYear,
    /// Since the first of January.
    Year,
    AllTime,
}

impl Period {
    pub(crate) const ALL: [Self; 6] = [
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::HalfYear,
        Self::Year,
        Self::AllTime,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "3 months",
            Self::HalfYear => "6 months",
            Self::Year => "This year",
            Self::AllTime => "All time",
        }
    }

    /// What the period before it is called, beside a change.
    pub(crate) const fn previous_label(self) -> &'static str {
        match self {
            Self::Week => "the 7 days before",
            Self::Month => "the 30 days before",
            Self::Quarter => "the 3 months before",
            Self::HalfYear => "the 6 months before",
            Self::Year => "this time last year",
            Self::AllTime => "",
        }
    }

    /// Its first and last day, the last being `today`; all time starts
    /// on the day of the `first` listen.
    fn span(self, today: NaiveDate, first: Option<NaiveDate>) -> (NaiveDate, NaiveDate) {
        let from = match self {
            Self::Week => today - Days::new(6),
            Self::Month => today - Days::new(29),
            Self::Quarter => months_back(today, 3) + Days::new(1),
            Self::HalfYear => months_back(today, 6) + Days::new(1),
            Self::Year => today.with_ordinal(1).unwrap_or(today),
            Self::AllTime => first.unwrap_or(today).min(today),
        };
        (from, today)
    }

    /// The stretch it is compared with: as long, just before it; for the
    /// year, the same days of the year before.
    fn previous(self, from: NaiveDate, to: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        let day_before = from - Days::new(1);
        match self {
            Self::Week | Self::Month => {
                let length = (to - from).num_days().unsigned_abs() + 1;
                Some((from - Days::new(length), day_before))
            }
            Self::Quarter => Some((months_back(from, 3), day_before)),
            Self::HalfYear => Some((months_back(from, 6), day_before)),
            Self::Year => Some((months_back(from, 12), months_back(to, 12))),
            Self::AllTime => None,
        }
    }

    /// How finely its timeline is drawn.
    fn grain(self, from: NaiveDate, to: NaiveDate) -> Grain {
        match self {
            Self::Week | Self::Month => Grain::Day,
            Self::Quarter | Self::HalfYear => Grain::Week,
            Self::Year => Grain::Month,
            Self::AllTime if (to - from).num_days() <= 62 => Grain::Day,
            Self::AllTime if (to - from).num_days() <= 3 * 366 => Grain::Month,
            Self::AllTime => Grain::Year,
        }
    }
}

/// The earliest a listen may have started, in UTC, to count in `period`
/// or in the one it is compared with.
pub(super) fn since(period: Period, now: Moment) -> i64 {
    if period == Period::AllTime {
        return i64::MIN;
    }
    let (from, to) = period.span(now.local().date(), None);
    let first = period.previous(from, to).map_or(from, |(first, _)| first);
    midnight_ms(first) - MAX_OFFSET_MS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grain {
    Day,
    Week,
    Month,
    Year,
}

/// The stats of a period, and its recap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Report {
    pub(crate) period: Period,
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    /// Time heard in the period.
    pub(crate) listened_ms: u64,
    /// …and in the one it is compared with; none for all time.
    pub(crate) previous_ms: Option<u64>,
    /// Listens that counted as plays.
    pub(crate) plays: u32,
    pub(crate) previous_plays: Option<u32>,
    /// Listens left before they counted.
    pub(crate) skips: u32,
    /// Listens of which anything was heard.
    pub(crate) listens: u32,
    /// Days with anything heard, of `days`.
    pub(crate) active_days: u32,
    pub(crate) days: u32,
    pub(crate) tracks: u32,
    pub(crate) artists: u32,
    /// Time heard over the period, a bar a day, week, month or year.
    pub(crate) timeline: Vec<Bar>,
    /// Time heard in each hour of the day, from midnight.
    pub(crate) hours: [u64; 24],
    /// …and on each day of the week, from Monday.
    pub(crate) weekdays: [u64; 7],
    pub(crate) top_artists: Vec<Entry>,
    pub(crate) top_albums: Vec<Entry>,
    pub(crate) top_tracks: Vec<Entry>,
    /// The tracks left early most often.
    pub(crate) most_skipped: Vec<Entry>,
    /// The top artist's share of the time heard, in percent.
    pub(crate) top_artist_share: Option<u8>,
    /// Artists first heard in the period: how many, and the most heard.
    pub(crate) new_artists: u32,
    pub(crate) new_artist_names: Vec<String>,
    pub(crate) peak_day: Option<(NaiveDate, u64)>,
    pub(crate) peak_hour: Option<u8>,
    pub(crate) favourite_weekday: Option<Weekday>,
    /// Days in a row with listening: the longest, and the one up to today.
    pub(crate) longest_streak: u32,
    pub(crate) current_streak: u32,
    /// Each month of the period, in order.
    pub(crate) months: Vec<Month>,
    /// The artist heard on the most days: who, and on how many.
    pub(crate) loyal_artist: Option<(String, u32)>,
    /// The period's first play, and when it was.
    pub(crate) first_play: Option<(Entry, NaiveDateTime)>,
    /// The track played most times in one day: which, the day, how often.
    pub(crate) most_repeated: Option<(Entry, NaiveDate, u32)>,
}

impl Report {
    /// The period's longest month by time heard.
    pub(crate) fn biggest_month(&self) -> Option<&Month> {
        self.months
            .iter()
            .filter(|month| month.ms > 0)
            .max_by_key(|month| month.ms)
    }
}

/// A bar of a timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bar {
    /// Under the bar: "Mon", "14", "Mar".
    pub(crate) label: String,
    /// What it is of in full: "Monday 14 March 2024".
    pub(crate) detail: String,
    pub(crate) ms: u64,
}

/// A track, an artist or an album, and what was heard of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) name: String,
    /// Who made a track or an album.
    pub(crate) detail: Option<String>,
    pub(crate) ms: u64,
    pub(crate) plays: u32,
    pub(crate) skips: u32,
    /// The track it is, for a track.
    pub(crate) track_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Month {
    /// "March 2024".
    pub(crate) label: String,
    pub(crate) ms: u64,
    pub(crate) top_artist: Option<String>,
}

/// What is told of a track: its title, its artist and its album with who
/// made it.
struct Names {
    title: String,
    /// As shown under the title.
    artist: Option<String>,
    /// Each of them.
    artists: Vec<String>,
    album: Option<(String, Option<String>)>,
}

/// A tag that says something.
fn present(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Who a track is by, as it is shown: its artist, or else its album's.
fn artist_of(track: &Track) -> Option<&str> {
    present(track.artist.as_deref()).or_else(|| present(track.album_artist.as_deref()))
}

/// Everyone a track is by, or else its album is, each by name.
fn artists_of(track: &Track) -> impl Iterator<Item = &str> {
    let own = track.artists().next().is_some();
    let of_album = (!own).then(|| track.album_artists());
    track.artists().chain(of_album.into_iter().flatten())
}

impl Names {
    fn of(track: Option<&Track>) -> Self {
        let Some(track) = track else {
            return Self {
                title: "Unknown track".to_owned(),
                artist: None,
                artists: Vec::new(),
                album: None,
            };
        };
        // An album with no artist of its own is its tracks' first one's:
        // a guest on one of them makes it no other album.
        let album_artist =
            present(track.album_artist.as_deref()).or_else(|| artists_of(track).next());
        Self {
            title: track.title.clone(),
            artist: artist_of(track).map(str::to_owned),
            artists: artists_of(track).map(str::to_owned).collect(),
            album: present(track.album.as_deref())
                .map(|album| (album.to_owned(), album_artist.map(str::to_owned))),
        }
    }
}

#[derive(Default)]
struct Tally {
    name: String,
    detail: Option<String>,
    ms: u64,
    plays: u32,
    skips: u32,
    days: HashSet<NaiveDate>,
}

impl Tally {
    fn entry(&self, track_id: Option<i64>) -> Entry {
        Entry {
            name: self.name.clone(),
            detail: self.detail.clone(),
            ms: self.ms,
            plays: self.plays,
            skips: self.skips,
            track_id,
        }
    }
}

/// Where what is heard of a track is added: its own tally, its artists'
/// and its album's. A song of several artists counts whole for each of
/// them, as each was listened to; the totals of the period count it once,
/// so what the artists were heard for may come to more than those.
#[derive(Clone, Copy)]
struct Slots {
    track: usize,
    /// Where in [`Tallies::credits`] its artists are, from and to.
    artists: (usize, usize),
    album: Option<usize>,
}

/// The tallies of a period. A track's names are read, and its artist and
/// its album found, the first time it is heard in the period: after that
/// a listen only adds to what the track's [`Slots`] point at.
#[derive(Default)]
struct Tallies {
    slots: HashMap<i64, Slots>,
    /// Each with its track's id.
    tracks: Vec<(i64, Tally)>,
    artists: Vec<Tally>,
    /// The places among `artists` of who each track is by, one track's
    /// after another's.
    credits: Vec<usize>,
    albums: Vec<Tally>,
    /// An artist's tally by their name in lower case.
    artist_keys: HashMap<String, usize>,
    /// An album's by its name and who made it, in lower case.
    album_keys: HashMap<(String, String), usize>,
}

impl Tallies {
    fn slots(&mut self, id: i64, library: &HashMap<i64, Track>) -> Slots {
        if let Some(slots) = self.slots.get(&id) {
            return *slots;
        }
        let names = Names::of(library.get(&id));
        let credited = self.credits.len();
        for artist in &names.artists {
            let next = self.artists.len();
            let index = *self
                .artist_keys
                .entry(artist.to_lowercase())
                .or_insert(next);
            if index == next {
                self.artists.push(Tally {
                    name: artist.clone(),
                    ..Tally::default()
                });
            }
            // Named twice, they are on the song once.
            if !self.credits[credited..].contains(&index) {
                self.credits.push(index);
            }
        }
        let album = names.album.as_ref().map(|(album, by)| {
            let key = (
                album.to_lowercase(),
                by.as_deref().unwrap_or_default().to_lowercase(),
            );
            let next = self.albums.len();
            let index = *self.album_keys.entry(key).or_insert(next);
            if index == next {
                self.albums.push(Tally {
                    name: album.clone(),
                    detail: by.clone(),
                    ..Tally::default()
                });
            }
            index
        });
        let slots = Slots {
            track: self.tracks.len(),
            artists: (credited, self.credits.len()),
            album,
        };
        self.tracks.push((
            id,
            Tally {
                name: names.title,
                detail: names.artist,
                ..Tally::default()
            },
        ));
        self.slots.insert(id, slots);
        slots
    }
}

#[derive(Default)]
struct MonthTally {
    ms: u64,
    /// By the artist's place among the tallies.
    artists: HashMap<usize, u64>,
}

/// The stats of `period` up to `now`, of `listens` (oldest first, from
/// [`since`] on), whose tracks are among `tracks`. `history` is when each
/// track was first listened to, on the wall clock where it was, and how
/// many of its listens counted: an artist is new only if nothing of theirs
/// was heard before, nor played before listens were kept.
pub(crate) fn report(
    period: Period,
    now: Moment,
    listens: &[Listen],
    tracks: &HashMap<i64, Track>,
    history: &HashMap<i64, (i64, u32)>,
) -> Report {
    let today = now.local().date();
    // Only all time starts at the first listen.
    let first = (period == Period::AllTime)
        .then(|| listens.iter().map(|listen| listen.started.local_ms()).min())
        .flatten()
        .map(day_of);
    let (from, to) = period.span(today, first);
    let previous = period.previous(from, to);
    let in_period = |date: NaiveDate| from <= date && date <= to;
    let in_previous =
        |date: NaiveDate| previous.is_some_and(|(first, last)| first <= date && date <= last);

    let mut report = Report {
        period,
        from,
        to,
        days: u32::try_from((to - from).num_days() + 1).unwrap_or(0),
        previous_ms: previous.map(|_| 0),
        previous_plays: previous.map(|_| 0),
        ..Report::default()
    };
    let mut tallies = Tallies::default();
    let mut by_day: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    let mut by_month: BTreeMap<(i32, u32), MonthTally> = BTreeMap::new();
    let mut plays_by_day: HashMap<(NaiveDate, i64), u32> = HashMap::new();

    for listen in listens {
        let id = listen.track_id;
        let started = listen.started.local();
        let day = started.date();
        // Found once the listen reaches into the period, by its start or
        // by what of it ran on past a midnight.
        let mut slots: Option<Slots> = None;

        if in_previous(day) && listen.counted {
            report.previous_plays = report.previous_plays.map(|plays| plays + 1);
        }
        if in_period(day) {
            let at = *slots.get_or_insert_with(|| tallies.slots(id, tracks));
            let track = &mut tallies.tracks[at.track].1;
            if listen.heard_ms > 0 {
                report.listens += 1;
            }
            if listen.skipped() {
                report.skips += 1;
                track.skips += 1;
            }
            if listen.counted {
                report.plays += 1;
                track.plays += 1;
                *plays_by_day.entry((day, id)).or_default() += 1;
                if report.first_play.is_none() {
                    report.first_play = Some((track.entry(Some(id)), started));
                }
                for &artist in &tallies.credits[at.artists.0..at.artists.1] {
                    tallies.artists[artist].plays += 1;
                }
                if let Some(album) = at.album {
                    tallies.albums[album].plays += 1;
                }
            }
        }

        for (hour, ms) in spread(listen.started.local_ms(), listen.heard_ms) {
            let day = hour.date();
            if in_previous(day) {
                report.previous_ms = report.previous_ms.map(|heard| heard + ms);
            }
            if !in_period(day) {
                continue;
            }
            let at = *slots.get_or_insert_with(|| tallies.slots(id, tracks));
            report.listened_ms += ms;
            *by_day.entry(day).or_default() += ms;
            report.hours[hour.hour() as usize] += ms;
            report.weekdays[day.weekday().num_days_from_monday() as usize] += ms;
            tallies.tracks[at.track].1.ms += ms;
            let month = by_month.entry((day.year(), day.month())).or_default();
            month.ms += ms;
            for &artist in &tallies.credits[at.artists.0..at.artists.1] {
                let tally = &mut tallies.artists[artist];
                tally.ms += ms;
                tally.days.insert(day);
                *month.artists.entry(artist).or_default() += ms;
            }
            if let Some(album) = at.album {
                tallies.albums[album].ms += ms;
            }
        }
    }

    report.tracks = count(tallies.tracks.iter().filter(|(_, tally)| tally.ms > 0));
    report.artists = count(tallies.artists.iter().filter(|tally| tally.ms > 0));
    report.active_days = count(by_day.values().filter(|&&ms| ms > 0));

    report.top_tracks = ranked(
        tallies.tracks.iter().map(|(id, tally)| (Some(*id), tally)),
        TOP_TRACKS,
    );
    report.top_artists = ranked(tallies.artists.iter().map(|tally| (None, tally)), TOP_ARTISTS);
    report.top_albums = ranked(tallies.albums.iter().map(|tally| (None, tally)), TOP_ALBUMS);
    let mut skipped: Vec<&(i64, Tally)> = tallies
        .tracks
        .iter()
        .filter(|(_, tally)| tally.skips > 0)
        .collect();
    skipped.sort_unstable_by(|(a_id, a), (b_id, b)| {
        b.skips
            .cmp(&a.skips)
            .then(a.plays.cmp(&b.plays))
            .then_with(|| a.name.cmp(&b.name))
            .then(a_id.cmp(b_id))
    });
    report.most_skipped = skipped
        .iter()
        .take(MOST_SKIPPED)
        .map(|(id, tally)| tally.entry(Some(*id)))
        .collect();

    report.top_artist_share = report
        .top_artists
        .first()
        .filter(|_| report.listened_ms > 0)
        .map(|top| u8::try_from(top.ms * 100 / report.listened_ms).unwrap_or(100));
    report.loyal_artist = tallies
        .artists
        .iter()
        .filter(|tally| !tally.days.is_empty())
        .max_by(|a, b| {
            a.days
                .len()
                .cmp(&b.days.len())
                .then(a.ms.cmp(&b.ms))
                .then_with(|| b.name.cmp(&a.name))
        })
        .map(|tally| (tally.name.clone(), count(tally.days.iter())));

    // All time has no before to be new since.
    if period != Period::AllTime {
        let (new, named) = new_artists(&tallies, from, tracks, history);
        report.new_artists = new;
        report.new_artist_names = named;
    }

    report.peak_day = by_day
        .iter()
        .filter(|(_, ms)| **ms > 0)
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(day, ms)| (*day, *ms));
    report.peak_hour = peak(&report.hours).map(|hour| hour as u8);
    report.favourite_weekday =
        peak(&report.weekdays).and_then(|day| Weekday::try_from(day as u8).ok());
    let (longest, current) = streaks(&by_day, to);
    report.longest_streak = longest;
    report.current_streak = current;

    // The earliest day of the most plays, and of its tracks the first.
    report.most_repeated = plays_by_day
        .iter()
        .filter(|(_, plays)| **plays >= 2)
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .and_then(|((day, id), plays)| {
            let slots = tallies.slots.get(id)?;
            Some((tallies.tracks[slots.track].1.entry(Some(*id)), *day, *plays))
        });
    report.months = months(from, to, &by_month, &tallies.artists);
    report.timeline = timeline(period.grain(from, to), period, from, to, &by_day);
    report
}

fn count<T>(items: impl Iterator<Item = T>) -> u32 {
    u32::try_from(items.count()).unwrap_or(u32::MAX)
}

/// The `top` most heard of `tallies`, most heard first; each with its
/// track's id, if it is a track's. What was heard as much is in the same
/// order every time: by plays, by name, by who made it, by id.
fn ranked<'a>(
    tallies: impl Iterator<Item = (Option<i64>, &'a Tally)>,
    top: usize,
) -> Vec<Entry> {
    let mut heard: Vec<(Option<i64>, &Tally)> =
        tallies.filter(|(_, tally)| tally.ms > 0).collect();
    heard.sort_unstable_by(|(a_id, a), (b_id, b)| {
        b.ms.cmp(&a.ms)
            .then(b.plays.cmp(&a.plays))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.detail.cmp(&b.detail))
            .then(a_id.cmp(b_id))
    });
    heard
        .iter()
        .take(top)
        .map(|(id, tally)| tally.entry(*id))
        .collect()
}

/// The slot most was heard in; none when nothing was.
fn peak(slots: &[u64]) -> Option<usize> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, ms)| **ms > 0)
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(&a.0)))
        .map(|(slot, _)| slot)
}

/// What is heard from `start_ms` (on the wall clock) on for `heard_ms`,
/// as the hours it falls in: each piece with the hour's start and its
/// length.
fn spread(start_ms: i64, heard_ms: u64) -> impl Iterator<Item = (NaiveDateTime, u64)> {
    let mut at = start_ms;
    let mut left = i64::try_from(heard_ms).unwrap_or(i64::MAX);
    std::iter::from_fn(move || {
        while left > 0 {
            let hour = at.div_euclid(HOUR_MS) * HOUR_MS;
            let taken = left.min(hour + HOUR_MS - at);
            at += taken;
            left -= taken;
            if let Some(when) = chrono::DateTime::from_timestamp_millis(hour) {
                return Some((when.naive_utc(), taken.unsigned_abs()));
            }
        }
        None
    })
}

/// The day on a wall clock that reads `local_ms`.
fn day_of(local_ms: i64) -> NaiveDate {
    chrono::DateTime::from_timestamp_millis(local_ms)
        .unwrap_or_default()
        .date_naive()
}

/// The longest run of days with listening, and the run up to `today`
/// (or yesterday, today being under way).
fn streaks(by_day: &BTreeMap<NaiveDate, u64>, today: NaiveDate) -> (u32, u32) {
    let days: Vec<NaiveDate> = by_day
        .iter()
        .filter(|(_, ms)| **ms > 0)
        .map(|(day, _)| *day)
        .collect();
    let mut longest = 0;
    let mut run = 0;
    let mut last: Option<NaiveDate> = None;
    for &day in &days {
        run = if last.is_some_and(|last| last + Days::new(1) == day) {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        last = Some(day);
    }
    let current = match last {
        Some(last) if last == today || last + Days::new(1) == today => run,
        _ => 0,
    };
    (longest, current)
}

/// Artists heard in the period of whom nothing was heard before it, nor
/// played before listens were kept: how many, and the most heard of them
/// by name.
fn new_artists(
    tallies: &Tallies,
    from: NaiveDate,
    tracks: &HashMap<i64, Track>,
    history: &HashMap<i64, (i64, u32)>,
) -> (u32, Vec<String>) {
    let from_ms = midnight_ms(from);
    let mut new: Vec<bool> = tallies.artists.iter().map(|tally| tally.ms > 0).collect();
    // Most of a library was never listened to: those tracks are passed
    // by, and only one heard before the period has its artist looked up.
    for track in tracks.values() {
        let (first_ms, counted) = history.get(&track.id).copied().unwrap_or((i64::MAX, 0));
        if first_ms >= from_ms && track.play_count <= counted {
            continue;
        }
        for artist in artists_of(track) {
            if let Some(&index) = tallies.artist_keys.get(&artist.to_lowercase()) {
                new[index] = false;
            }
        }
    }
    let mut new: Vec<&Tally> = tallies
        .artists
        .iter()
        .zip(new)
        .filter_map(|(tally, new)| new.then_some(tally))
        .collect();
    new.sort_unstable_by(|a, b| b.ms.cmp(&a.ms).then_with(|| a.name.cmp(&b.name)));
    (
        count(new.iter()),
        new.iter()
            .take(NEW_ARTISTS_NAMED)
            .map(|tally| tally.name.clone())
            .collect(),
    )
}

/// Every month from `from` to `to`, with what was heard in it and who the
/// most, of `artists`.
fn months(
    from: NaiveDate,
    to: NaiveDate,
    by_month: &BTreeMap<(i32, u32), MonthTally>,
    artists: &[Tally],
) -> Vec<Month> {
    let mut months = Vec::new();
    let mut month = from.with_day(1).unwrap_or(from);
    while month <= to {
        let tally = by_month.get(&(month.year(), month.month()));
        months.push(Month {
            label: month.format("%B %Y").to_string(),
            ms: tally.map_or(0, |tally| tally.ms),
            top_artist: tally.and_then(|tally| {
                tally
                    .artists
                    .iter()
                    .max_by(|a, b| {
                        a.1.cmp(b.1)
                            .then_with(|| artists[*b.0].name.cmp(&artists[*a.0].name))
                    })
                    .map(|(artist, _)| artists[*artist].name.clone())
            }),
        });
        month = month + Months::new(1);
    }
    months
}

/// The bars of the period's timeline at `grain`.
fn timeline(
    grain: Grain,
    period: Period,
    from: NaiveDate,
    to: NaiveDate,
    by_day: &BTreeMap<NaiveDate, u64>,
) -> Vec<Bar> {
    let heard = |first: NaiveDate, last: NaiveDate| -> u64 {
        let (first, last) = (first.max(from), last.min(to));
        if first > last {
            return 0;
        }
        by_day.range(first..=last).map(|(_, ms)| ms).sum()
    };
    let mut bars = Vec::new();
    let mut start = match grain {
        Grain::Day => from,
        Grain::Week => from - Days::new(u64::from(from.weekday().num_days_from_monday())),
        Grain::Month => from.with_day(1).unwrap_or(from),
        Grain::Year => from.with_ordinal(1).unwrap_or(from),
    };
    while start <= to {
        let (end, label, detail) = match grain {
            Grain::Day => (
                start,
                if period == Period::Week {
                    start.format("%a").to_string()
                } else {
                    start.day().to_string()
                },
                start.format("%A %-d %B %Y").to_string(),
            ),
            Grain::Week => (
                start + Days::new(6),
                start.format("%-d %b").to_string(),
                format!("Week of {}", start.format("%-d %B %Y")),
            ),
            Grain::Month => (
                (start + Months::new(1)) - Days::new(1),
                start.format("%b").to_string(),
                start.format("%B %Y").to_string(),
            ),
            Grain::Year => (
                start.with_ordinal(1).unwrap_or(start) + Months::new(12) - Days::new(1),
                start.year().to_string(),
                start.year().to_string(),
            ),
        };
        bars.push(Bar {
            label,
            detail,
            ms: heard(start, end),
        });
        start = end + Days::new(1);
    }
    bars
}

fn months_back(date: NaiveDate, months: u32) -> NaiveDate {
    date.checked_sub_months(Months::new(months)).unwrap_or(date)
}

/// 00:00 of `day`, as if in UTC.
fn midnight_ms(day: NaiveDate) -> i64 {
    day.and_hms_opt(0, 0, 0)
        .map_or(0, |midnight| midnight.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::listens::ListenEnd;
    use super::*;

    const MINUTE: u64 = 60_000;

    fn track(id: i64, title: &str, artist: &str, album: &str) -> Track {
        let mut track = crate::library::test_track(
            id,
            PathBuf::from(format!("/music/{album}/{title}.flac")),
            Some(album),
        );
        track.title = title.to_owned();
        track.artist = Some(artist.to_owned());
        track
    }

    /// A moment of a day in 2024 at `hour:minute` in a zone an hour east.
    fn at(month: u32, day: u32, hour: u32, minute: u32) -> Moment {
        let local = NaiveDate::from_ymd_opt(2024, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap();
        Moment {
            utc_ms: local.and_utc().timestamp_millis() - HOUR_MS,
            offset_min: 60,
        }
    }

    fn listen(track_id: i64, started: Moment, minutes: u64, end: ListenEnd) -> Listen {
        Listen {
            track_id,
            started,
            heard_ms: minutes * MINUTE,
            counted: minutes >= 1,
            end: Some(end),
        }
    }

    fn library() -> HashMap<i64, Track> {
        [
            track(1, "Alpha", "Ada", "First"),
            track(2, "Beta", "Ada", "First"),
            track(3, "Gamma", "Bo", "Second"),
            track(4, "Delta", "Cy", "Third"),
        ]
        .into_iter()
        .map(|track| (track.id, track))
        .collect()
    }

    fn history(listens: &[Listen]) -> HashMap<i64, (i64, u32)> {
        let mut history: HashMap<i64, (i64, u32)> = HashMap::new();
        for listen in listens {
            let entry = history
                .entry(listen.track_id)
                .or_insert((listen.started.local_ms(), 0));
            entry.0 = entry.0.min(listen.started.local_ms());
            entry.1 += u32::from(listen.counted);
        }
        history
    }

    #[test]
    fn periods_end_today_and_are_compared_with_the_stretch_before() {
        let today = NaiveDate::from_ymd_opt(2024, 6, 15).unwrap();
        let day = |m, d| NaiveDate::from_ymd_opt(2024, m, d).unwrap();
        let week = Period::Week.span(today, None);
        assert_eq!(week, (day(6, 9), today));
        assert_eq!(
            Period::Week.previous(week.0, week.1),
            Some((day(6, 2), day(6, 8)))
        );
        let quarter = Period::Quarter.span(today, None);
        assert_eq!(quarter, (day(3, 16), today));
        assert_eq!(
            Period::Quarter.previous(quarter.0, quarter.1),
            Some((NaiveDate::from_ymd_opt(2023, 12, 16).unwrap(), day(3, 15)))
        );
        let year = Period::Year.span(today, None);
        assert_eq!(year, (day(1, 1), today));
        assert_eq!(
            Period::Year.previous(year.0, year.1),
            Some((
                NaiveDate::from_ymd_opt(2023, 1, 1).unwrap(),
                NaiveDate::from_ymd_opt(2023, 6, 15).unwrap()
            ))
        );
        assert_eq!(
            Period::AllTime.span(today, Some(day(2, 3))),
            (day(2, 3), today)
        );
        assert_eq!(Period::AllTime.previous(day(2, 3), today), None);
    }

    #[test]
    fn time_is_put_in_the_hours_and_days_it_was_heard_in() {
        // 23:50 for 20 minutes: 10 on the 14th, 10 on the 15th.
        let pieces: Vec<_> = spread(at(6, 14, 23, 50).local_ms(), 20 * MINUTE).collect();
        let hours: Vec<_> = pieces
            .iter()
            .map(|(at, ms)| (at.format("%d %H").to_string(), ms / MINUTE))
            .collect();
        assert_eq!(hours, [("14 23".to_owned(), 10), ("15 00".to_owned(), 10)]);
    }

    #[test]
    fn a_song_of_two_artists_counts_whole_for_each_and_once_in_the_totals() {
        let mut tracks = library();
        let shared = tracks.get_mut(&4).unwrap();
        // As a row from before every value was read may repeat one.
        shared.artist = Some("Cy; Ada; ada".to_owned());
        let listens = vec![
            // Ada was heard before the week, on a song of her own.
            listen(1, at(6, 5, 12, 0), 10, ListenEnd::Finished),
            listen(4, at(6, 12, 8, 0), 6, ListenEnd::Finished),
            listen(2, at(6, 13, 8, 0), 3, ListenEnd::Finished),
        ];
        let report = report(
            Period::Week,
            at(6, 15, 12, 0),
            &listens,
            &tracks,
            &history(&listens),
        );
        assert_eq!((report.listened_ms, report.plays), (9 * MINUTE, 2));
        let artists: Vec<_> = report
            .top_artists
            .iter()
            .map(|entry| (entry.name.as_str(), entry.ms / MINUTE, entry.plays))
            .collect();
        assert_eq!(artists, [("Ada", 9, 2), ("Cy", 6, 1)]);
        assert_eq!(report.artists, 2);
        // The song itself is shown by both; its album is the first one's.
        assert_eq!(report.top_tracks[0].detail.as_deref(), Some("Cy; Ada; ada"));
        assert_eq!(report.top_albums[0].detail.as_deref(), Some("Cy"));
        assert_eq!(report.new_artists, 1);
    }

    #[test]
    fn a_week_ranks_by_time_heard_and_tells_its_highlights() {
        let tracks = library();
        let listens = vec![
            // Last week: 10 minutes.
            listen(1, at(6, 5, 12, 0), 10, ListenEnd::Finished),
            // This week.
            listen(1, at(6, 12, 8, 0), 4, ListenEnd::Finished),
            listen(1, at(6, 12, 9, 0), 4, ListenEnd::Finished),
            listen(1, at(6, 12, 10, 0), 4, ListenEnd::Finished),
            listen(3, at(6, 13, 21, 0), 30, ListenEnd::Finished),
            listen(2, at(6, 14, 21, 0), 3, ListenEnd::Stopped),
            listen(4, at(6, 15, 7, 0), 0, ListenEnd::Skipped),
            listen(4, at(6, 15, 7, 1), 0, ListenEnd::Skipped),
        ];
        let report = report(
            Period::Week,
            at(6, 15, 12, 0),
            &listens,
            &tracks,
            &history(&listens),
        );

        assert_eq!(report.listened_ms, 45 * MINUTE);
        assert_eq!(report.previous_ms, Some(10 * MINUTE));
        assert_eq!((report.plays, report.previous_plays), (5, Some(1)));
        assert_eq!((report.skips, report.listens), (2, 5));
        assert_eq!((report.active_days, report.days), (3, 7));
        assert_eq!((report.tracks, report.artists), (3, 2));

        // Bo's one long listen beats Ada's many short ones.
        let artists: Vec<_> = report
            .top_artists
            .iter()
            .map(|entry| (entry.name.as_str(), entry.ms / MINUTE, entry.plays))
            .collect();
        assert_eq!(artists, [("Bo", 30, 1), ("Ada", 15, 4)]);
        assert_eq!(report.top_tracks[0].name, "Gamma");
        assert_eq!(report.top_tracks[1].name, "Alpha");
        assert_eq!(report.top_albums[1].name, "First");
        assert_eq!(report.top_albums[1].detail.as_deref(), Some("Ada"));
        assert_eq!(report.most_skipped[0].name, "Delta");
        assert_eq!(report.most_skipped[0].skips, 2);
        assert_eq!(report.top_artist_share, Some(66));

        assert_eq!(report.peak_day.map(|(day, _)| day.day()), Some(13));
        assert_eq!(report.peak_hour, Some(21));
        assert_eq!(report.favourite_weekday, Some(Weekday::Thu));
        assert_eq!((report.longest_streak, report.current_streak), (3, 3));
        assert_eq!(report.loyal_artist, Some(("Ada".to_owned(), 2)));
        let (first, when) = report.first_play.clone().unwrap();
        assert_eq!((first.name.as_str(), when.hour()), ("Alpha", 8));
        let (repeated, day, times) = report.most_repeated.clone().unwrap();
        assert_eq!((repeated.name.as_str(), day.day(), times), ("Alpha", 12, 3));
        // Ada was first heard last week; Bo is new, Cy was only skipped.
        assert_eq!(report.new_artists, 1);
        assert_eq!(report.new_artist_names, ["Bo"]);

        let bars: Vec<_> = report
            .timeline
            .iter()
            .map(|bar| (bar.label.as_str(), bar.ms / MINUTE))
            .collect();
        assert_eq!(
            bars,
            [
                ("Sun", 0),
                ("Mon", 0),
                ("Tue", 0),
                ("Wed", 12),
                ("Thu", 30),
                ("Fri", 3),
                ("Sat", 0)
            ]
        );
    }

    #[test]
    fn an_artist_played_before_listens_were_kept_is_not_new() {
        let mut tracks = library();
        tracks.get_mut(&3).unwrap().play_count = 4;
        let listens = vec![listen(3, at(6, 13, 21, 0), 30, ListenEnd::Finished)];
        let report = report(
            Period::Week,
            at(6, 15, 12, 0),
            &listens,
            &tracks,
            &history(&listens),
        );
        assert_eq!(report.new_artists, 0);
    }

    #[test]
    fn a_year_is_told_month_by_month_with_each_months_top_artist() {
        let tracks = library();
        let listens = vec![
            listen(1, at(1, 3, 9, 0), 5, ListenEnd::Finished),
            listen(3, at(3, 20, 9, 0), 50, ListenEnd::Finished),
            listen(1, at(3, 21, 9, 0), 20, ListenEnd::Finished),
        ];
        let report = report(
            Period::Year,
            at(4, 2, 12, 0),
            &listens,
            &tracks,
            &history(&listens),
        );
        let months: Vec<_> = report
            .months
            .iter()
            .map(|month| {
                (
                    month.label.as_str(),
                    month.ms / MINUTE,
                    month.top_artist.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            months,
            [
                ("January 2024", 5, Some("Ada")),
                ("February 2024", 0, None),
                ("March 2024", 70, Some("Bo")),
                ("April 2024", 0, None),
            ]
        );
        assert_eq!(report.biggest_month().unwrap().label, "March 2024");
        assert_eq!(report.timeline.len(), 4);
        assert_eq!(report.timeline[2].label, "Mar");
        assert_eq!((report.longest_streak, report.current_streak), (2, 0));
        assert_eq!(report.first_play.unwrap().0.name, "Alpha");
    }

    #[test]
    fn a_listen_that_runs_into_the_period_is_told_by_name() {
        // Started at 23:55 the day before the week: 5 minutes of it are in.
        let listens = vec![listen(1, at(6, 8, 23, 55), 10, ListenEnd::Finished)];
        let report = report(
            Period::Week,
            at(6, 15, 12, 0),
            &listens,
            &library(),
            &history(&listens),
        );
        assert_eq!(report.listened_ms, 5 * MINUTE);
        assert_eq!(report.previous_ms, Some(5 * MINUTE));
        assert_eq!((report.plays, report.previous_plays), (0, Some(1)));
        let top = &report.top_tracks[0];
        assert_eq!(
            (top.name.as_str(), top.detail.as_deref(), top.ms),
            ("Alpha", Some("Ada"), 5 * MINUTE)
        );
        assert_eq!(report.top_artists[0].name, "Ada");
        assert_eq!(report.top_albums[0].name, "First");
    }

    #[test]
    fn what_was_heard_as_much_is_ranked_the_same_way_every_time() {
        let mut tracks = library();
        for id in 10..30 {
            tracks.insert(id, track(id, "Same", "Ada", "First"));
        }
        let listens: Vec<_> = (10..30)
            .rev()
            .flat_map(|id| {
                [
                    listen(id, at(6, 12, 8, 0), 2, ListenEnd::Finished),
                    listen(id, at(6, 12, 9, 0), 2, ListenEnd::Finished),
                    listen(id, at(6, 12, 10, 0), 0, ListenEnd::Skipped),
                ]
            })
            .collect();
        let report = report(
            Period::Week,
            at(6, 15, 12, 0),
            &listens,
            &tracks,
            &history(&listens),
        );
        let ids = |entries: &[Entry]| -> Vec<i64> {
            entries.iter().filter_map(|entry| entry.track_id).collect()
        };
        assert_eq!(ids(&report.top_tracks), (10..30).collect::<Vec<_>>());
        assert_eq!(ids(&report.most_skipped), [10, 11, 12, 13, 14]);
        assert_eq!(
            report.most_repeated.map(|(entry, _, times)| (entry.track_id, times)),
            Some((Some(10), 2))
        );
    }

    #[test]
    fn nothing_heard_tells_nothing() {
        let report = report(
            Period::Month,
            at(6, 15, 12, 0),
            &[],
            &library(),
            &HashMap::new(),
        );
        assert_eq!(report.listened_ms, 0);
        assert_eq!(report.timeline.len(), 30);
        assert!(report.top_tracks.is_empty() && report.peak_day.is_none());
        assert_eq!(report.top_artist_share, None);
        assert_eq!(report.favourite_weekday, None);
    }
}
