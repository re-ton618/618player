//! What is typed into a search: words, and filters among them.
//!
//! ```text
//! artist:bjork year:1990-1999 genre:"post rock" rating:>=4 fav -live
//! ```
//!
//! Words that follow one another are looked for as they are typed, one
//! after the other in one tag ([`Words`]). A filter asks one field
//! ([`Field`]) for text, a number or a time, and everything typed has to
//! hold. A minus before a word or a filter leaves out what it finds; one
//! with no letter or digit behind it is punctuation. A name
//! before a colon that is no filter's is a word like any other; `fav` is a
//! filter without one, and in quotes a word.
//!
//! A list is searched at every key, so what is not typed to its end holds
//! back nothing: `artist:` alone finds everything, and `year:199` the
//! nineties.

use chrono::NaiveDate;

use super::Moment;
use super::rules::{Condition, Field, Kind, Rules, Sieve, Test};
use super::search::Words;
use super::track::Track;

/// No song has more.
const MOST_STARS: u32 = 5;

/// A filter as it is typed, before its colon.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) name: &'static str,
    /// What else it answers to.
    also: &'static [&'static str],
    pub(crate) field: Field,
    /// What it finds, said beside its name.
    pub(crate) finds: &'static str,
    /// What its value is, for one that cannot be read; nothing where any
    /// text is one.
    takes: &'static str,
}

/// Every filter, in the order they are offered.
pub(crate) const FILTERS: [Filter; 13] = [
    filter("artist", &[], Field::Artist, "By an artist", ""),
    filter("album", &[], Field::Album, "Of an album", ""),
    filter("title", &[], Field::Title, "By its title", ""),
    filter("genre", &[], Field::Genre, "Of a genre", ""),
    filter("year", &[], Field::Year, "From a year or some years", "a year, as 1990 or 1990-1999"),
    filter("rating", &["stars"], Field::Rating, "With so many stars", "0 to 5 stars, as 4 or >=3"),
    filter("fav", &["favourite", "favorite"], Field::Favourite, "A favourite", "yes or no"),
    filter("plays", &[], Field::Plays, "Listened to so often", "a number, as 5 or >10"),
    filter(
        "played",
        &["lastplayed", "last-played"],
        Field::LastPlayed,
        "Last played then",
        "days or a date, as 30d, today, never or 2024-05",
    ),
    filter(
        "changed",
        &["filechanged", "file-changed"],
        Field::FileChanged,
        "File changed then",
        "days or a date, as 30d, today or 2024-05",
    ),
    filter("length", &["time", "duration"], Field::Length, "So long", "a time, as 3:30 or >5:00"),
    filter("format", &[], Field::Format, "Of a file format", ""),
    filter("albumartist", &["album-artist"], Field::AlbumArtist, "On an artist's albums", ""),
];

const fn filter(
    name: &'static str,
    also: &'static [&'static str],
    field: Field,
    finds: &'static str,
    takes: &'static str,
) -> Filter {
    Filter {
        name,
        also,
        field,
        finds,
        takes,
    }
}

impl Filter {
    fn called(name: &str) -> Option<&'static Self> {
        FILTERS.iter().find(|filter| {
            let mut names = [filter.name].into_iter().chain(filter.also.iter().copied());
            names.any(|known| known.eq_ignore_ascii_case(name))
        })
    }

    /// Whether it says all without a value.
    pub(crate) fn alone(&self) -> bool {
        self.field.kind() == Kind::Flag
    }

    /// Whether `name` is the beginning of what it is called.
    pub(crate) fn begins(&self, name: &str) -> bool {
        let mut names = [self.name].into_iter().chain(self.also.iter().copied());
        names.any(|known| {
            known
                .get(..name.len())
                .is_some_and(|begun| begun.eq_ignore_ascii_case(name))
        })
    }
}

/// A word, a phrase in quotes or a filter, where it is in what was typed.
#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    start: usize,
    end: usize,
    /// It has a minus before it.
    not: bool,
    filter: Option<&'static Filter>,
    /// The filter's value is to be all of a tag (`=` before it).
    whole: bool,
    /// The word or the value, without its quotes.
    text: &'a str,
    quoted: bool,
}

