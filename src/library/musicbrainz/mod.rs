//! What MusicBrainz (<https://musicbrainz.org>), an encyclopedia of music
//! anyone may ask and anyone may add to, knows of a song or an album of the
//! library: what it is asked ([`Question`]), what it answers ([`Release`]),
//! which of its releases the songs are from ([`matching`]), and what that
//! would change of their tags ([`changes`]). UI-free, and it neither asks
//! nor writes: asking is the app's (`crate::app::musicbrainz`), a question
//! a second, once the user asks to have something looked up.
//!
//! A release is one edition of an album: MusicBrainz has thirty of
//! "Discovery", which differ in the country, the year or the medium and
//! rarely in a song. A recording is one take of a song, which any number of
//! releases have.

pub(crate) mod changes;
pub(crate) mod cover;
pub(crate) mod matching;

use serde_json::Value;

use super::identity;
use super::web::encode;

const API: &str = "https://musicbrainz.org/ws/2";
/// The most of an answer that is read. A release of a hundred songs is
/// some 100 kB.
const MOST_ANSWER: usize = 8 << 20;
/// The most releases taken of an answer, the discs of one, the tracks of a
/// disc, and the characters of a name.
const MOST_RELEASES: usize = 100;
const MOST_DISCS: usize = 1_000;
const MOST_TRACKS: usize = 1_000;
const MOST_NAME: usize = 500;

/// What MusicBrainz is asked. It holds the ids or the titles, artists and
/// albums of what is looked up, and how many songs an album has, and
/// nothing else of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Question {
    /// The release of this id, with all its tracks.
    Release(String),
    /// The releases that have the recording of this id.
    WithRecording(String),
    /// The editions of the release group of this id, without their tracks.
    OfGroup(String),
    /// The recording of this id, with releases it is on.
    Recording(String),
    /// The releases a search finds, without their tracks. MusicBrainz is
    /// often too busy for a search when it still answers for an id.
    Releases(String),
    /// The recordings a search finds, with the releases each is on.
    Recordings(String),
}

impl Question {
    /// Where it is asked.
    pub(crate) fn url(&self) -> String {
        const WHOLE: &str = "inc=recordings+artist-credits+release-groups&fmt=json";
        const LISTED: &str = "inc=artist-credits+release-groups+media&limit=100&fmt=json";
        let search = |what: &str, query: &str| {
            let mut url = format!("{API}/{what}?fmt=json&limit=25&query=");
            encode(query, &mut url);
            url
        };
        match self {
            Self::Release(id) => format!("{API}/release/{id}?{WHOLE}"),
            Self::WithRecording(id) => format!("{API}/release?recording={id}&{LISTED}"),
            Self::OfGroup(id) => format!("{API}/release?release-group={id}&{LISTED}"),
            Self::Recording(id) => format!(
                "{API}/recording/{id}?inc=releases+artist-credits+release-groups+media&fmt=json"
            ),
            Self::Releases(query) => search("release", query),
            Self::Recordings(query) => search("recording", query),
        }
    }

    /// The releases a response comes to: none when MusicBrainz has none,
    /// and why when it is no answer.
    pub(crate) fn answer(&self, status: u16, body: &[u8]) -> Result<Vec<Release>, String> {
        // A release or a recording that was merged into another is answered
        // with that one, beside the address it is at now.
        let moved = status == 301 && matches!(self, Self::Release(_) | Self::Recording(_));
        match if moved { 200 } else { status } {
            200 if body.len() > MOST_ANSWER => Err("the answer is over 8 MiB".to_owned()),
            200 => {
                let said: Value = serde_json::from_slice(body).map_err(|error| error.to_string())?;
                Ok(self.read(&said))
            }
            // An id it does not know, or a question it cannot read.
            400 | 404 => Ok(Vec::new()),
            status => Err(format!("HTTP {status}")),
        }
    }

