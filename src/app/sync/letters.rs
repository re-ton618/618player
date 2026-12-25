//! What two devices tell each other about a sync, in letters of the link's
//! ([`crate::platform::sync::Command::Tell`]).
//!
//! The one its user chooses on asks ([`Word::Ask`]), and the other tells of
//! its library ([`Catalogue`]); once the user chose, the first tells what it
//! is to do ([`Plan`]). Both are as long as they are, so they are told by
//! the page, each asked for ([`Word::Next`]) once the one before is read:
//! nothing piles up on the way, and after a break it goes on where it was.
//! From then on each says when it has sent all it had to ([`Word::Sent`]).
//! Every word names the sync it is of, its run.
//!
//! A letter is a line of JSON and, of a page, what is on it: lines of JSON
//! again. All of it is another device's word: nothing is taken that is
//! longer than an honest one makes it, and texts are cleaned of what no name
//! holds as they are read. A key that is not known is passed over, and so is
//! a word that is not: that is how a later version says more.

use serde_json::{json, Map, Value};

use crate::library::compare::playlists::{mark, Listed, Rules};
use crate::library::compare::{Entry, Format, Item, MOST_SONGS};
use crate::library::{Opinion, Rating, Said, TrackIdentity};
use crate::names;
use crate::platform::sync::Failure;

/// The bytes on a page, about: one is read in the time a frame is drawn.
const PAGE: usize = 256 * 1024;
/// And at most, as no single line is longer than [`MOST_IN_LINE`] makes it.
const MOST_PAGE: usize = 2 * PAGE;
/// The pages of a library or a plan, at most.
const MOST_PAGES: u32 = 2_048;
/// The playlists of a library, and the songs of all of them, at most.
const MOST_LISTS: usize = 10_000;
const MOST_LISTED: usize = 2_000_000;
/// The songs a line of a playlist names: a longer one goes on on the next.
const MOST_IN_LINE: usize = 2_000;
/// The characters of a title or a name, and of an identifier, at most.
const MOST_TEXT: usize = 300;
const MOST_ID: usize = 64;
/// The bytes of a library or a plan as it is told, at most: more than twice
/// what one of [`MOST_SONGS`] comes to.
const MOST_TOLD: usize = 192 * 1024 * 1024;
/// The bytes of the rules of a playlist that fills itself, at most, about a
/// hundred of them, and how many such playlists there may be: each is filled
/// anew as the library changes. A library with more tells of the rest only
/// that they are there ([`rules`]).
pub(super) const MOST_RULES: usize = 8 * 1024;
pub(super) const MOST_FILLED: usize = 200;
/// The files a device tells it could not send, at most: the rest are counted.
const MOST_FAILED: usize = 200;

/// Why a device does not sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Refusal {
    /// It is in a sync already.
    Busy,
    /// Its library has more songs than are compared ([`MOST_SONGS`]).
    Large,
}

/// A song that was not sent, by its place in its own side's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct Failed {
    pub(super) song: u32,
    pub(super) name: String,
    pub(super) why: Failure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum Word {
    /// The library is wanted: its first page.
    Ask,
    /// It is still being read here: this many files are left.
    Reading(usize),
    Refused(Refusal),
    /// The page of this number is wanted.
    Next(u32),
    /// A page, of so many, and the time where it is told, as it is.
    Page { page: u32, of: u32, now_ms: i64, lines: Vec<u8> },
    /// The plan is read, and being done.
    Begun,
    /// Everything there was to send went, but for these, of so many.
    Sent { failed: Vec<Failed>, count: usize },
    /// Is the run still known, after a break?
    Still,
    /// It is not: the app was closed in between.
    Gone,
    /// The user ended it.
    End,
}