fn tokens(typed: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(space) = typed[at..].find(|c: char| !c.is_whitespace()) {
        let start = at + space;
        let not = typed[start..].strip_prefix('-').is_some_and(|rest| {
            rest.starts_with('"') || until_space(rest).contains(char::is_alphanumeric)
        });
        let from = start + usize::from(not);
        let word = until_space(&typed[from..]);
        let named = word
            .split_once(':')
            .and_then(|(name, _)| Some((name.len() + 1, Filter::called(name)?)))
            .or_else(|| {
                // By its short name alone: "favorite" is in titles.
                let alone = |filter: &&Filter| filter.alone() && filter.name.eq_ignore_ascii_case(word);
                Some((word.len(), FILTERS.iter().find(alone)?))
            });
        let (filter, value) = match named {
            Some((name, filter)) => (Some(filter), from + name),
            None => (None, from),
        };
        let whole = filter.is_some() && typed[value..].starts_with('=');
        let value = value + usize::from(whole);
        let (text, quoted, end) = match typed[value..].strip_prefix('"') {
            // One that is not closed goes to the end: it is being typed.
            Some(rest) => match rest.find('"') {
                Some(close) => (&rest[..close], true, value + close + 2),
                None => (rest, true, typed.len()),
            },
            None => {
                let text = until_space(&typed[value..]);
                (text, false, value + text.len())
            }
        };
        tokens.push(Token {
            start,
            end,
            not,
            filter,
            whole,
            text,
            quoted,
        });
        at = end;
    }
    tokens
}

fn until_space(text: &str) -> &str {
    text.split(char::is_whitespace).next().unwrap_or_default()
}

/// What is being typed at the end of a search, for what it may become to
/// be offered.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unfinished<'a> {
    /// Everything before it, its minus included.
    pub(crate) before: &'a str,
    pub(crate) what: Typing<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Typing<'a> {
    /// A word, which may be the beginning of a filter's name.
    Word(&'a str),
    /// The value of a filter.
    Value(&'static Filter, &'a str),
}

/// What is typed at the end of `typed`; nothing after a space.
pub(crate) fn unfinished(typed: &str) -> Option<Unfinished<'_>> {
    let last = tokens(typed).pop()?;
    let closed = last.quoted && typed.ends_with('"') && !last.text.is_empty();
    if last.end != typed.len() || closed {
        return None;
    }
    let before = &typed[..last.start + usize::from(last.not)];
    let what = match last.filter {
        Some(filter) => Typing::Value(filter, last.text),
        None if last.quoted => return None,
        None => Typing::Word(last.text),
    };
    Some(Unfinished { before, what })
}

/// What is wrong with the first filter of `typed` whose value cannot be
/// read, and so asks nothing: what it takes.
pub(crate) fn unread(typed: &str) -> Option<String> {
    let (_, filter) = unread_filters(typed).next()?;
    Some(format!("{}: takes {}", filter.name, filter.takes))
}

/// The filters of `typed` whose values cannot be read, as they are typed.
pub(crate) fn unread_filters(typed: &str) -> impl Iterator<Item = (&str, &'static Filter)> {
    tokens(typed).into_iter().filter_map(move |token| {
        let filter = token.filter?;
        let says = !token.text.trim().is_empty() && !filter.takes.is_empty();
        (says && condition(filter, &token).is_none())
            .then(|| (&typed[token.start..token.end], filter))
    })
}

/// `value` as it is typed after a filter's colon: in quotes when it would
/// end at a space.
pub(crate) fn quoted(value: &str) -> String {
    let plain = value.replace('"', " ");
    if plain.contains(char::is_whitespace) || plain.starts_with('=') {
        format!("\"{}\"", plain.trim())
    } else {
        plain
    }
}

/// What was typed into a search, ready to be looked for in many tracks.
#[derive(Debug)]
pub(crate) struct Search {
    words: Vec<Words>,
    /// What none may be found of.
    without: Vec<Words>,
    /// The filters, when there are any.
    filters: Option<Sieve>,
    /// What they let through is another as the days go by.
    by_day: bool,
}

impl Search {
    pub(crate) fn of(typed: &str) -> Self {
        Self::at(typed, Moment::now())
    }

    /// `text` as it is, with nothing in it a filter.
    pub(crate) fn plain(text: &str) -> Self {
        Self {
            words: vec![Words::of(text)],
            without: Vec::new(),
            filters: None,
            by_day: false,
        }
    }

    /// What `typed` says at `now`.
    pub(crate) fn at(typed: &str, now: Moment) -> Self {
        let Parts {
            words,
            without,
            conditions,
        } = parts(typed);
        let mut without: Vec<Words> = without.into_iter().map(Words::of).collect();
        without.retain(|words| !matches!(words, Words::Everything));
        let rules = Rules {
            all: true,
            conditions,
        };
        Self {
            words: words.into_iter().map(Words::of).collect(),
            without,
            by_day: rules.follow_the_day(),
            filters: (!rules.conditions.is_empty()).then(|| Sieve::of(&rules, now)),
        }
    }

    /// Whether nothing was typed that holds anything back.
    pub(crate) fn finds_everything(&self) -> bool {
        self.filters.is_none()
            && self.without.is_empty()
            && self.words.iter().all(|words| matches!(words, Words::Everything))
    }