    fn read(&self, said: &Value) -> Vec<Release> {
        match self {
            Self::Release(_) => Release::read(said, true).into_iter().collect(),
            Self::WithRecording(_) | Self::OfGroup(_) | Self::Releases(_) => list(&said["releases"])
                .take(MOST_RELEASES)
                .filter_map(|release| Release::read(release, false))
                .collect(),
            Self::Recording(_) => recordings(std::slice::from_ref(said)),
            Self::Recordings(_) => {
                recordings(said["recordings"].as_array().map_or(&[], Vec::as_slice))
            }
        }
    }
}

/// An id of MusicBrainz' as a tag has it, when it is one: it goes into an
/// address.
pub(crate) fn id(text: &str) -> Option<String> {
    identity::recording_id(text)
}

/// The search for the releases called `album`, by `artist` where one is
/// known, those of `tracks` tracks first.
pub(crate) fn search_releases(
    album: &str,
    artist: Option<&str>,
    tracks: usize,
) -> Option<Question> {
    let query = [
        Some(term("release", album)?),
        artist.and_then(|artist| term("artist", first_of(artist))),
        Some(format!("tracks:{tracks}")),
    ];
    let query: Vec<String> = query.into_iter().flatten().collect();
    Some(Question::Releases(query.join(" ")))
}

/// The search for the recordings called `title`, by `artist`.
pub(crate) fn search_recordings(
    title: &str,
    artist: Option<&str>,
    album: Option<&str>,
) -> Option<Question> {
    let mut query = term("recording", title)?;
    // A title alone is any song's.
    query.push(' ');
    query.push_str(&term("artist", first_of(artist?))?);
    if let Some(album) = album.and_then(phrase) {
        // Those on the album first, not only them.
        query.push_str(&format!(" release:{album}"));
    }
    Some(Question::Recordings(query))
}

/// Who all of `artists` are by, when their first is one and the same: "A"
/// and "A feat. B" are both by A. Folded, as it is compared and looked for.
pub(crate) fn first_artist<'a>(artists: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut artists = artists.into_iter().map(identity::artist_key);
    let first = artists.next()??;
    artists.all(|artist| artist.as_ref() == Some(&first)).then_some(first)
}

/// The first of the artists a tag lists.
fn first_of(artist: &str) -> &str {
    artist.split(';').next().unwrap_or(artist)
}

/// `text` as a search takes it to be written so; none when it says nothing.
fn phrase(text: &str) -> Option<String> {
    let text = text.replace(['\\', '"'], " ");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| format!("\"{text}\""))
}

/// That `field` is to say `text`, for a search: as it is written, which
/// comes first, or each word of its name without what it says in brackets.
/// Both are one search, as each may be one MusicBrainz is too busy for.
/// None when it says nothing.
fn term(field: &str, text: &str) -> Option<String> {
    let written = phrase(text)?;
    let name = identity::fold_text(&identity::decomposed(&outside_brackets(text)));
    let words: Vec<String> = name.split(' ').filter_map(phrase).collect();
    if words.is_empty() || words.join(" ") == written.to_lowercase() {
        return Some(format!("+{field}:{written}"));
    }
    let words: Vec<String> = words.iter().map(|word| format!("{field}:{word}")).collect();
    let words = words.join(" AND ");
    Some(format!("+({field}:{written} OR ({words}))"))
}

/// `text` without its brackets and what is in them: "Discovery [FLAC]",
/// "Homogenic (Deluxe Edition)". All of it when that is all there is.
fn outside_brackets(text: &str) -> String {
    let mut depth = 0_usize;
    let mut outside = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                outside.push(' ');
            }
            letter if depth == 0 => outside.push(letter),
            _ => {}
        }
    }
    if outside.trim().is_empty() { text.to_owned() } else { outside }
}

/// What `text` says in brackets and after a spaced dash: "Song (Live)",
/// "Song - Live at Home".
fn asides(text: &str) -> String {
    let mut depth = 0_usize;
    let mut aside = String::new();
    for letter in text.chars() {
        match letter {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                aside.push(' ');
            }
            letter if depth > 0 => aside.push(letter),
            _ => {}
        }
    }
    let dashes = [" - ", " \u{2013} ", " \u{2014} "];
    if let Some((_, after)) = dashes.iter().find_map(|dash| text.split_once(dash)) {
        aside.push(' ');
        aside.push_str(after);
    }
    aside
}