/// The word `said` of `run`, as a letter.
pub(super) fn letter(run: u64, said: &Word) -> Vec<u8> {
    let mut head = match said {
        Word::Ask => json!({"is": "ask"}),
        Word::Reading(left) => json!({"is": "reading", "left": left}),
        Word::Refused(why) => json!({"is": "refused", "why": match why {
            Refusal::Busy => "busy",
            Refusal::Large => "large",
        }}),
        Word::Next(page) => json!({"is": "next", "page": page}),
        Word::Page { page, of, now_ms, .. } => {
            json!({"is": "page", "page": page, "of": of, "now": now_ms})
        }
        Word::Begun => json!({"is": "begun"}),
        Word::Sent { failed, count } => {
            let failed = failed.iter().take(MOST_FAILED);
            let failed: Vec<Value> =
                failed.map(|failed| json!([failed.song, failed.name, failed.why.code()])).collect();
            json!({"is": "sent", "failed": failed, "count": count})
        }
        Word::Still => json!({"is": "still"}),
        Word::Gone => json!({"is": "gone"}),
        Word::End => json!({"is": "end"}),
    };
    head["run"] = json!(run);
    let mut letter = head.to_string().into_bytes();
    if let Word::Page { lines, .. } = said {
        letter.push(b'\n');
        letter.extend(lines);
    }
    letter
}

/// What `letter` says, and of which run; none for what is no word.
pub(super) fn read(letter: &[u8]) -> Option<(u64, Word)> {
    let end = letter.iter().position(|&byte| byte == b'\n').unwrap_or(letter.len());
    let said: Value = serde_json::from_slice(&letter[..end]).ok()?;
    let number = |key: &str| u32::try_from(said[key].as_u64()?).ok();
    let word = match said["is"].as_str()? {
        "ask" => Word::Ask,
        "reading" => Word::Reading(usize::try_from(said["left"].as_u64()?).ok()?),
        "refused" => Word::Refused(match said["why"].as_str() {
            Some("large") => Refusal::Large,
            _ => Refusal::Busy,
        }),
        "next" => Word::Next(number("page")?),
        "page" => {
            let (page, of) = (number("page")?, number("of")?);
            let lines = letter.get(end + 1..).unwrap_or_default();
            if page >= of || of > MOST_PAGES || lines.len() > MOST_PAGE {
                return None;
            }
            Word::Page {
                page,
                of,
                now_ms: said["now"].as_i64()?,
                lines: lines.to_vec(),
            }
        }
        "begun" => Word::Begun,
        "sent" => {
            let failed = said["failed"].as_array()?.iter().take(MOST_FAILED);
            let failed: Vec<Failed> = failed
                .filter_map(|failed| {
                    Some(Failed {
                        song: u32::try_from(failed[0].as_u64()?).ok()?,
                        name: text(&failed[1]).unwrap_or_default(),
                        why: Failure::of_code(failed[2].as_str()?),
                    })
                })
                .collect();
            let count = said["count"].as_u64().and_then(|count| usize::try_from(count).ok());
            let count = count.unwrap_or(0).clamp(failed.len(), MOST_SONGS);
            Word::Sent { failed, count }
        }
        "still" => Word::Still,
        "gone" => Word::Gone,
        "end" => Word::End,
        _ => return None,
    };
    Some((said["run"].as_u64()?, word))
}

/// Something that is told by the page.
pub(super) trait Paged: Default {
    /// Every line of it.
    fn lines(&self, tell: impl FnMut(Value));
    /// Takes a line, unless it is of no use, and what it adds to what is
    /// `counted` of songs in playlists and of playlists that fill themselves;
    /// none when it is more than an honest device tells.
    fn take(&mut self, line: &Value, counted: &mut Counted) -> Option<()>;

    /// All of it, a page at a time: there is always one.
    fn pages(&self) -> Vec<Vec<u8>> {
        let mut pages = vec![Vec::new()];
        self.lines(|line| {
            if pages.last().is_some_and(|page| page.len() >= PAGE) {
                pages.push(Vec::new());
            }
            let page = pages.last_mut().expect("there is always one");
            page.extend(line.to_string().bytes());
            page.push(b'\n');
        });
        pages
    }
}

/// What there is of something by now that a line may not show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Counted {
    bytes: usize,
    listed: usize,
    filled: usize,
}

impl Counted {
    fn list(&mut self, songs: usize) -> Option<()> {
        self.listed += songs;
        (self.listed <= MOST_LISTED).then_some(())
    }

    /// The rules a playlist fills itself by, if it does. The library makes
    /// sense of them, or tells the user that it cannot.
    fn rules(&mut self, line: &Value) -> Option<String> {
        let rules = line["rules"].as_str().filter(|rules| rules.len() <= MOST_RULES)?;
        self.filled += 1;
        (self.filled <= MOST_FILLED).then(|| rules.to_owned())
    }
}