    /// Whether `track` is what was typed, be its file there or not.
    pub(crate) fn finds(&self, track: &Track) -> bool {
        self.words.iter().all(|words| words.finds(track))
            && !self.without.iter().any(|words| words.finds(track))
            && self.filters.as_ref().is_none_or(|filters| filters.lets(track))
    }

    /// Whether `name` alone is what was typed, for what goes by a name no
    /// tag has. A filter is of songs, and so is what is to be left out.
    pub(crate) fn finds_in(&self, name: &str) -> bool {
        self.filters.is_none()
            && self.without.is_empty()
            && self.words.iter().all(|words| words.finds_in(name))
    }

    /// Whether something called `name`, which is of `field`, is to be shown
    /// for any of `songs`, its own: one that is found, and unless a filter
    /// on that field asks for the name, not one that has it as a value of
    /// its own. With `genre:rock` that is the genre Rock, and not the
    /// others its songs are of too; and with `artist:"A feat. B"`, which no
    /// name is, both A and B.
    pub(crate) fn finds_for(&self, field: Field, name: &str, songs: &[&Track]) -> bool {
        let asked = self.filters.as_ref().is_none_or(|filters| filters.lets_name(field, name));
        let named = (!asked).then(|| Words::of(name));
        songs.iter().any(|song| {
            self.finds(song)
                && named
                    .as_ref()
                    .is_none_or(|named| !field.values(song, |value| named.is(value)))
        })
    }

    /// Whether it finds others as the days go by.
    pub(crate) fn follows_the_day(&self) -> bool {
        self.by_day
    }

    /// Whether what it finds changes with any of `fields`.
    pub(crate) fn follows(&self, fields: &[Field]) -> bool {
        self.filters.as_ref().is_some_and(|filters| filters.follows(fields))
    }
}

/// What is typed into a search, told apart.
#[derive(Default)]
struct Parts<'a> {
    words: Vec<&'a str>,
    /// What none may be found of.
    without: Vec<&'a str>,
    conditions: Vec<Condition>,
}

fn parts(typed: &str) -> Parts<'_> {
    let mut parts = Parts::default();
    let tokens = tokens(typed);
    // The words that follow one another so far.
    let mut run: Option<(usize, usize)> = None;
    for (at, token) in tokens.iter().enumerate() {
        let plain = !token.not && token.filter.is_none() && !token.quoted;
        if plain {
            // A minus that nothing follows yet.
            if token.text != "-" || at + 1 < tokens.len() {
                run = Some((run.map_or(token.start, |(start, _)| start), token.end));
            }
            continue;
        }
        parts.words.extend(run.take().map(|(start, end)| &typed[start..end]));
        match token.filter {
            Some(filter) => parts.conditions.extend(condition(filter, token)),
            None if token.not => parts.without.push(token.text),
            None => parts.words.push(token.text),
        }
    }
    parts.words.extend(run.map(|(start, end)| &typed[start..end]));
    parts
}

/// What a search for `typed` finds, as rules that may be kept.
pub(crate) fn rules(typed: &str) -> Rules {
    let Parts {
        words,
        without,
        mut conditions,
    } = parts(typed);
    let word = |not| {
        move |text: &str| Condition {
            field: Field::Any,
            not,
            test: Test::Has(text.trim().to_owned()),
        }
    };
    let says = |text: &&str| !matches!(Words::of(text), Words::Everything);
    let found = words.into_iter().filter(says).map(word(false));
    let left_out = without.into_iter().filter(says).map(word(true));
    conditions.splice(..0, found.chain(left_out));
    Rules {
        all: true,
        conditions,
    }
}

/// What a filter asks for; nothing while its value says nothing yet.
fn condition(filter: &Filter, token: &Token<'_>) -> Option<Condition> {
    let text = token.text.trim();
    let mut not = token.not;
    let test = match filter.field.kind() {
        Kind::Text if text.is_empty() => return None,
        Kind::Text if token.whole => Test::Is(text.to_owned()),
        Kind::Flag => {
            match text.to_ascii_lowercase().as_str() {
                "" | "yes" => {}
                "no" => not = !not,
                _ => return None,
            }
            Test::Yes
        }
        Kind::Text | Kind::Number | Kind::Time => asked(filter.field, text)?,
    };
    Some(Condition {
        field: filter.field,
        not,
        test,
    })
}

