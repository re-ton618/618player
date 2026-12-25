//! The day's mixes: playlists the app makes by itself out of what was
//! listened to and what the tracks sound like. [`build`] is a function
//! of the library, the listening history, the analysis and the date, and
//! of nothing else: it reads no clock, no file and no database.
//!
//! A mix is a rule that says which tracks may be in it and how much each
//! is wanted ([`Rule`]), and a draw among them: the same all day, since
//! the chance is seeded by the date and only what was heard before today
//! counts, and another tomorrow. A rule with fewer tracks than its
//! minimum makes no mix; what it lacks is told instead ([`Awaited`]).
//!
//! Tracks whose files are gone are in none. A track skipped again and
//! again is wanted less, and one a mix already has goes into the next
//! only where that would be thin without it: the mixes are made in the
//! order of [`Rule`]'s rules, the ones nearest the listener first.

mod order;
mod random;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, NaiveDate};

use super::listens::Listen;
use super::{values, Track};
use crate::audio::analysis::Features;
use order::Placed;
use random::Random;

/// How many tracks a mix has when its rule allows as many.
const MIX_SIZE: usize = 30;
/// How many mixes a day has at most: a handful, the nearest first.
const MOST_MIXES: usize = 10;
/// How many tracks of one artist, and off one album, a mix takes while
/// others are to be had.
const MOST_OF_AN_ARTIST: usize = 4;
const MOST_OF_AN_ALBUM: usize = 3;
/// A mix this long is not filled up with tracks another of the day's
/// mixes has: it is shorter rather than the same songs again.
const FULL_ENOUGH: usize = 20;
/// A mix that shares more than this share of its tracks with one before
/// it says nothing new, and is not shown.
const MOST_SHARED: f32 = 0.5;
/// From this many skips on, a track is wanted less.
const SKIPS_THAT_COUNT: u32 = 2;

const DAY_MS: i64 = 86_400_000;
/// "Lately", for what was played and for what sounds like it.
const LATELY_DAYS: i64 = 14;
/// What On Repeat and Recently Added look back over.
const MONTH_DAYS: i64 = 30;
/// How long a track loved once went unheard to be dug out again.
const FORGOTTEN_DAYS: i64 = 60;

/// How many songs each rule needs to make a mix.
const LEAST_ON_REPEAT: usize = 8;
const LEAST_LIKE_LATELY: usize = 10;
const LEAST_REDISCOVER: usize = 8;
const LEAST_RECENTLY_ADDED: usize = 8;
const LEAST_OF_A_GENRE: usize = 12;
const LEAST_BY_SOUND: usize = 10;
const LEAST_OF_A_DECADE: usize = 12;
const LEAST_UNHEARD: usize = 12;

/// The plays On Repeat asks of a track in the last month, and Dig Up of
/// one in all.
const REPEATED_PLAYS: u32 = 2;
const LOVED_PLAYS: u32 = 3;
/// How many tracks played lately, and analysed, tell what the listener
/// has been playing; and how many of the nearest to them are drawn from.
const LEAST_PLAYED_LATELY: usize = 5;
const MOST_PLAYED_LATELY: usize = 50;
const NEAREST_DRAWN_FROM: usize = 60;
/// How many genres get a mix.
const GENRE_MIXES: usize = 2;

/// The energy a calm track has at most, and an energetic one at least
/// ([`Features::energy`]).
const CALM_ENERGY: f32 = 0.42;
const ENERGETIC_ENERGY: f32 = 0.70;
/// Steps a minute to run to, and the energy asked with them. A tempo
/// told at half of it is the same pace ([`Features::tempo_gap`]) where
/// the song drives as one at the full pace does, which takes more energy
/// to tell: a slow song is at half the pace, too.
const RUNNING_BPM: (f32, f32) = (150.0, 185.0);
const RUNNING_ENERGY: f32 = 0.55;
const RUNNING_ENERGY_AT_HALF: f32 = 0.62;
/// What is easy to work to: neither sleepy nor loud, and even, its quiet
/// and loud parts no further apart than this many dB.
const FOCUS_ENERGY: (f32, f32) = (0.30, 0.60);
const FOCUS_RANGE_DB: f32 = 5.0;