/// An edition of an album, a single or whatever else was released.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Release {
    pub(crate) id: String,
    pub(crate) title: String,
    /// Who it is by, as it is credited: "A feat. B". Empty when the answer
    /// does not say.
    pub(crate) artist: String,
    /// Each of them.
    pub(crate) artists: Vec<String>,
    /// When this edition came out: a year, or a month or a day of one.
    pub(crate) date: Option<String>,
    /// When the first edition did.
    pub(crate) first_date: Option<String>,
    pub(crate) country: Option<String>,
    /// "Official", "Promotion", "Bootleg".
    pub(crate) status: Option<String>,
    /// Its release group: every edition of the album.
    pub(crate) group: String,
    /// "Album", "Single", "EP".
    pub(crate) kind: Option<String>,
    /// "Live", "Compilation", "Remix": what more it is.
    pub(crate) also: Vec<String>,
    /// What tells it from others of its name: "remastered".
    pub(crate) note: String,
    pub(crate) discs: Vec<Disc>,
    pub(crate) track_count: u32,
    /// All its tracks are here: it was asked for itself.
    pub(crate) whole: bool,
    /// Whether it has a front cover, where the answer says.
    pub(crate) front: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Disc {
    pub(crate) position: u32,
    /// "CD", "Digital Media", "12\" Vinyl".
    pub(crate) format: Option<String>,
    pub(crate) track_count: u32,
    /// Those the answer has: all of a whole release, one that was found by
    /// its recording, or none.
    pub(crate) tracks: Vec<Track>,
}

/// A track of a [`Release`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Track {
    pub(crate) position: u32,
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) artists: Vec<String>,
    pub(crate) length_ms: Option<u64>,
    /// The id of its recording.
    pub(crate) recording: String,
    /// What tells the recording from others of its name: "live, 2007".
    pub(crate) note: String,
}

impl Release {
    fn read(said: &Value, whole: bool) -> Option<Self> {
        let (artist, artists) = credit(&said["artist-credit"]);
        let group = &said["release-group"];
        let discs: Vec<Disc> = list(&said["media"])
            .take(MOST_DISCS)
            .zip(1..)
            .map(|(disc, place)| Disc::read(disc, place))
            .collect();
        let counted = || discs.iter().map(|disc| disc.track_count).sum();
        Some(Self {
            id: id(said["id"].as_str()?)?,
            title: text(&said["title"])?,
            artist,
            artists,
            date: date(&said["date"]),
            first_date: date(&group["first-release-date"]),
            country: text(&said["country"]),
            status: text(&said["status"]),
            group: text(&group["id"]).unwrap_or_default(),
            kind: text(&group["primary-type"]),
            also: list(&group["secondary-types"]).filter_map(text).collect(),
            note: text(&said["disambiguation"]).unwrap_or_default(),
            track_count: number(&said["track-count"]).unwrap_or_else(counted),
            discs,
            whole,
            front: said["cover-art-archive"]["front"].as_bool(),
        })
    }

    /// Every track the answer has, with the disc it is on.
    pub(crate) fn tracks(&self) -> impl Iterator<Item = (&Disc, &Track)> {
        self.discs
            .iter()
            .flat_map(|disc| disc.tracks.iter().map(move |track| (disc, track)))
    }

    /// The year this edition came out.
    pub(crate) fn year(&self) -> Option<u32> {
        year(self.date.as_deref())
    }

    /// The year the first edition did.
    pub(crate) fn first_year(&self) -> Option<u32> {
        year(self.first_date.as_deref())
    }
}

impl Disc {
    fn read(said: &Value, place: u32) -> Self {
        // A search names the one track it found "track".
        let tracks = list(&said["tracks"]).chain(list(&said["track"]));
        // How many of the disc's come before those listed.
        let before = number(&said["track-offset"]).unwrap_or(0);
        let tracks: Vec<Track> = tracks
            .take(MOST_TRACKS)
            .zip(before + 1..)
            .filter_map(|(track, place)| Track::read(track, place))
            .collect();
        Self {
            position: number(&said["position"]).unwrap_or(place),
            format: text(&said["format"]),
            track_count: number(&said["track-count"]).unwrap_or(tracks.len() as u32),
            tracks,
        }
    }
}