/// What `text`, typed as the value of `field`, asks of it; nothing while
/// it says nothing yet.
pub(crate) fn asked(field: Field, text: &str) -> Option<Test> {
    let text = text.trim();
    match field.kind() {
        Kind::Text => (!text.is_empty()).then(|| Test::Has(text.to_owned())),
        Kind::Number => {
            let one = match field {
                Field::Year => years,
                Field::Length => seconds,
                Field::Rating => |text: &str| {
                    digits(text).filter(|stars| *stars <= MOST_STARS).map(|stars| (stars, stars))
                },
                _ => |text: &str| digits(text).map(|number| (number, number)),
            };
            let after = |most: u32| {
                let more = most.checked_add(1)?;
                (field != Field::Rating || more <= MOST_STARS).then_some(more)
            };
            let (least, most) = between(text, one, after, |least| least.checked_sub(1))?;
            Some(Test::Between { least, most })
        }
        // Every file was changed once.
        Kind::Time => {
            time(text).filter(|test| *test != Test::Never || field == Field::LastPlayed)
        }
        Kind::Flag => None,
    }
}

/// `test` as it is typed after the colon of a filter on `field`
/// ([`asked`]); nothing of one no text asks for.
pub(crate) fn typed(field: Field, test: &Test) -> String {
    let number = |number: u32| match field {
        Field::Year => format!("{number:04}"),
        Field::Length if number >= 3_600 => {
            format!("{}:{:02}:{:02}", number / 3_600, number / 60 % 60, number % 60)
        }
        Field::Length => format!("{}:{:02}", number / 60, number % 60),
        _ => number.to_string(),
    };
    fn span<T: PartialEq>(least: Option<T>, most: Option<T>, to: &str, one: impl Fn(T) -> String) -> String {
        match (least, most) {
            (Some(least), Some(most)) if least == most => one(least),
            (Some(least), Some(most)) => format!("{}{to}{}", one(least), one(most)),
            (Some(least), None) => format!(">={}", one(least)),
            (None, Some(most)) => format!("<={}", one(most)),
            (None, None) => String::new(),
        }
    }
    match test {
        Test::Has(text) | Test::Is(text) => text.clone(),
        Test::Between { least, most } => span(*least, *most, "-", number),
        Test::Within(days) => format!("{days}d"),
        Test::Before(days) => format!(">{days}d"),
        Test::Dates { first, last } => span(*first, *last, "..", |day| day.to_string()),
        Test::Today => "today".to_owned(),
        Test::Yesterday => "yesterday".to_owned(),
        Test::Never => "never".to_owned(),
        Test::Yes => String::new(),
    }
}

/// Reads a value or a span of them: `5`, `>5`, `<=5`, `5-10`, `5..10` and
/// `5-`. `one` reads a value as the first and the last it may be, which are
/// two while it is not typed to its end; `after` and `before` tell what is
/// next to one. A span whose end is before its start is one whose end is
/// not all there.
fn between<T: Copy + PartialOrd>(
    text: &str,
    one: impl Fn(&str) -> Option<(T, T)>,
    after: impl Fn(T) -> Option<T>,
    before: impl Fn(T) -> Option<T>,
) -> Option<(Option<T>, Option<T>)> {
    let first = |text: &str| one(text.trim()).map(|(first, _)| first);
    let last = |text: &str| one(text.trim()).map(|(_, last)| last);
    if let Some(text) = text.strip_prefix(">=") {
        return Some((Some(first(text)?), None));
    }
    if let Some(text) = text.strip_prefix("<=") {
        return Some((None, Some(last(text)?)));
    }
    if let Some(text) = text.strip_prefix('>') {
        return Some((Some(after(last(text)?)?), None));
    }
    if let Some(text) = text.strip_prefix('<') {
        return Some((None, Some(before(first(text)?)?)));
    }
    if let Some((first, last)) = one(text) {
        return Some((Some(first), Some(last)));
    }
    let (from, to) = text.split_once("..").or_else(|| text.split_once('-'))?;
    let least = first(from);
    let most = last(to).filter(|most| least.is_none_or(|least| least <= *most));
    (least.is_some() || most.is_some()).then_some((least, most))
}

/// `1994`; and `199`, the nineties.
fn years(text: &str) -> Option<(u32, u32)> {
    let missing = 4_u32.checked_sub(u32::try_from(text.len()).ok()?)?;
    let begun: u32 = digits(text)?;
    let span = 10_u32.pow(missing);
    (begun > 0).then(|| (begun * span, begun * span + span - 1))
}

/// A length: `3:25`, `1:02:03`, `90s`, `2h`, and `3`, `3m` or `3:`, the
/// fourth minute.
fn seconds(text: &str) -> Option<(u32, u32)> {
    let unit = |unit: u32, count: &str| {
        let start = digits(count)?.checked_mul(unit)?;
        Some((start, start.checked_add(unit - 1)?))
    };
    if let Some(count) = text.strip_suffix('s') {
        return unit(1, count);
    }
    if let Some(count) = text.strip_suffix('m') {
        return unit(60, count);
    }
    if let Some(count) = text.strip_suffix('h') {
        return unit(3_600, count);
    }
    let Some((above, last)) = text.rsplit_once(':') else {
        return unit(60, text);
    };
    // What is above the last part, in units of it.
    let above = match above.split_once(':') {
        Some((hours, minutes)) if minutes.len() == 2 => digits(hours)?
            .checked_mul(60)?
            .checked_add(digits(minutes).filter(|&minutes| minutes < 60)?)?,
        Some(_) => return None,
        None => digits(above)?,
    };
    let start = above.checked_mul(60)?;
    let (first, last) = match last.len() {
        0 => (0, 59),
        1 => {
            let tens = digits(last).filter(|&tens| tens < 6)? * 10;
            (tens, tens + 9)
        }
        2 => {
            let seconds = digits(last).filter(|&seconds| seconds < 60)?;
            (seconds, seconds)
        }
        _ => return None,
    };
    Some((start.checked_add(first)?, start.checked_add(last)?))
}