/// Which mix, and the rule it is made by. In the order they are made in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Rule {
    /// Played at least twice in the last month, the most played wanted
    /// most.
    OnRepeat,
    /// Not played lately, and sounding like what was: nearest in energy,
    /// brightness, level and evenness to the tracks of the last two weeks.
    LikeLately,
    /// Played three times or more, and not once in two months.
    Rediscover,
    /// Added in the last month.
    RecentlyAdded,
    /// A genre the listener plays most, by its name as the tags have it.
    Genre(String),
    /// Low energy.
    Calm,
    /// High energy.
    Energetic,
    /// A pace to run to, with the energy for it.
    Running,
    /// Moderate energy at an even level.
    Focus,
    /// A decade, by its first year: another each day.
    Decade(u32),
    /// Never played, and never skipped.
    Unheard,
}

impl Rule {
    pub(crate) fn title(&self) -> String {
        match self {
            Self::OnRepeat => "On Repeat".to_owned(),
            Self::LikeLately => "More Like Lately".to_owned(),
            Self::Rediscover => "Dig Up".to_owned(),
            Self::RecentlyAdded => "Fresh In".to_owned(),
            Self::Genre(genre) => format!("{genre} Mix"),
            Self::Calm => "Calm".to_owned(),
            Self::Energetic => "Energy".to_owned(),
            Self::Running => "Running".to_owned(),
            Self::Focus => "Focus".to_owned(),
            Self::Decade(decade) => format!("The {decade}s"),
            Self::Unheard => "Unheard".to_owned(),
        }
    }

    /// What the mix is made of, in a line.
    pub(crate) fn about(&self) -> String {
        match self {
            Self::OnRepeat => "What you played most this month".to_owned(),
            Self::LikeLately => "Sounds like what you have been playing".to_owned(),
            Self::Rediscover => "Loved once, not played in two months".to_owned(),
            Self::RecentlyAdded => "Added in the last month".to_owned(),
            Self::Genre(genre) => format!("{genre}, your favourites first"),
            Self::Calm => "Quiet, slow-moving songs".to_owned(),
            Self::Energetic => "Loud, busy, bright songs".to_owned(),
            Self::Running => "150 to 185 steps a minute".to_owned(),
            Self::Focus => "Even and unhurried".to_owned(),
            Self::Decade(decade) => format!("From {decade} to {}", decade + 9),
            Self::Unheard => "Songs you have never played".to_owned(),
        }
    }