/// What came so far of something that is told by the page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Reading<T> {
    pub(super) got: T,
    counted: Counted,
}

impl<T: Paged> Reading<T> {
    /// Takes the next page; none for what cannot be read, or is more than an
    /// honest device tells.
    pub(super) fn take_page(&mut self, lines: &[u8]) -> Option<()> {
        self.counted.bytes += lines.len();
        (self.counted.bytes <= MOST_TOLD).then_some(())?;
        for line in lines.split(|&byte| byte == b'\n').filter(|line| !line.is_empty()) {
            self.got.take(&serde_json::from_slice(line).ok()?, &mut self.counted)?;
        }
        Some(())
    }
}

/// A library as its device tells it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) struct Catalogue {
    /// What its device is called.
    pub(super) name: String,
    /// How many songs it says it has, to tell how far it is.
    pub(super) count: usize,
    /// The time there, as its first page was told.
    pub(super) now_ms: i64,
    /// The bytes that are free where it puts what it gets, if it says.
    pub(super) free: Option<u64>,
    pub(super) songs: Vec<Entry>,
    pub(super) lists: Vec<Listed>,
}

impl Paged for Catalogue {
    fn lines(&self, mut tell: impl FnMut(Value)) {
        tell(json!({
            "songs": self.songs.len(), "free": self.free, "name": self.name,
        }));
        for song in &self.songs {
            tell(written(song));
        }
        for list in &self.lists {
            let mut parts = list.songs.chunks(MOST_IN_LINE);
            let first = parts.next().unwrap_or_default();
            let (rules, kept) = match &list.rules {
                Some(Rules::Told(rules)) => (Some(rules), None),
                Some(Rules::Kept(mark)) => (None, Some(mark)),
                None => (None, None),
            };
            tell(json!({"list": list.name, "of": first, "rules": rules, "kept": kept}));
            parts.for_each(|part| tell(json!({"more": part})));
        }
    }

    fn take(&mut self, line: &Value, counted: &mut Counted) -> Option<()> {
        if let Some(count) = line["songs"].as_u64() {
            self.count = usize::try_from(count).ok().filter(|count| *count <= MOST_SONGS)?;
            self.free = line["free"].as_u64();
            self.name = text(&line["name"]).unwrap_or_default();
        } else if line["t"].is_string() {
            let fits = self.songs.len() < MOST_SONGS;
            self.songs.push(song(line).filter(|_| fits)?);
        } else if let Some(name) = line["list"].as_str() {
            let list = Listed {
                name: list_name(name),
                songs: places(&line["of"]),
                rules: match line["kept"].as_str() {
                    Some(mark) => Some(Rules::Kept(cleaned(mark, MOST_ID))),
                    None => counted.rules(line).map(Rules::Told),
                },
            };
            counted.list(list.songs.len())?;
            self.lists.push((self.lists.len() < MOST_LISTS).then_some(list)?);
        } else if line["more"].is_array() {
            let more = places(&line["more"]);
            counted.list(more.len())?;
            self.lists.last_mut()?.songs.extend(more);
        }
        Some(())
    }
}

/// What a playlist gains, as the device that has it is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct Gain {
    pub(super) name: String,
    /// The playlist it goes to the end of, by its place in the list that
    /// device told; none when it is to be made.
    pub(super) onto: Option<usize>,
    pub(super) songs: Vec<Item>,
    /// What it is made with, if it fills itself.
    pub(super) rules: Option<String>,
}

/// What a device is to do for a sync: what it sends, what it gets, and what
/// it is to make of its playlists and to think of its songs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) struct Plan {
    /// The songs it is to send, by their places in its list.
    pub(super) sends: Vec<usize>,
    /// How many it gets, and their bytes.
    pub(super) gets: (usize, u64),
    pub(super) gains: Vec<Gain>,
    pub(super) words: Vec<(Item, Opinion)>,
}