/// A time: `never`, `today`, `7d`, `2w`, `3m`, `1y` (in the last so many
/// days), `>30d` (before them), and days, months or years by their dates.
fn time(text: &str) -> Option<Test> {
    match text.to_ascii_lowercase().as_str() {
        "never" => return Some(Test::Never),
        "today" => return Some(Test::Today),
        "yesterday" => return Some(Test::Yesterday),
        _ => {}
    }
    let ago = |text: &str| days(text.trim_start_matches('=').trim());
    if let Some(days) = text.strip_prefix('>').and_then(ago) {
        return Some(Test::Before(days));
    }
    if let Some(days) = ago(text.strip_prefix('<').unwrap_or(text)) {
        return Some(Test::Within(days));
    }
    // What is neither a date nor two of them ("2024-13") is not all from
    // its first part on.
    let spans = text.contains("..") || text.starts_with(['<', '>']) || dates(text).is_some();
    if !spans && text.split_once('-').is_some_and(|(_, to)| dates(to).is_none()) {
        return None;
    }
    let (first, last) = between(text, dates, |day| day.succ_opt(), |day| day.pred_opt())?;
    Some(Test::Dates { first, last })
}

/// `7d`, `2w`, `3m`, `1y`, and `7` that has no unit yet.
fn days(text: &str) -> Option<u32> {
    let count = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match &text[count.len()..] {
        "" if count.len() < 4 => 1,
        "d" | "D" => 1,
        "w" | "W" => 7,
        "m" | "M" => 30,
        "y" | "Y" => 365,
        _ => return None,
    };
    digits(count)?.checked_mul(unit)
}

/// `2024`, `2024-05` or `2024-05-12`: the first and the last day of it.
/// Of a month or a day that is begun, those of what is above it.
fn dates(text: &str) -> Option<(NaiveDate, NaiveDate)> {
    let mut parts = text.split('-');
    let year = parts.next().filter(|year| year.len() == 4)?;
    let year = i32::try_from(digits(year)?).ok()?;
    let whole = |part: Option<&str>| match part {
        None => Some(None),
        Some(part) if part.len() < 2 => (part.is_empty() || digits(part).is_some()).then_some(None),
        Some(part) if part.len() == 2 => Some(Some(digits(part)?)),
        Some(_) => None,
    };
    let (month, day) = (whole(parts.next())?, whole(parts.next())?);
    if parts.next().is_some() {
        return None;
    }
    let first = NaiveDate::from_ymd_opt(year, month.unwrap_or(1), day.unwrap_or(1))?;
    let next = match (month, day) {
        (_, Some(_)) => first.succ_opt(),
        (Some(_), None) => first.checked_add_months(chrono::Months::new(1)),
        (None, None) => first.checked_add_months(chrono::Months::new(12)),
    };
    Some((first, next?.pred_opt()?))
}