    /// What the rule counts, for telling how far it is from a mix.
    fn counted(&self) -> &'static str {
        match self {
            Self::OnRepeat => "songs played twice this month",
            Self::LikeLately => "analysed songs played in the last two weeks",
            Self::Rediscover => "songs played three times and then left for two months",
            Self::RecentlyAdded => "songs added this month",
            Self::Genre(_) => "songs of one genre",
            Self::Calm => "analysed songs that are calm",
            Self::Energetic => "analysed songs with high energy",
            Self::Running => "analysed songs at a running pace",
            Self::Focus => "analysed songs that are even and unhurried",
            Self::Decade(_) => "songs of one decade",
            Self::Unheard => "songs never played",
        }
    }

    /// Names the rule where it is kept, and its chance: another for
    /// each mix of a day.
    pub(crate) fn slug(&self) -> String {
        match self {
            Self::OnRepeat => "on-repeat".to_owned(),
            Self::LikeLately => "like-lately".to_owned(),
            Self::Rediscover => "rediscover".to_owned(),
            Self::RecentlyAdded => "recently-added".to_owned(),
            // As the tags spell it: it is the mix's title.
            Self::Genre(genre) => format!("genre:{genre}"),
            Self::Calm => "calm".to_owned(),
            Self::Energetic => "energetic".to_owned(),
            Self::Running => "running".to_owned(),
            Self::Focus => "focus".to_owned(),
            Self::Decade(decade) => format!("decade:{decade}"),
            Self::Unheard => "unheard".to_owned(),
        }
    }

    pub(crate) fn from_slug(slug: &str) -> Option<Self> {
        Some(match slug {
            "on-repeat" => Self::OnRepeat,
            "like-lately" => Self::LikeLately,
            "rediscover" => Self::Rediscover,
            "recently-added" => Self::RecentlyAdded,
            "calm" => Self::Calm,
            "energetic" => Self::Energetic,
            "running" => Self::Running,
            "focus" => Self::Focus,
            "unheard" => Self::Unheard,
            other => match other.split_once(':')? {
                ("genre", genre) if !genre.is_empty() => Self::Genre(genre.to_owned()),
                ("decade", decade) => Self::Decade(decade.parse().ok()?),
                _ => return None,
            },
        })
    }

    /// Names its chance, whatever case the genre's tags are in.
    fn seed(&self) -> String {
        self.slug().to_lowercase()
    }
}

/// One of the day's mixes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mix {
    pub(crate) rule: Rule,
    /// Its tracks, in the order they play in.
    pub(crate) tracks: Vec<i64>,
    /// Up to four of them off different albums, to make its cover of.
    pub(crate) cover: Vec<i64>,
}

/// A rule that made no mix: how many songs it has of those it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Awaited {
    pub(crate) title: String,
    /// What the songs are, as [`Rule::counted`] words it.
    pub(crate) counted: &'static str,
    pub(crate) has: usize,
    pub(crate) needs: usize,
}

/// The mixes of a day, and what the rules that made none wait for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mixes {
    pub(crate) day: NaiveDate,
    pub(crate) mixes: Vec<Mix>,
    /// The nearest to its minimum first.
    pub(crate) awaited: Vec<Awaited>,
}

/// What the listens before a day tell of one track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Heard {
    /// Listens that counted as a play.
    pub(crate) plays: u32,
    /// Those of the last month, and of the last two weeks.
    pub(crate) plays_this_month: u32,
    pub(crate) plays_lately: u32,
    /// Times it was left before it counted.
    pub(crate) skips: u32,
    /// When it was last played, in local milliseconds.
    pub(crate) last_played_ms: Option<i64>,
}

/// What `listens` tell of each track up to the start of `day`. Today's
/// listens are left out: the mixes of a day do not shift under the
/// listener as they play them.
pub(crate) fn heard(listens: &[Listen], day: NaiveDate) -> HashMap<i64, Heard> {
    let today = start_ms(day);
    let mut heard: HashMap<i64, Heard> = HashMap::new();
    for listen in listens {
        let at = listen.started.local_ms();
        if at >= today {
            continue;
        }
        let track = heard.entry(listen.track_id).or_default();
        if listen.counted {
            track.plays += 1;
            if at >= today - MONTH_DAYS * DAY_MS {
                track.plays_this_month += 1;
            }
            if at >= today - LATELY_DAYS * DAY_MS {
                track.plays_lately += 1;
            }
            track.last_played_ms = track.last_played_ms.max(Some(at));
        } else if listen.skipped() {
            track.skips += 1;
        }
    }
    heard
}

/// [`heard`] of a day, kept from one making of the day's mixes to the
/// next, so that every listen is read for it once. It holds until a
/// listen it counts is told of, or given to another track.
pub(crate) struct HeardBefore {
    pub(crate) day: NaiveDate,
    pub(crate) tracks: HashMap<i64, Heard>,
}

impl HeardBefore {
    /// Whether `listen` is one of those it counts: it started before the
    /// day did.
    pub(crate) fn counts(&self, listen: &Listen) -> bool {
        listen.started.local_ms() < start_ms(self.day)
    }
}