impl Paged for Plan {
    fn lines(&self, mut tell: impl FnMut(Value)) {
        tell(json!({"gets": self.gets.0, "bytes": self.gets.1}));
        for part in self.sends.chunks(MOST_IN_LINE) {
            tell(json!({"send": part}));
        }
        for gain in &self.gains {
            let items = |part: &[Item]| part.iter().copied().map(item_written).collect::<Vec<Value>>();
            let mut parts = gain.songs.chunks(MOST_IN_LINE);
            let first = items(parts.next().unwrap_or_default());
            tell(json!({"gain": gain.name, "onto": gain.onto, "of": first, "rules": gain.rules}));
            parts.for_each(|part| tell(json!({"more": items(part)})));
        }
        for (item, word) in &self.words {
            let mut line = opinion_written(*word);
            line.insert("word".to_owned(), item_written(*item));
            tell(Value::Object(line));
        }
    }

    fn take(&mut self, line: &Value, counted: &mut Counted) -> Option<()> {
        let items = |value: &Value| -> Vec<Item> {
            value.as_array().into_iter().flatten().filter_map(item).collect()
        };
        if let Some(count) = line["gets"].as_u64() {
            self.gets = (usize::try_from(count).ok()?.min(MOST_SONGS), line["bytes"].as_u64()?);
        } else if line["send"].is_array() {
            self.sends.extend(places(&line["send"]));
            (self.sends.len() <= MOST_SONGS).then_some(())?;
        } else if let Some(name) = line["gain"].as_str() {
            let gain = Gain {
                name: list_name(name),
                onto: line["onto"].as_u64().and_then(|onto| usize::try_from(onto).ok()),
                songs: items(&line["of"]),
                rules: counted.rules(line),
            };
            counted.list(gain.songs.len())?;
            self.gains.push((self.gains.len() < MOST_LISTS).then_some(gain)?);
        } else if line["more"].is_array() {
            let more = items(&line["more"]);
            counted.list(more.len())?;
            self.gains.last_mut()?.songs.extend(more);
        } else if let Some(item) = item(&line["word"]) {
            let fits = self.words.len() < 2 * MOST_SONGS;
            self.words.push(fits.then_some((item, opinion(line)))?);
        }
        Some(())
    }
}

/// The rules of the next playlist that fills itself as they are told, once
/// so many before it told theirs: those the other device would not take stay
/// here.
pub(super) fn rules(text: &str, told: &mut usize) -> Rules {
    if text.len() > MOST_RULES || *told >= MOST_FILLED {
        return Rules::Kept(mark(text));
    }
    *told += 1;
    Rules::Told(text.to_owned())
}

/// `entry` with its texts as they are read from another device: two sides
/// are compared by what either would tell the other.
pub(super) fn fit(mut entry: Entry) -> Entry {
    let clean = |text: &mut Option<String>, most: usize| {
        *text = text.take().map(|text| cleaned(&text, most)).filter(|text| !text.is_empty());
    };
    entry.song.title = cleaned(&entry.song.title, MOST_TEXT);
    clean(&mut entry.song.artist, MOST_TEXT);
    clean(&mut entry.song.album, MOST_TEXT);
    clean(&mut entry.album_artist, MOST_TEXT);
    clean(&mut entry.song.isrc, MOST_ID);
    clean(&mut entry.song.recording_id, MOST_ID);
    clean(&mut entry.format.codec, MOST_ID);
    entry
}

/// A song, by a letter a key as there may be many: its title, artist,
/// album, album's artist and number, length, ISRC, recording id, place on the album,
/// format, size, whether it can be sent, and what is thought of it. What
/// there is nothing to say of is left out.
fn written(entry: &Entry) -> Value {
    let Entry { song, format, .. } = entry;
    let mut line = opinion_written(entry.opinion);
    let mut say = |key: &str, value: Value| {
        if !value.is_null() {
            line.insert(key.to_owned(), value);
        }
    };
    say("t", json!(song.title));
    say("a", json!(song.artist));
    say("b", json!(song.album));
    say("c", json!(entry.album_artist));
    say("g", json!(entry.album));
    say("d", json!(song.duration_ms));
    say("i", json!(song.isrc));
    say("r", json!(song.recording_id));
    if entry.place != (None, None) {
        say("n", json!([entry.place.0, entry.place.1]));
    }
    say("f", json!([format.codec, format.bit_depth, format.sample_rate, format.bitrate_kbps]));
    say("s", json!(entry.size));
    say("x", if entry.can_go { Value::Null } else { json!(true) });
    Value::Object(line)
}