impl Track {
    fn read(said: &Value, place: u32) -> Option<Self> {
        let recording = &said["recording"];
        let (artist, artists) = credit(&said["artist-credit"]);
        Some(Self {
            position: number(&said["position"]).unwrap_or(place),
            title: text(&said["title"])?,
            artist,
            artists,
            length_ms: length(&said["length"]).or_else(|| length(&recording["length"])),
            recording: recording["id"].as_str().and_then(id).unwrap_or_default(),
            note: text(&recording["disambiguation"]).unwrap_or_default(),
        })
    }
}

/// The releases of the recordings a search found, each with the track of
/// it that is the recording.
fn recordings(said: &[Value]) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    // A video is no file of the library.
    let found = said.iter().filter(|found| found["video"].as_bool() != Some(true));
    for recording in found.take(MOST_RELEASES) {
        let Some(recording_id) = recording["id"].as_str().and_then(id) else {
            continue;
        };
        let (artist, artists) = credit(&recording["artist-credit"]);
        let note = text(&recording["disambiguation"]).unwrap_or_default();
        for release in list(&recording["releases"]).take(MOST_RELEASES) {
            let Some(mut release) = Release::read(release, false) else {
                continue;
            };
            for track in release.discs.iter_mut().flat_map(|disc| &mut disc.tracks) {
                track.recording.clone_from(&recording_id);
                track.note.clone_from(&note);
                track.length_ms = track.length_ms.or_else(|| length(&recording["length"]));
                if track.artist.is_empty() {
                    track.artist.clone_from(&artist);
                    track.artists.clone_from(&artists);
                }
            }
            if let Some(known) = releases.iter_mut().find(|known| known.id == release.id) {
                // Two takes of the song are on it.
                known.discs.append(&mut release.discs);
            } else if releases.len() < MOST_RELEASES {
                releases.push(release);
            }
        }
    }
    releases
}

fn list(said: &Value) -> impl Iterator<Item = &Value> {
    said.as_array().into_iter().flatten()
}