/// Midnight at the start of `day`, in milliseconds on the wall clock.
fn start_ms(day: NaiveDate) -> i64 {
    day.and_time(chrono::NaiveTime::MIN)
        .and_utc()
        .timestamp_millis()
}

/// A track that may be in a mix, with what is known of it.
struct Song<'a> {
    track: &'a Track,
    heard: Heard,
    features: Option<&'a Features>,
}

impl Song<'_> {
    /// How much less a track is wanted for having been skipped: nothing
    /// less for one skip, a third less for five among twenty plays, and
    /// a hundredth of one never played through and skipped nine times.
    fn fondness(&self) -> f32 {
        if self.heard.skips < SKIPS_THAT_COUNT {
            return 1.0;
        }
        let plays = self.heard.plays as f32 + 1.0;
        let kept = plays / (plays + self.heard.skips as f32);
        kept * kept
    }

    /// Played before, wanted a little more by the mixes that are not
    /// about plays.
    fn liked(&self) -> f32 {
        1.0 + (1.0 + self.heard.plays as f32).ln()
    }
}

/// A rule's songs: where each is among the [`Song`]s, and how much it is
/// wanted.
type Pool = Vec<(usize, f32)>;

/// The mixes of `day` out of the tracks of `tracks` that are there, what
/// `heard` tells of them ([`heard`]) and what `features` they have.
///
/// `kept` are mixes already made for this day. A full one stays as it
/// is, so that an analysis going on through the day adds mixes without
/// changing the ones on show; one that is short, or lost a track, is
/// made again of what there is by now. The genres and the decade they
/// are of stay the day's, whatever a scan brings in meanwhile.
pub(crate) fn build<'a>(
    tracks: impl IntoIterator<Item = &'a Track>,
    heard: &HashMap<i64, Heard>,
    features: &HashMap<i64, Features>,
    day: NaiveDate,
    kept: &[Mix],
) -> Mixes {
    let mut songs: Vec<Song<'_>> = tracks
        .into_iter()
        .filter(|track| track.present)
        .map(|track| Song {
            track,
            heard: heard.get(&track.id).copied().unwrap_or_default(),
            features: features.get(&track.id),
        })
        .collect();
    // Whatever order they came in, the day's draw is the same.
    songs.sort_unstable_by_key(|song| song.track.id);
    let places: HashMap<i64, usize> = songs
        .iter()
        .enumerate()
        .map(|(place, song)| (song.track.id, place))
        .collect();

    let mut mixes: Vec<Mix> = Vec::new();
    let mut awaited = Vec::new();
    let rules = rules(&songs, day, kept);
    // What the mixes that stay have is theirs: a mix made beside them
    // now, as more is analysed, leaves it to them.
    let mut used: HashSet<i64> = kept
        .iter()
        .filter(|mix| {
            rules
                .iter()
                .any(|(rule, least, _)| *rule == mix.rule && stays(mix, *least, &places))
        })
        .flat_map(|mix| mix.tracks.iter().copied())
        .collect();
    for (rule, least, pool) in rules {
        if mixes.len() >= MOST_MIXES {
            break;
        }
        let mix = kept
            .iter()
            .find(|mix| mix.rule == rule && stays(mix, least, &places))
            .map(|mix| mix.tracks.clone());
        let mix = match mix {
            Some(tracks) => Some(Mix {
                cover: cover(&songs, &places, &tracks),
                rule: rule.clone(),
                tracks,
            }),
            None if pool.len() >= least => {
                let picked = draw(&songs, &pool, &used, least, Random::of(day, &rule.seed()));
                let tracks = arrange(&songs, &picked);
                let shared = |before: &Mix| {
                    let shared = tracks.iter().filter(|id| before.tracks.contains(id)).count();
                    shared as f32 > MOST_SHARED * tracks.len() as f32
                };
                (tracks.len() >= least && !mixes.iter().any(shared)).then(|| Mix {
                    cover: cover(&songs, &places, &tracks),
                    rule: rule.clone(),
                    tracks,
                })
            }
            None => None,
        };
        match mix {
            Some(mix) => {
                used.extend(mix.tracks.iter().copied());
                mixes.push(mix);
            }
            None => awaited.push(Awaited {
                title: rule.title(),
                counted: rule.counted(),
                has: pool.len().min(least.saturating_sub(1)),
                needs: least,
            }),
        }
    }
    awaited.sort_by(|one, other| {
        // The share of its minimum each has, the fullest first.
        (other.has * one.needs).cmp(&(one.has * other.needs))
    });
    Mixes {
        day,
        mixes,
        awaited,
    }
}