fn song(line: &Value) -> Option<Entry> {
    let number = |value: &Value| value.as_u64().and_then(|number| u32::try_from(number).ok());
    let id = |value: &Value| Some(cleaned(value.as_str()?, MOST_ID)).filter(|id| !id.is_empty());
    let format = &line["f"];
    Some(Entry {
        // Another device's ids are nothing here: its songs go by their places.
        id: 0,
        song: TrackIdentity {
            isrc: id(&line["i"]),
            recording_id: id(&line["r"]),
            title: cleaned(line["t"].as_str()?, MOST_TEXT),
            artist: text(&line["a"]),
            album: text(&line["b"]),
            duration_ms: line["d"].as_u64(),
        },
        format: Format {
            codec: id(&format[0]),
            bit_depth: format[1].as_u64().and_then(|bits| u8::try_from(bits).ok()),
            sample_rate: number(&format[2]),
            bitrate_kbps: number(&format[3]),
        },
        album: number(&line["g"]),
        album_artist: text(&line["c"]),
        place: (number(&line["n"][0]), number(&line["n"][1])),
        size: line["s"].as_u64()?,
        can_go: line["x"].as_bool() != Some(true),
        opinion: opinion(line),
    })
}

/// A favourite (`h`) and a rating (`q`, none as no stars), each with when it
/// was said.
fn opinion_written(opinion: Opinion) -> Map<String, Value> {
    let mut line = Map::new();
    if let Some(at) = opinion.favourite.changed_ms {
        line.insert("h".to_owned(), json!([opinion.favourite.value, at]));
    }
    if let Some(at) = opinion.rating.changed_ms {
        let stars = opinion.rating.value.map_or(0, Rating::stars);
        line.insert("q".to_owned(), json!([stars, at]));
    }
    line
}

fn opinion(line: &Value) -> Opinion {
    let said = |key: &str| Some((&line[key][0], line[key][1].as_i64()?));
    let favourite = said("h").and_then(|(value, at)| {
        Some(Said {
            value: value.as_bool()?,
            changed_ms: Some(at),
        })
    });
    let rating = said("q").and_then(|(stars, at)| {
        Some(Said {
            value: Rating::of(stars.as_i64()?),
            changed_ms: Some(at),
        })
    });
    Opinion {
        favourite: favourite.unwrap_or_default(),
        rating: rating.unwrap_or_default(),
    }
}

/// A song by its place: one that is there, or one that is sent (`true`).
fn item_written(item: Item) -> Value {
    match item {
        Item::There(at) => json!([at]),
        Item::Comes(at) => json!([at, true]),
    }
}

fn item(value: &Value) -> Option<Item> {
    let at = usize::try_from(value[0].as_u64()?).ok()?;
    Some(if value[1].as_bool() == Some(true) {
        Item::Comes(at)
    } else {
        Item::There(at)
    })
}

fn places(value: &Value) -> Vec<usize> {
    let places = value.as_array().into_iter().flatten();
    places.filter_map(|at| usize::try_from(at.as_u64()?).ok()).collect()
}

/// What a playlist is called as either device has it: one always has a name,
/// as the others are told by their places.
pub(super) fn list_name(name: &str) -> String {
    match cleaned(name, MOST_TEXT) {
        name if name.is_empty() => "Playlist".to_owned(),
        name => name,
    }
}

/// A text of another device as it is shown; none for an empty one.
fn text(value: &Value) -> Option<String> {
    Some(cleaned(value.as_str()?, MOST_TEXT)).filter(|text| !text.is_empty())
}