/// Whether `letter` is part of a name that is read: not a control, nor what
/// is there without being seen or turns the way the rest is read. The
/// joiners stay, which Persian words and emoji are written with.
fn is_read(letter: &char) -> bool {
    let hidden = matches!(
        letter,
        '\u{ad}'
            | '\u{61c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    );
    !letter.is_control() && !hidden
}

/// `text` without what is there without being read.
pub(crate) fn legible(text: &str) -> String {
    text.chars().filter(is_read).collect()
}

/// A name anyone may have written: on one line, without what is no part of
/// a text, and no longer than a name is.
fn text(said: &Value) -> Option<String> {
    let kept = said.as_str()?.chars().filter(is_read);
    let kept: String = kept.take(MOST_NAME).collect();
    let kept = kept.trim();
    (!kept.is_empty()).then(|| kept.to_owned())
}

fn number(said: &Value) -> Option<u32> {
    said.as_u64().and_then(|number| u32::try_from(number).ok())
}

fn length(said: &Value) -> Option<u64> {
    said.as_u64().filter(|&length| length > 0)
}

/// A date the tags can say: a year, or a month or a day of one.
fn date(said: &Value) -> Option<String> {
    let said = text(said)?;
    super::tag_writer::Date::parse(&said).map(|date| date.to_string())
}

fn year(date: Option<&str>) -> Option<u32> {
    date?.get(..4)?.parse().ok()
}

/// Who a credit names, as it is written ("A feat. B") and each.
fn credit(said: &Value) -> (String, Vec<String>) {
    let mut whole = String::new();
    let mut names = Vec::new();
    for part in list(said).take(MOST_RELEASES) {
        let Some(name) = text(&part["name"]) else {
            continue;
        };
        whole.push_str(&name);
        whole.push_str(part["joinphrase"].as_str().unwrap_or_default());
        names.push(name);
    }
    let whole: String = whole.chars().filter(is_read).collect();
    (whole.trim().chars().take(MOST_NAME).collect(), names)
}

/// Answers MusicBrainz gave on December 24, 2026, without the parts nothing
/// here reads, and with fewer releases of a recording than it has.
#[cfg(test)]
pub(crate) mod answers {
    /// A search for "Discovery" by Daft Punk, of 14 tracks.
    pub(crate) const DISCOVERY_SEARCH: &str = include_str!("answers/discovery-search.json");
    /// The release on CD, of February 26, 2001.
    pub(crate) const DISCOVERY_CD: &str = include_str!("answers/discovery-cd.json");
    /// The release on two records.
    pub(crate) const DISCOVERY_VINYL: &str = include_str!("answers/discovery-vinyl.json");
    pub(crate) const ALIVE_SEARCH: &str = include_str!("answers/alive-2007-search.json");
    /// The concert album.
    pub(crate) const ALIVE: &str = include_str!("answers/alive-2007.json");
    /// A search for "One More Time": the song, a cappella, remixed, live,
    /// mixed, and as a video.
    pub(crate) const ONE_MORE_TIME_SEARCH: &str =
        include_str!("answers/one-more-time-search.json");

    /// The answer for [`MERGED_ID`], with the status 301: the release it was
    /// merged into.
    pub(crate) const MERGED: &str = include_str!("answers/merged.json");
    pub(crate) const MERGED_ID: &str = "a82fd9b7-4129-4e44-8867-a1a21493ee8e";

    pub(crate) const DISCOVERY_CD_ID: &str = "d073287b-d1bd-4f11-a933-a4386f8cf701";
    pub(crate) const ALIVE_ID: &str = "d92ee9eb-569a-4b84-a7ec-3e805bb785b8";
    /// The recording of the album.
    pub(crate) const ONE_MORE_TIME_ID: &str = "60fa767a-d85d-4991-82bc-4294e0b11ae7";

    /// The one release of an answer to [`super::Question::Release`].
    pub(crate) fn whole(answer: &str) -> super::Release {
        let question = super::Question::Release(String::new());
        question.answer(200, answer.as_bytes()).unwrap().remove(0)
    }

    /// The releases of an answer to a search.
    pub(crate) fn found(answer: &str) -> Vec<super::Release> {
        let question = match answer.contains("\"recordings\"") {
            true => super::Question::Recordings(String::new()),
            false => super::Question::Releases(String::new()),
        };
        question.answer(200, answer.as_bytes()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::answers::*;
    use super::*;

    #[test]
    fn a_whole_release_is_read_with_its_discs_its_tracks_and_whose_they_are() {
        let cd = whole(DISCOVERY_CD);
        assert_eq!((cd.id.as_str(), cd.title.as_str()), (DISCOVERY_CD_ID, "Discovery"));
        assert_eq!((cd.artist.as_str(), &cd.artists[..]), ("Daft Punk", &["Daft Punk".to_owned()][..]));
        assert_eq!((cd.date.as_deref(), cd.year()), (Some("2001-02-26"), Some(2001)));
        assert_eq!((cd.country.as_deref(), cd.track_count), (Some("FR"), 14));
        assert_eq!((cd.whole, cd.front, cd.also.len()), (true, Some(true), 0));
        let (_, third) = cd.tracks().nth(2).unwrap();
        assert_eq!((third.position, third.title.as_str()), (3, "Digital Love"));
        assert_eq!(third.length_ms, Some(298_333));
        assert_eq!(third.note, "starts with a carry over");

        // A record's tracks are numbered from its first, whatever its side.
        let vinyl = whole(DISCOVERY_VINYL);
        let places: Vec<_> = (vinyl.tracks())
            .map(|(disc, track)| (disc.position, track.position))
            .collect();
        assert_eq!((places.len(), places[6], places[7]), (14, (1, 7), (2, 1)));

        // A guest is credited as MusicBrainz joins the names.
        let alive = whole(ALIVE);
        let (_, second) = alive.tracks().nth(1).unwrap();
        assert_eq!(second.artist, "Daft Punk feat. Busta Rhymes");
        assert_eq!(second.artists, ["Daft Punk", "Busta Rhymes"]);
        assert_eq!((alive.also, alive.front), (vec!["Live".to_owned()], Some(false)));
    }

    #[test]
    fn a_search_gives_releases_without_tracks_and_recordings_give_theirs() {
        let releases = found(DISCOVERY_SEARCH);
        assert_eq!(releases.len(), 25);
        assert!(releases.iter().all(|release| !release.whole && release.track_count == 14));
        assert_eq!(releases[1].tracks().count(), 0);

        let releases = found(ONE_MORE_TIME_SEARCH);
        let album = releases.iter().find(|release| release.title == "Discovery").unwrap();
        let (disc, track) = album.tracks().next().unwrap();
        assert_eq!((disc.position, track.position), (1, 1));
        assert_eq!(track.recording, ONE_MORE_TIME_ID);
        assert_eq!(track.length_ms, Some(321_000));
        assert_eq!(track.artist, "Daft Punk");
        let live = releases.iter().find(|release| release.title == "Alive 2006").unwrap();
        assert!(live.tracks().all(|(_, track)| track.note.starts_with("live, 2006")));
        // The single's video is no recording of a file.
        let ids: Vec<_> = releases.iter().flat_map(|release| release.tracks()).collect();
        assert!(ids.iter().all(|(_, track)| !track.recording.starts_with("1611a62a")));
    }

    #[test]
    fn what_is_not_known_is_no_failure_and_what_is_no_answer_is_one() {
        let question = Question::Release(DISCOVERY_CD_ID.to_owned());
        let unknown = br#"{"error":"Not Found"}"#;
        assert_eq!(question.answer(404, unknown), Ok(Vec::new()));
        assert_eq!(question.answer(400, unknown), Ok(Vec::new()));
        let none = br#"{"count":0,"offset":0,"releases":[]}"#;
        assert_eq!(Question::Releases(String::new()).answer(200, none), Ok(Vec::new()));
        for (status, body) in [(500, "{}"), (302, ""), (301, ""), (200, "<html>"), (200, "")] {
            assert!(question.answer(status, body.as_bytes()).is_err(), "{status} {body}");
        }
        assert!(question.answer(200, &vec![b' '; MOST_ANSWER + 1]).is_err());
        // Shapes it never sends are no release, and take nothing with them.
        for body in ["[]", "7", r#"{"id":"../x","title":"A"}"#, r#"{"releases":{"id":1}}"#] {
            assert_eq!(question.answer(200, body.as_bytes()), Ok(Vec::new()), "{body}");
        }
    }

    #[test]
    fn a_release_that_was_merged_is_the_one_it_is_now() {
        let question = Question::Release(MERGED_ID.to_owned());
        let releases = question.answer(301, MERGED.as_bytes()).unwrap();
        assert_eq!((releases.len(), releases[0].title.as_str()), (1, "Losing It"));
        assert_eq!(releases[0].id, "114bdc29-02ca-45e8-83cb-9b2dae354e20");
        assert_eq!(releases[0].tracks().count(), 3);
        // A search is never sent elsewhere.
        assert!(Question::Releases(String::new()).answer(301, MERGED.as_bytes()).is_err());
    }

    #[test]
    fn a_recording_that_is_asked_for_by_its_id_is_read_as_one_that_is_found() {
        let body = format!(
            r#"{{"id":"{ONE_MORE_TIME_ID}","title":"One More Time","length":320000,"video":false,
                "artist-credit":[{{"name":"Daft Punk"}}],
                "releases":[{{"id":"{DISCOVERY_CD_ID}","title":"Discovery","media":[
                    {{"position":1,"track-count":14,"tracks":[
                        {{"position":1,"number":"1","title":"One More Time"}}]}}]}}]}}"#
        );
        let question = Question::Recording(ONE_MORE_TIME_ID.to_owned());
        for status in [200, 301] {
            let releases = question.answer(status, body.as_bytes()).unwrap();
            let (_, track) = releases[0].tracks().next().unwrap();
            assert_eq!((releases.len(), releases[0].track_count), (1, 14));
            assert_eq!((track.recording.as_str(), track.length_ms), (ONE_MORE_TIME_ID, Some(320_000)));
            assert_eq!(track.artist, "Daft Punk");
        }
    }

    #[test]
    fn a_box_of_more_discs_than_a_hundred_is_read_whole() {
        let disc = r#"{"track-count":1,"tracks":[{"title":"A"}]}"#;
        let discs = vec![disc; 170].join(",");
        let body = format!(r#"{{"id":"{DISCOVERY_CD_ID}","title":"Box","media":[{discs}]}}"#);
        let release = whole(&body);
        assert_eq!((release.discs.len(), release.track_count), (170, 170));
        assert_eq!(release.tracks().last().unwrap().0.position, 170);
    }

    #[test]
    fn what_is_not_seen_is_no_part_of_a_name() {
        let body = format!(
            r#"{{"id":"{DISCOVERY_CD_ID}","title":"\u202eA\u200bB\u2066C\ufeff\u200cD",
                "artist-credit":[{{"name":"X\u200f","joinphrase":"\u202e & "}},{{"name":"Y"}}]}}"#
        );
        let release = whole(&body);
        assert_eq!(release.title, "ABC\u{200c}D");
        assert_eq!(release.artist, "X & Y");
    }

    #[test]
    fn songs_with_guests_are_by_the_one_they_all_have() {
        let by = |artists: &[&'static str]| first_artist(artists.iter().copied());
        assert_eq!(by(&["Daft Punk", "Daft Punk feat. X", "Daft Punk; Y"]).as_deref(), Some("daft punk"));
        assert_eq!(by(&["Daft Punk", "X feat. Daft Punk"]), None);
        assert_eq!(by(&[]), None);
    }

    #[test]
    fn a_name_is_kept_on_one_line_and_to_a_length() {
        let body = format!(
            r#"{{"id":"{DISCOVERY_CD_ID}","title":"A\nB\u0000{}","date":"2001-13"}}"#,
            "x".repeat(2_000)
        );
        let question = Question::Release(String::new());
        let release = question.answer(200, body.as_bytes()).unwrap().remove(0);
        assert!(release.title.starts_with("ABx"));
        assert_eq!(release.title.chars().count(), MOST_NAME);
        assert_eq!(release.date, None, "no date a tag can say");
    }

    #[test]
    fn questions_hold_only_what_they_ask_by() {
        let url = |question: Option<Question>| question.unwrap().url();
        assert_eq!(
            url(search_releases("Homogenic", Some("Radiohead; X"), 10)),
            "https://musicbrainz.org/ws/2/release?fmt=json&limit=25&query=\
             %2Brelease%3A%22Homogenic%22%20%2Bartist%3A%22Radiohead%22%20tracks%3A10"
        );
        assert!(Question::OfGroup("g".to_owned()).url().contains("release?release-group=g&"));
        assert!(Question::Recording("r".to_owned()).url().contains("/recording/r?"));
        // As it is written or by the words of the name, in one search;
        // quotes end no phrase.
        let query = |question: Option<Question>| match question {
            Some(Question::Releases(query) | Question::Recordings(query)) => query,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            query(search_releases("Homogénic (Deluxe)", Some("Bj\u{f6}rk"), 10)),
            "+(release:\"Homogénic (Deluxe)\" OR (release:\"homogenic\")) \
             +(artist:\"Bj\u{f6}rk\" OR (artist:\"bjork\")) tracks:10"
        );
        assert_eq!(
            query(search_releases("(What's the Story)", None, 12)),
            "+(release:\"(What's the Story)\" OR \
             (release:\"whats\" AND release:\"the\" AND release:\"story\")) tracks:12"
        );
        let song = query(search_recordings(r#"A "B\" OR *"#, Some("C"), Some("D")));
        assert!(song.starts_with(r#"+(recording:"A B OR *" OR ("#), "{song}");
        assert!(song.ends_with(r#" +artist:"C" release:"D""#), "{song}");
        // A title alone, or nothing, is not asked.
        assert_eq!(search_recordings("Intro", None, None), None);
        assert_eq!(search_releases(" ", Some("A"), 1), None);
        assert_eq!(id("60FA767A-d85d-4991-82bc-4294e0b11ae7"), Some(ONE_MORE_TIME_ID.to_owned()));
        assert_eq!(id("../release"), None);
    }
}