/// Whether a mix made earlier in the day stays as it is: it is as long
/// as a mix is when it is not filled up, and all of it is still there.
fn stays(mix: &Mix, least: usize, places: &HashMap<i64, usize>) -> bool {
    mix.tracks.len() >= FULL_ENOUGH.max(least)
        && mix.tracks.iter().all(|id| places.contains_key(id))
}

/// Every rule that could make a mix of `songs` on `day`, in the order
/// the mixes are made in: its kind, its minimum and its songs. The
/// genres and the decade are those of `kept`, where it has them.
fn rules(songs: &[Song<'_>], day: NaiveDate, kept: &[Mix]) -> Vec<(Rule, usize, Pool)> {
    let today = start_ms(day);
    // The song at `place`, wanted this much but for its skips.
    let weighed = |place: usize, wanted: f32| {
        let weight = wanted * songs[place].fondness();
        (weight > 0.0).then_some((place, weight))
    };
    let pool = |wanted: &dyn Fn(&Song<'_>) -> Option<f32>| -> Pool {
        songs
            .iter()
            .enumerate()
            .filter_map(|(place, song)| weighed(place, wanted(song)?))
            .collect()
    };
    let sound = |wanted: &dyn Fn(&Features) -> Option<f32>| -> Pool {
        pool(&|song| Some(wanted(song.features?)? * song.liked()))
    };
    let mut rules = Vec::new();

    rules.push((
        Rule::OnRepeat,
        LEAST_ON_REPEAT,
        pool(&|song| {
            let plays = song.heard.plays_this_month;
            (plays >= REPEATED_PLAYS).then_some((plays * plays) as f32)
        }),
    ));
    rules.push((Rule::LikeLately, LEAST_LIKE_LATELY, like_lately(songs)));
    rules.push((
        Rule::Rediscover,
        LEAST_REDISCOVER,
        pool(&|song| {
            let forgotten = song
                .heard
                .last_played_ms
                .is_some_and(|last| last < today - FORGOTTEN_DAYS * DAY_MS);
            (forgotten && song.heard.plays >= LOVED_PLAYS).then_some(song.heard.plays as f32)
        }),
    ));
    rules.push((
        Rule::RecentlyAdded,
        LEAST_RECENTLY_ADDED,
        pool(&|song| {
            // When the file was last written is when the library says
            // it was added (its Recently Added list goes by it too).
            let added = song.track.modified_ns / 1_000_000;
            let fresh = added >= today - MONTH_DAYS * DAY_MS;
            // Not yet played through, wanted twice as much.
            fresh.then_some(if song.heard.plays == 0 { 2.0 } else { 1.0 })
        }),
    ));
    for (genre, places) in genres(songs, kept) {
        rules.push((
            Rule::Genre(genre.to_owned()),
            LEAST_OF_A_GENRE,
            places
                .into_iter()
                .filter_map(|place| weighed(place, songs[place].liked()))
                .collect(),
        ));
    }
    rules.push((
        Rule::Calm,
        LEAST_BY_SOUND,
        // The calmer, the more wanted.
        sound(&|features| {
            (features.energy <= CALM_ENERGY).then_some(0.05 + CALM_ENERGY - features.energy)
        }),
    ));
    rules.push((
        Rule::Energetic,
        LEAST_BY_SOUND,
        sound(&|features| {
            (features.energy >= ENERGETIC_ENERGY)
                .then_some(0.05 + features.energy - ENERGETIC_ENERGY)
        }),
    ));
    rules.push((
        Rule::Running,
        LEAST_BY_SOUND,
        sound(&|features| {
            let tempo = features.tempo()?;
            let (slowest, fastest) = RUNNING_BPM;
            let paced = |tempo: f32| (slowest..=fastest).contains(&tempo);
            let runs = (paced(tempo) && features.energy >= RUNNING_ENERGY)
                || (paced(tempo * 2.0) && features.energy >= RUNNING_ENERGY_AT_HALF);
            runs.then_some(1.0)
        }),
    ));
    rules.push((
        Rule::Focus,
        LEAST_BY_SOUND,
        sound(&|features| {
            let (least, most) = FOCUS_ENERGY;
            ((least..=most).contains(&features.energy)
                && features.loudness_range_db <= FOCUS_RANGE_DB)
                .then_some(1.0)
        }),
    ));
    if let Some(decade) = decade(songs, day, kept) {
        rules.push((
            Rule::Decade(decade),
            LEAST_OF_A_DECADE,
            pool(&|song| (decade_of(song.track)? == decade).then_some(song.liked())),
        ));
    }
    rules.push((
        Rule::Unheard,
        LEAST_UNHEARD,
        pool(&|song| (song.heard.plays == 0 && song.heard.skips == 0).then_some(1.0)),
    ));
    rules
}

/// The first year of the decade a track is of.
fn decade_of(track: &Track) -> Option<u32> {
    track
        .year
        .filter(|year| (1900..=2999).contains(year))
        .map(|year| year - year % 10)
}

/// The genres that get a mix, each with where its songs are: those with
/// songs enough, the most played first and then the largest, as the tags
/// of their first track spell them. A song's genre is put in lower case
/// here, once, and nowhere else.
///
/// The genres the mixes of `kept` are of come before any other while
/// they have songs enough, as those mixes spell them: a genre that a
/// scan brings in during the day takes the place of none on show.
fn genres<'a>(songs: &[Song<'a>], kept: &'a [Mix]) -> Vec<(&'a str, Vec<usize>)> {
    /// What the songs of one genre come to.
    struct Genre<'a> {
        name: &'a str,
        songs: Vec<usize>,
        plays: u32,
    }
    // By the genre in lower case.
    let mut found: HashMap<String, Genre<'a>> = HashMap::new();
    // A song of several genres counts whole for each.
    for (place, song) in songs.iter().enumerate() {
        for name in song.track.genres() {
            let genre = found.entry(name.to_lowercase()).or_insert(Genre {
                name,
                songs: Vec::new(),
                plays: 0,
            });
            // Named twice, the song is of it once.
            if genre.songs.last() != Some(&place) {
                genre.songs.push(place);
                genre.plays += song.heard.plays;
            }
        }
    }
    let mut chosen = Vec::with_capacity(GENRE_MIXES);
    for mix in kept {
        if let Rule::Genre(name) = &mix.rule
            && let Some(genre) = found.remove(&name.to_lowercase())
            && genre.songs.len() >= LEAST_OF_A_GENRE
        {
            chosen.push((name.as_str(), genre.songs));
        }
    }
    chosen.truncate(GENRE_MIXES);
    let mut ranked: Vec<(String, Genre<'a>)> = found
        .into_iter()
        .filter(|(_, genre)| genre.songs.len() >= LEAST_OF_A_GENRE)
        .collect();
    ranked.sort_by(|(one, genre), (other, other_genre)| {
        other_genre
            .plays
            .cmp(&genre.plays)
            .then(other_genre.songs.len().cmp(&genre.songs.len()))
            .then(one.cmp(other))
    });
    let ranked = ranked.into_iter().map(|(_, genre)| (genre.name, genre.songs));
    chosen.extend(ranked.take(GENRE_MIXES - chosen.len()));
    chosen
}