/// A text as either device has it, its own and the other's.
fn cleaned(text: &str, most: usize) -> String {
    names::shown(text.trim(), most).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rated(stars: i64, at: i64) -> Opinion {
        Opinion {
            rating: Said {
                value: Rating::of(stars),
                changed_ms: Some(at),
            },
            ..Opinion::default()
        }
    }

    fn entry(title: &str) -> Entry {
        Entry {
            id: 0,
            song: TrackIdentity {
                title: title.to_owned(),
                artist: Some("Bj\u{f6}rk \"B\"".to_owned()),
                duration_ms: Some(240_000),
                isrc: Some("USRC17607839".to_owned()),
                ..TrackIdentity::default()
            },
            format: Format {
                codec: Some("FLAC".to_owned()),
                bit_depth: Some(16),
                ..Format::default()
            },
            album: Some(3),
            album_artist: Some("Various".to_owned()),
            place: (None, Some(7)),
            size: 9,
            can_go: true,
            opinion: rated(4, -5),
        }
    }

    fn taken<T: Paged>(pages: &[Vec<u8>]) -> Option<T> {
        let mut all = Reading::<T>::default();
        pages.iter().try_for_each(|page| all.take_page(page))?;
        Some(all.got)
    }

    #[test]
    fn every_word_is_read_as_it_was_written() {
        let failed = Failed {
            song: 3,
            name: "One.mp3".to_owned(),
            why: Failure::Full,
        };
        for word in [
            Word::Ask,
            Word::Reading(12),
            Word::Refused(Refusal::Busy),
            Word::Refused(Refusal::Large),
            Word::Next(4),
            Word::Page { page: 1, of: 2, now_ms: -7, lines: b"{}\n{}\n".to_vec() },
            Word::Page { page: 0, of: 1, now_ms: 7, lines: Vec::new() },
            Word::Begun,
            Word::Sent { failed: vec![failed], count: 5 },
            Word::Still,
            Word::Gone,
            Word::End,
        ] {
            assert_eq!(read(&letter(u64::MAX, &word)), Some((u64::MAX, word)));
        }
    }

    #[test]
    fn what_is_no_word_is_none() {
        let page = |page, of, bytes| letter(1, &Word::Page { page, of, now_ms: 0, lines: vec![b' '; bytes] });
        assert!(read(&page(0, 1, MOST_PAGE)).is_some());
        for bad in [
            &b""[..],
            b"[]",
            b"{\"is\":\"later\",\"run\":1}",
            b"{\"is\":\"ask\"}",
            b"\xff\xfe\n",
            &page(1, 1, 0),
            &page(0, MOST_PAGES + 1, 0),
            &page(0, 1, MOST_PAGE + 1),
        ] {
            assert_eq!(read(bad), None);
        }
    }

    #[test]
    fn a_library_is_read_as_it_was_told_page_by_page() {
        let mut songs = vec![entry("One"); 6_000];
        songs[1] = Entry { can_go: false, opinion: Opinion::default(), ..entry("Two") };
        let list = |name: &str, songs: Vec<usize>| Listed { name: name.to_owned(), songs, rules: None };
        let told = Catalogue {
            name: "Phone".to_owned(),
            count: songs.len(),
            // Told with each page, as it is then.
            now_ms: 0,
            free: Some(5),
            songs,
            lists: vec![list("Road", (0..5_000).collect()), list("Empty", Vec::new()), list("Last", vec![3])],
        };
        let pages = told.pages();
        assert!(pages.len() > 2 && pages.iter().all(|page| page.len() <= MOST_PAGE));
        assert_eq!(taken(&pages), Some(told));
        assert_eq!(taken::<Catalogue>(&Catalogue::default().pages()), Some(Catalogue::default()));
    }

    #[test]
    fn a_plan_is_read_as_it_was_told() {
        let plan = Plan {
            sends: (0..4_500).collect(),
            gets: (3, u64::MAX),
            gains: vec![
                Gain { name: "Road".to_owned(), onto: Some(2), songs: (0..4_100).map(Item::Comes).collect(), rules: None },
                Gain { name: "New".to_owned(), onto: None, songs: vec![Item::There(4)], rules: Some("{}".to_owned()) },
            ],
            words: vec![(Item::There(4), rated(0, 9)), (Item::Comes(1), rated(5, 8))],
        };
        assert_eq!(taken(&plan.pages()), Some(plan));
    }

    #[test]
    fn what_another_device_calls_things_is_cleaned_and_cut() {
        let bad = "Ro\u{202e}ad\u{200b}\n".to_owned() + &"x".repeat(1_000);
        let mut song = entry(&bad);
        song.song.album = Some("\u{200b}".to_owned());
        let told = Catalogue {
            count: 1,
            songs: vec![song.clone()],
            lists: vec![Listed { name: bad, songs: Vec::new(), rules: None }],
            ..Catalogue::default()
        };
        let read: Catalogue = taken(&told.pages()).unwrap();
        for name in [&read.songs[0].song.title, &read.lists[0].name] {
            assert!(name.starts_with("Roadx") && name.chars().count() <= MOST_TEXT, "{name}");
        }
        assert_eq!(read.songs[0].song.album, None);
        // One with nothing left of its name keeps its place.
        let nameless = json!({"list": "\u{200b}", "of": []});
        let mut lists = Catalogue::default();
        lists.take(&nameless, &mut Counted::default()).unwrap();
        assert_eq!(lists.lists[0].name, "Playlist");
        // This device's own song is compared as the other would read it.
        assert_eq!(read.songs[0], fit(song));
    }

    #[test]
    fn a_library_larger_than_any_is_not_taken() {
        let head = |songs: usize| format!("{}\n", json!({"songs": songs})).into_bytes();
        assert!(taken::<Catalogue>(&[head(MOST_SONGS)]).is_some());
        assert!(taken::<Catalogue>(&[head(MOST_SONGS + 1)]).is_none());
        // One that says it has few and tells many is not either.
        let mut told = Catalogue { songs: vec![entry("One"); MOST_SONGS], ..Catalogue::default() };
        let mut counted = Counted::default();
        assert_eq!(told.take(&written(&entry("One")), &mut counted), None);
        let list = json!({"list": "Mix", "of": [1]});
        told.lists = vec![Listed { name: "Mix".to_owned(), songs: Vec::new(), rules: None }; MOST_LISTS];
        assert_eq!(told.take(&list, &mut counted), None);
        told.lists.truncate(1);
        counted.listed = MOST_LISTED - 1;
        assert_eq!(told.take(&json!({"more": [1]}), &mut counted), Some(()));
        assert_eq!(told.take(&json!({"more": [1]}), &mut counted), None);
        // Nor is one without end that says nothing.
        let mut endless = Reading::<Catalogue>::default();
        let page = vec![b'\n'; MOST_PAGE];
        let most = MOST_TOLD / MOST_PAGE;
        assert!((0..most).all(|_| endless.take_page(&page).is_some()));
        assert_eq!(endless.take_page(&page), None);
    }

    #[test]
    fn rules_without_end_are_not_taken_and_the_playlist_keeps_its_place() {
        let list = |rules: &str| json!({"list": "Mix", "of": [], "rules": rules});
        let mut told = Catalogue::default();
        let mut counted = Counted::default();
        told.take(&list(&"x".repeat(MOST_RULES)), &mut counted).unwrap();
        told.take(&list(&"x".repeat(MOST_RULES + 1)), &mut counted).unwrap();
        assert_eq!([0, 1].map(|at| told.lists[at].rules.is_some()), [true, false]);
        for _ in 0..MOST_FILLED {
            told.take(&list("{}"), &mut counted).unwrap();
        }
        assert_eq!(told.lists.len(), MOST_FILLED + 2);
        assert_eq!(told.lists.iter().filter(|list| list.rules.is_some()).count(), MOST_FILLED);
    }

    #[test]
    fn rules_the_other_device_would_not_take_stay_and_all_else_is_told() {
        let long = "x".repeat(MOST_RULES + 1);
        let texts = (0..=MOST_FILLED).map(|at| at.to_string());
        let mut told = 0;
        let lists = std::iter::once(long.clone()).chain(texts).map(|text| Listed {
            name: "Mix".to_owned(),
            songs: Vec::new(),
            rules: Some(rules(&text, &mut told)),
        });
        let told = Catalogue { lists: lists.collect(), ..Catalogue::default() };
        let read: Catalogue = taken(&told.pages()).unwrap();
        assert_eq!(read, told);
        let kept = [0, MOST_FILLED + 1].map(|at| read.lists[at].rules.clone());
        assert_eq!(kept, [mark(&long), mark(&MOST_FILLED.to_string())].map(|mark| Some(Rules::Kept(mark))));
        assert_eq!(read.lists[MOST_FILLED].rules, Some(Rules::Told((MOST_FILLED - 1).to_string())));
    }

    #[test]
    fn a_song_whose_tags_end_in_a_space_is_the_same_on_both() {
        let mut song = entry(" One ");
        (song.song.artist, song.song.album) = (None, Some("Album ".to_owned()));
        let told = Catalogue { count: 1, songs: vec![song.clone()], ..Catalogue::default() };
        let read: Catalogue = taken(&told.pages()).unwrap();
        assert_eq!(read.songs[0], fit(song));
        assert_eq!(read.songs[0].song.title, "One");
    }
}