/// A number of nothing but digits.
fn digits(text: &str) -> Option<u32> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Rating;
    use crate::library::track::Metadata;
    use crate::library::track::tests::track_at;

    /// 14 November 2023, 22:13 UTC.
    const NOW: Moment = Moment {
        utc_ms: 1_700_000_000_000,
        offset_min: 0,
    };

    fn song(id: i64, title: &str, artist: &str, genre: &str, year: u32) -> Track {
        track_at(
            id,
            &format!("{id}.flac"),
            Metadata {
                title: title.into(),
                artist: Some(artist.into()),
                genre: Some(genre.into()),
                year: Some(year),
                duration_ms: Some(200_000 + u64::from(year)),
                ..Metadata::default()
            },
        )
    }

    fn songs() -> Vec<Track> {
        let mut songs = vec![
            song(1, "Hunter", "Björk", "Art Pop; Electronic", 1997),
            song(2, "Svefn-g-englar", "Sigur Rós", "Post-Rock", 1999),
            song(3, "Hunter (Live)", "Björk", "Art Pop", 2004),
            song(4, "One More Time", "Daft Punk", "House", 2000),
            song(5, "Re: Hunter", "Dido", "Pop", 1999),
        ];
        songs[3].play_count = 12;
        songs[0].opinion.rating.value = Rating::of(5);
        songs[3].opinion.rating.value = Rating::of(2);
        songs[1].opinion.favourite.value = true;
        songs
    }

    /// The ids of the songs `typed` finds.
    fn found(typed: &str) -> Vec<i64> {
        let search = Search::at(typed, NOW);
        let songs = songs();
        let found = songs.iter().filter(|track| search.finds(track));
        found.map(|track| track.id).collect()
    }

    /// What the one filter `typed` asks.
    fn asks(typed: &str) -> Option<Test> {
        let tokens = tokens(typed);
        assert_eq!(tokens.len(), 1, "{typed}");
        condition(tokens[0].filter.expect(typed), &tokens[0]).map(|asked| asked.test)
    }

    #[test]
    fn filters_and_words_have_all_to_hold() {
        assert_eq!(found("artist:bjork"), [1, 3]);
        assert_eq!(found("artist:BJÖRK year:1990-1999"), [1]);
        assert_eq!(found("genre:\"post rock\""), [2]);
        assert_eq!(found("genre:pop hunter"), [1, 3, 5]);
        assert_eq!(found("hunter artist:bjork live"), [3]);
        assert_eq!(found("plays:0 year:>=2000"), [3]);
        // The value is that field's alone, and may be all of it.
        assert!(found("title:pop").is_empty());
        assert_eq!(found("genre:=pop"), [5]);
        assert_eq!(found("title:=\"hunter\""), [1]);
        assert_eq!(found("Artist:dido"), [5]);
    }

    #[test]
    fn stars_and_favourites_are_asked_for() {
        assert_eq!(found("rating:5"), [1]);
        assert_eq!(found("rating:>=2"), [1, 4]);
        // Few stars are not none.
        assert_eq!(found("stars:<=4"), [4]);
        assert_eq!(found("rating:0"), [2, 3, 5]);
        assert_eq!(found("-rating:5"), [2, 3, 4, 5]);
        for favourites in ["fav", "FAV year:1999", "fav:", "fav:yes", "favourite:yes", "-fav:no"] {
            assert_eq!(found(favourites), [2], "{favourites}");
        }
        assert_eq!(found("-fav hunter"), [1, 3, 5]);
        assert_eq!(found("hunter favorite:no"), [1, 3, 5]);
        // On its way to another word, or in quotes, it is a word.
        assert!(found("favo").is_empty() && found("\"fav\"").is_empty());
        assert!(found("favourite").is_empty());
    }

    #[test]
    fn a_minus_leaves_out_a_word_a_phrase_or_a_filter() {
        assert_eq!(found("hunter -live"), [1, 5]);
        assert_eq!(found("-artist:bjork -genre:pop"), [2, 4]);
        assert_eq!(found("-\"one more\" -hunter"), [2]);
        assert_eq!(found("-year:1999"), [1, 3, 4]);
        // One within a word, or with a space after it, is punctuation.
        assert_eq!(found("svefn-g"), [2]);
        assert_eq!(found("one - more"), [4]);
        assert_eq!(found("one -- more"), [4]);
        assert_eq!(found("hunter -- live"), [3]);
        assert_eq!(found("hunter -(live)"), [1, 5]);
    }

    #[test]
    fn words_without_a_filter_are_looked_for_as_they_always_were() {
        assert_eq!(found("one more time"), [4]);
        assert!(found("time more").is_empty());
        assert_eq!(found("\"more time\""), [4]);
        assert_eq!(found("  sigur ros "), [2]);
        assert_eq!(found("").len(), 5);
        // No filter is called that.
        assert_eq!(found("re: hunter"), [5]);
        assert!(found("mood:happy").is_empty());
    }

    #[test]
    fn what_is_not_typed_to_its_end_blanks_no_list() {
        let all = songs().len();
        for typed in [
            "artist:", "-artist:", "artist:\"", "genre:=", "year:", "year:>", "year:>=", "year:x",
            "plays:<", "plays:-", "played:", "played:x", "played:>", "length:>", "-", "\"", "-\"",
            "length::", "changed:20x", "rating:", "rating:>", "rating:x", "fav:x",
        ] {
            assert_eq!(found(typed).len(), all, "{typed}");
        }
        assert_eq!(found("hunter -"), [1, 3, 5]);
        // "199" is on its way to a year of the nineties.
        assert_eq!(found("year:199"), [1, 2, 5]);
        assert_eq!(found("year:1999-2"), [2, 3, 4, 5]);
        assert_eq!(found("year:1999-20"), [2, 3, 4, 5]);
        assert_eq!(found("year:1999-200"), [2, 3, 4, 5]);
        assert_eq!(found("year:1999-2000"), [2, 4, 5]);
        assert_eq!(found("genre:\"post"), [2]);
    }

    #[test]
    fn a_value_that_cannot_be_read_says_what_the_filter_takes() {
        assert_eq!(
            unread("hunter year:90s live").as_deref(),
            Some("year: takes a year, as 1990 or 1990-1999")
        );
        for typed in ["stars:4+", "rating:6", "rating:>5", "changed:never", "played:soon", "length:x", "fav:maybe", "-plays:x"] {
            assert!(unread(typed).is_some(), "{typed}");
            assert_eq!(found(typed).len(), 5, "{typed}");
        }
        for typed in ["", "year", "year:", "year:199", "artist:x", "played:never", "90s", "fav"] {
            assert_eq!(unread(typed), None, "{typed}");
        }
    }

    #[test]
    fn numbers_are_asked_for_alone_or_from_one_to_another() {
        let is = |typed: &str, least: Option<u32>, most: Option<u32>| {
            assert_eq!(asks(typed), Some(Test::Between { least, most }), "{typed}");
        };
        is("plays:5", Some(5), Some(5));
        is("plays:>5", Some(6), None);
        is("plays:>=5", Some(5), None);
        is("plays:<5", None, Some(4));
        is("plays:<=5", None, Some(5));
        is("plays:5-10", Some(5), Some(10));
        is("plays:5..10", Some(5), Some(10));
        is("plays:5-", Some(5), None);
        is("plays:-5", None, Some(5));
        is("plays:20-3", Some(20), None);
        is("year:<200", None, Some(1_999));
        is("year:>199", Some(2_000), None);
        for (typed, least, most) in [
            ("length:3", 180, 239),
            ("length:3m", 180, 239),
            ("length:3:", 180, 239),
            ("length:3:2", 200, 209),
            ("length:3:25", 205, 205),
            ("length:1:02:03", 3_723, 3_723),
            ("length:90s", 90, 90),
            ("length:1h", 3_600, 7_199),
            ("length:3:00-4:00", 180, 240),
        ] {
            is(typed, Some(least), Some(most));
        }
        is("length:>5:00", Some(301), None);
        for nothing in ["plays:<0", "plays:99999999999", "year:12345", "year:0", "length:3:75", "length:1:2:03"] {
            assert_eq!(asks(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn times_are_asked_for_by_how_long_ago_or_by_date() {
        let day = |text: &str| Some(text.parse::<NaiveDate>().unwrap());
        assert_eq!(asks("played:never"), Some(Test::Never));
        assert_eq!(asks("played:today"), Some(Test::Today));
        assert_eq!(asks("played:Yesterday"), Some(Test::Yesterday));
        for (typed, days) in [("played:7d", 7), ("played:<2w", 14), ("played:3m", 90), ("played:30", 30)] {
            assert_eq!(asks(typed), Some(Test::Within(days)), "{typed}");
        }
        assert_eq!(asks("changed:>1y"), Some(Test::Before(365)));
        for (typed, first, last) in [
            ("played:2024", day("2024-01-01"), day("2024-12-31")),
            ("played:2024-", day("2024-01-01"), day("2024-12-31")),
            ("played:2024-0", day("2024-01-01"), day("2024-12-31")),
            ("played:2024-02", day("2024-02-01"), day("2024-02-29")),
            ("played:2024-02-10", day("2024-02-10"), day("2024-02-10")),
            ("played:>2023", day("2024-01-01"), None),
            ("played:<2024-05-12", None, day("2024-05-11")),
            ("played:2022-2023", day("2022-01-01"), day("2023-12-31")),
            ("played:2024-01..2024-03", day("2024-01-01"), day("2024-03-31")),
        ] {
            assert_eq!(asks(typed), Some(Test::Dates { first, last }), "{typed}");
        }
        assert_eq!(asks("played:2024-13-01"), None);
        assert_eq!(asks("played:9999999999d"), None);
    }

    #[test]
    fn what_was_asked_is_typed_as_it_is_read() {
        for typed_in in [
            "year:1994", "year:<=0850", "year:1990-1999", "rating:0", "rating:>=4", "plays:3-7",
            "length:3:25", "length:>=1:02:03", "length:0:00-0:59", "played:30d", "played:>365d",
            "played:never", "played:today", "changed:yesterday", "changed:2024-02-29",
            "changed:2024-02-01..2024-02-29", "changed:>=2024-02-01", "changed:<=2024-02-01",
            "genre:rock",
        ] {
            let (_, value) = typed_in.split_once(':').unwrap();
            let field = tokens(typed_in)[0].filter.unwrap().field;
            assert_eq!(typed(field, &asks(typed_in).unwrap()), value, "{typed_in}");
        }
    }

    #[test]
    fn the_rules_of_a_search_find_what_it_finds() {
        for typed in [
            "", "hunter", "hunter -live", "hunter artist:bjork", "\"more time\" plays:>5",
            "-\"one more\" -hunter", "fav", "-genre:=pop year:199", "artist: -", "re: hunter",
        ] {
            let sieve = Sieve::of(&rules(typed), NOW);
            let kept: Vec<i64> =
                songs().iter().filter(|track| sieve.lets(track)).map(|track| track.id).collect();
            assert_eq!(kept, found(typed), "{typed}");
        }
        assert!(rules(" artist: \"\" -").conditions.is_empty());
    }

    #[test]
    fn a_name_shows_for_the_songs_found_when_the_filters_on_it_let_it() {
        let songs = [
            song(1, "Both", "Björk feat. Dido", "Art Pop; Rock; Jazz", 1997),
            song(2, "Other", "Björk", "House", 1999),
        ];
        let songs: Vec<&Track> = songs.iter().collect();
        let shown = |typed: &str, field: Field, names: &[&'static str]| -> Vec<&str> {
            let search = Search::at(typed, NOW);
            let shown = names.iter().filter(|name| {
                // Its own songs: those credited to it, alone or with others.
                let own = songs.iter().copied();
                let own = own.filter(|song| field.values(song, |value| value.contains(**name)));
                search.finds_for(field, name, &own.collect::<Vec<_>>())
            });
            shown.copied().collect()
        };
        let genres = ["Art Pop", "Rock", "Jazz", "House"];
        assert_eq!(shown("genre:pop -genre:house", Field::Genre, &genres), ["Art Pop"]);
        // Each of them asks for one.
        assert_eq!(shown("genre:pop genre:rock", Field::Genre, &genres), ["Art Pop", "Rock"]);
        assert_eq!(shown("artist:bjork genre:jazz", Field::Genre, &genres), ["Jazz"]);
        assert_eq!(shown("artist:bjork", Field::Genre, &genres), genres);
        // Names that no song has whole.
        let artists = ["Björk", "Dido"];
        let whole = "artist:=\"Björk feat. Dido\"";
        assert_eq!(shown(whole, Field::Artist, &artists), artists);
        assert_eq!(shown("artist:nobody", Field::Artist, &artists), [""; 0]);

        let search = Search::at("genre:pop", NOW);
        assert!(!search.finds_in("Art Pop"));
        assert!(Search::at("no genre", NOW).finds_in("No genre"));
        assert!(!Search::at("-rock", NOW).finds_in("Pop"));

        let follows = |typed: &str| Search::at(typed, NOW).follows(&[Field::Plays, Field::LastPlayed]);
        assert!(follows("hunter plays:0") && follows("played:7d"));
        assert!(!follows("plays year:1999"));
        assert!(Search::at("hunter changed:yesterday", NOW).follows_the_day());
        assert!(!Search::at("today played:2024 plays:0", NOW).follows_the_day());
    }

    #[test]
    fn what_is_being_typed_is_the_last_word_or_a_filters_value() {
        let word = |before, word| Some(Unfinished { before, what: Typing::Word(word) });
        assert_eq!(unfinished("ar"), word("", "ar"));
        assert_eq!(unfinished("one -ge"), word("one -", "ge"));
        let value = |typed: &'static str, before: &str, value: &str| {
            let filter = Filter::called("artist").unwrap();
            let what = Typing::Value(filter, value);
            assert_eq!(unfinished(typed), Some(Unfinished { before, what }), "{typed}");
        };
        value("artist:", "", "");
        value("-artist:sig", "-", "sig");
        value("year:1999 artist:\"sigur r", "year:1999 ", "sigur r");
        value("artist:\"", "", "");
        for done in ["", "one ", "artist:bjork ", "artist:\"sigur ros\"", "\"one mo"] {
            assert_eq!(unfinished(done), None, "{done}");
        }
    }

    #[test]
    fn a_value_is_quoted_to_be_read_whole() {
        for (value, typed) in [
            ("Björk", "Björk"),
            ("Sigur Rós", "\"Sigur Rós\""),
            ("12\" Mixes", "\"12  Mixes\""),
            ("=", "\"=\""),
        ] {
            assert_eq!(quoted(value), typed);
        }
        let typed = format!("artist:{}", quoted("Sigur Rós"));
        assert_eq!(found(&typed), [2]);
    }

    #[test]
    fn a_filter_is_offered_by_the_beginning_of_any_of_its_names() {
        let begun = |typed: &str| -> Vec<&str> {
            let begun = FILTERS.iter().filter(|filter| filter.begins(typed));
            begun.map(|filter| filter.name).collect()
        };
        assert_eq!(begun("Al"), ["album", "albumartist"]);
        assert_eq!(begun("dur"), ["length"]);
        assert!(begun("ö").is_empty() && begun("artists").is_empty());
    }
}