/// The decade of `day`: one of those with songs enough, another each
/// day. None when no decade has. The decade a mix of `kept` is of stays
/// the day's while it has songs enough: one more decade with songs
/// enough, brought in by a scan, would give the turn to another.
fn decade(songs: &[Song<'_>], day: NaiveDate, kept: &[Mix]) -> Option<u32> {
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for song in songs {
        if let Some(decade) = decade_of(song.track) {
            *counts.entry(decade).or_default() += 1;
        }
    }
    let mut decades: Vec<u32> = counts
        .into_iter()
        .filter(|(_, songs)| *songs >= LEAST_OF_A_DECADE)
        .map(|(decade, _)| decade)
        .collect();
    decades.sort_unstable();
    let held = kept.iter().find_map(|mix| match mix.rule {
        Rule::Decade(decade) => decades.contains(&decade).then_some(decade),
        _ => None,
    });
    if held.is_some() || decades.is_empty() {
        return held;
    }
    // One after the other, so that none comes twice before the rest.
    let turn = day.num_days_from_ce().unsigned_abs() as usize % decades.len();
    Some(decades[turn])
}

/// Where a track is among sounds: its energy, its brightness in octaves,
/// its level and its evenness, each scaled so that what is far in one is
/// about as far as in another.
fn sounding(features: &Features) -> [f32; 4] {
    [
        features.energy / 0.15,
        (features.brightness_hz.max(50.0) / 1000.0).log2() / 0.5,
        features.loudness_db / 4.0,
        features.loudness_range_db / 3.0,
    ]
}

/// The songs that sound like what was played lately, and were not: each
/// by how near it is to the three of those it is nearest to.
fn like_lately(songs: &[Song<'_>]) -> Pool {
    let mut lately: Vec<(&Song<'_>, [f32; 4])> = songs
        .iter()
        .filter(|song| song.heard.plays_lately > 0)
        .filter_map(|song| Some((song, sounding(song.features?))))
        .collect();
    if lately.len() < LEAST_PLAYED_LATELY {
        return Vec::new();
    }
    lately.sort_by(|(one, _), (other, _)| {
        (other.heard.last_played_ms, other.track.id).cmp(&(one.heard.last_played_ms, one.track.id))
    });
    lately.truncate(MOST_PLAYED_LATELY);

    let mut near: Vec<(usize, f32)> = songs
        .iter()
        .enumerate()
        .filter(|(_, song)| song.heard.plays_lately == 0)
        .filter_map(|(place, song)| {
            let here = sounding(song.features?);
            let gaps = lately.iter().map(|(_, there)| {
                here.iter()
                    .zip(there)
                    .map(|(one, other)| (one - other) * (one - other))
                    .sum::<f32>()
                    .sqrt()
            });
            Some((place, mean_of_least_three(gaps)))
        })
        .collect();
    near.sort_by(|(place, gap), (other_place, other_gap)| {
        gap.total_cmp(other_gap).then(place.cmp(other_place))
    });
    near.truncate(NEAREST_DRAWN_FROM);
    near.into_iter()
        .map(|(place, gap)| (place, songs[place].fondness() / (0.25 + gap)))
        .collect()
}

/// The mean of the three least of `gaps`, or of them all when they are
/// fewer, summed from the least up.
fn mean_of_least_three(gaps: impl Iterator<Item = f32>) -> f32 {
    let mut least = [0.0f32; 3];
    let mut kept = 0;
    for gap in gaps {
        // In order: before the first of those kept that is larger.
        let at = least[..kept]
            .iter()
            .position(|other| gap.total_cmp(other).is_lt())
            .unwrap_or(kept);
        if at < least.len() {
            kept = (kept + 1).min(least.len());
            least[at..kept].rotate_right(1);
            least[at] = gap;
        }
    }
    least[..kept].iter().sum::<f32>() / kept as f32
}

/// Draws a mix out of `pool`: each song by how much it is wanted, and no
/// more of one artist or one album than a mix takes. A song another mix
/// has (`used`) is taken only where the mix would be thin without it
/// ([`FULL_ENOUGH`]), and one artist more often only where it would fall
/// short of `least`.
fn draw(
    songs: &[Song<'_>],
    pool: &Pool,
    used: &HashSet<i64>,
    least: usize,
    random: Random,
) -> Vec<usize> {
    // A weighted draw without putting back: the largest of u^(1/w).
    let mut drawn: Vec<(usize, f32)> = pool
        .iter()
        .map(|&(place, weight)| {
            (
                place,
                random.unit(songs[place].track.id).ln() / weight.max(f32::MIN_POSITIVE),
            )
        })
        .collect();
    drawn.sort_by(|(place, key), (other_place, other_key)| {
        other_key.total_cmp(key).then(place.cmp(other_place))
    });

    let mut picked = Vec::with_capacity(MIX_SIZE);
    let mut artists: HashMap<&str, usize> = HashMap::new();
    let mut albums: HashMap<&str, usize> = HashMap::new();
    // First the songs no other mix has, up to a whole mix; then the ones
    // one has, up to a mix that is full enough.
    for (shared, most) in [(false, MIX_SIZE), (true, FULL_ENOUGH.max(least))] {
        for &(place, _) in &drawn {
            if picked.len() >= most {
                break;
            }
            let track = songs[place].track;
            if used.contains(&track.id) != shared {
                continue;
            }
            // Of several artists, it is one more of each.
            let by = || values::split(track.artists_key());
            let album = albums.entry(track.album_identity()).or_default();
            let full = by().any(|artist| {
                artists.get(artist).is_some_and(|&songs| songs >= MOST_OF_AN_ARTIST)
            }) || (!track.album_identity().is_empty() && *album >= MOST_OF_AN_ALBUM);
            if !full {
                for (at, artist) in by().enumerate() {
                    if !by().take(at).any(|before| before == artist) {
                        *artists.entry(artist).or_default() += 1;
                    }
                }
                *album += 1;
                picked.push(place);
            }
        }
    }
    // Rather one artist too often than no mix.
    let short = least.saturating_sub(picked.len());
    let passed: Vec<usize> = drawn
        .iter()
        .map(|&(place, _)| place)
        .filter(|place| !picked.contains(place))
        .take(short)
        .collect();
    picked.extend(passed);
    picked
}

/// The tracks at `picked` in the order they play in ([`order`]).
fn arrange(songs: &[Song<'_>], picked: &[usize]) -> Vec<i64> {
    let placed: Vec<Placed<'_>> = picked
        .iter()
        .map(|&place| {
            let song = &songs[place];
            Placed {
                id: song.track.id,
                artists: song.track.artists_key(),
                album: song.track.album_identity(),
                features: song.features,
            }
        })
        .collect();
    order::arranged(&placed)
}

/// Up to four of `tracks` to make a cover of: the first off each album,
/// then whatever comes first if the albums are fewer.
fn cover(songs: &[Song<'_>], places: &HashMap<i64, usize>, tracks: &[i64]) -> Vec<i64> {
    const TILES: usize = 4;
    let mut albums: HashSet<&str> = HashSet::new();
    let mut cover: Vec<i64> = tracks
        .iter()
        .copied()
        .filter(|id| {
            let album = songs[places[id]].track.album_identity();
            !album.is_empty() && albums.insert(album)
        })
        .take(TILES)
        .collect();
    for &id in tracks {
        if cover.len() >= TILES {
            break;
        }
        if !cover.contains(&id) {
            cover.push(id);
        }
    }
    cover
}
