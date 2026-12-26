//! The Artists tab: everyone the library's tracks credit, as a grid of
//! covers (each the cover of an album of theirs), and the one of them that
//! is open over the window with every song they are on. How they are shown
//! is the user's choice, kept beside the workspace as a few lines of text,
//! a choice a line, as the Albums tab's is. A line this version does not
//! know is passed over, and one that is missing is the default.

use std::cmp::{Ordering, Reverse};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use nsh_core::prelude::SharedString;

use super::albums::Size;
use super::thumbnails::Source;
use crate::library::rules::Field;
use crate::library::{Search, Track, VARIOUS_ARTISTS};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-artists-v1";
/// The genres the open artist's header names at most, and the artists the
/// open genre's does.
const MAX_NAMED: usize = 3;

/// Where a credit of featured artists splits: what parts the values of a
/// tag that has several, and the words that bring a guest in. Matched
/// lowercased.
const FEATURE_JOINS: [&str; 20] = [
    "\0",
    ";",
    " feat. ",
    " feat ",
    " ft. ",
    " ft ",
    " featuring ",
    " (feat. ",
    " (feat ",
    " (ft. ",
    " (ft ",
    " (featuring ",
    " (with ",
    " [feat. ",
    " [feat ",
    " [ft. ",
    " [ft ",
    " [featuring ",
    " [with ",
    " with ",
];
/// Where else a shared credit splits once every name is its own artist:
/// "A, B & C", "A x B". A band named so splits too.
const EVERY_JOINS: [&str; 7] = [",", " & ", " / ", " x ", " vs. ", " vs ", " + "];
/// What brings a guest into a title: "Song (feat. B)".
const TITLE_MARKERS: [&str; 12] = [
    "(feat. ",
    "(feat ",
    "(ft. ",
    "(ft ",
    "(featuring ",
    "(with ",
    "[feat. ",
    "[feat ",
    "[ft. ",
    "[ft ",
    "[featuring ",
    "[with ",
];

/// The order the grid's artists are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Order {
    /// By name, a leading "The" passed over.
    #[default]
    Name,
    /// The most songs first.
    Songs,
    /// Whose music last came into the library first.
    Added,
    /// The most listened to first.
    Plays,
}

impl Order {
    pub(super) const ALL: [Self; 4] = [Self::Name, Self::Songs, Self::Added, Self::Plays];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Songs => "Most songs",
            Self::Added => "Recently added",
            Self::Plays => "Most played",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Songs => "songs",
            Self::Added => "added",
            Self::Plays => "plays",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|order| order.slug() == slug)
    }
}

/// The order of the open artist's songs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SongOrder {
    /// Album by album, the oldest first, each in disc and track order;
    /// songs of no album last.
    #[default]
    Album,
    Title,
    /// The newest music first.
    Newest,
    /// The most listened to first.
    Plays,
}

impl SongOrder {
    pub(super) const ALL: [Self; 4] = [Self::Album, Self::Title, Self::Newest, Self::Plays];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Album => "Album",
            Self::Title => "Title",
            Self::Newest => "Newest",
            Self::Plays => "Most played",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Album => "album",
            Self::Title => "title",
            Self::Newest => "newest",
            Self::Plays => "plays",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|order| order.slug() == slug)
    }
}

/// How a credit that names more than one artist is read. Artists a file
/// has as values of their own ([`Track::artists`]) are each one whatever
/// the user chose; this is of what one value says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Credits {
    /// A value of the artist tag is one artist, whatever it says.
    Tagged,
    /// Guests have entries of their own: "A feat. B" and "Song (feat. B)"
    /// are of A and of B; "A & B" stays one.
    #[default]
    Featured,
    /// Every name has an entry of its own: "A & B", "A, B" and "A x B"
    /// too.
    Every,
}

impl Credits {
    pub(super) const ALL: [Self; 3] = [Self::Tagged, Self::Featured, Self::Every];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Tagged => "Never",
            Self::Featured => "Features",
            Self::Every => "Every name",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Tagged => "tagged",
            Self::Featured => "featured",
            Self::Every => "every",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|credits| credits.slug() == slug)
    }
}

/// What the user chose of the Artists tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Preferences {
    pub(super) size: Size,
    pub(super) order: Order,
    pub(super) credits: Credits,
    /// A track's album artist is on it too, as its artist is.
    pub(super) album_artists: bool,
    /// The order of the open artist's songs.
    pub(super) songs: SongOrder,
    /// The open artist shows a cover beside what it tells of them.
    pub(super) cover: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            size: Size::Medium,
            order: Order::default(),
            credits: Credits::default(),
            album_artists: false,
            songs: SongOrder::default(),
            cover: true,
        }
    }
}

/// An artist of the grid, or a genre of the Genres tab's: what its tile
/// shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tile {
    /// What names it among the others: its name, lowercased.
    pub(super) key: SharedString,
    pub(super) name: SharedString,
    /// "12 songs · 3 albums".
    pub(super) detail: SharedString,
    pub(super) cover: Source,
}

/// What the open artist's header tells of them, or the open genre's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) name: SharedString,
    /// What an artist plays the most of ("Rock, Pop"), and who a genre has
    /// the most songs of; empty while untold.
    pub(super) about: SharedString,
    pub(super) songs: usize,
    pub(super) albums: usize,
    pub(super) duration_ms: u64,
    pub(super) plays: u64,
    pub(super) cover: Source,
}

/// The choices who a track credits is read by.
type Read = (Credits, bool);

#[derive(Clone, Default)]
pub(super) struct State {
    pub(super) preferences: Preferences,
    /// The artists the tab shows: those the search finds, in the order the
    /// user chose. None while they are behind.
    tiles: Vec<Tile>,
    /// Everyone the tracks credit, read as the tiles were last made, and
    /// how: a search is of these, and does not read every credit again.
    /// None once the tracks differ.
    credited: Option<(Read, Vec<Credited>)>,
    /// The tiles are behind the tracks, the search or the choices: they are
    /// made when the tab shows ([`Self::list`]).
    stale: bool,
    /// The artist that is open over the window, by their key.
    opened: Option<SharedString>,
    /// What the open artist's header tells, once it is worked out.
    summary: Option<Summary>,
    /// The summary is behind the tracks, or of another artist.
    stale_summary: bool,
}

impl State {
    pub(super) fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// Whether the tiles are to be made again.
    pub(super) fn is_stale(&self) -> bool {
        self.stale
    }

    /// The search or the order differs from what the tiles were made of.
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
        self.tiles = Vec::new();
    }

    /// The tracks, or who they are read as crediting, differ from what the
    /// tiles and the summary were made of.
    pub(super) fn tracks_changed(&mut self) {
        self.mark_stale();
        self.credited = None;
        self.stale_summary = self.opened.is_some();
    }

    /// The artist that is open over the window.
    pub(super) fn opened(&self) -> Option<&SharedString> {
        self.opened.as_ref()
    }

    pub(super) fn summary(&self) -> Option<&Summary> {
        self.summary.as_ref()
    }

    /// Whether the open artist's summary is to be worked out again.
    pub(super) fn needs_summary(&self) -> bool {
        self.stale_summary
    }

    /// Opens the artist `key` names; false when they already were.
    pub(super) fn open(&mut self, key: SharedString) -> bool {
        if self.opened.as_ref() == Some(&key) {
            return false;
        }
        self.opened = Some(key);
        self.summary = None;
        self.stale_summary = true;
        true
    }

    /// Closes the open artist; false when none was.
    pub(super) fn close(&mut self) -> bool {
        self.summary = None;
        self.stale_summary = false;
        self.opened.take().is_some()
    }

    /// Makes the tiles of everyone the present tracks among `tracks` credit
    /// that `query` finds (by name, or by any of their songs), in the order
    /// the user chose.
    pub(super) fn list(&mut self, tracks: &[Track], query: &str) {
        let read = (self.preferences.credits, self.preferences.album_artists);
        let (_, found) = match self.credited.take().filter(|(was, _)| *was == read) {
            Some(credited) => self.credited.insert(credited),
            None => self
                .credited
                .insert((read, credited(tracks, &Crediting::of(&self.preferences)))),
        };
        self.tiles = tiles(Field::Artist, found, tracks, query, self.preferences.order);
        self.stale = false;
    }

    /// Works out what the open artist's header tells, from `tracks`; an
    /// artist no present track credits any longer closes. True when they
    /// closed.
    pub(super) fn summarize(&mut self, tracks: &[Track]) -> bool {
        self.stale_summary = false;
        let Some(key) = &self.opened else {
            return false;
        };
        let crediting = Crediting::of(&self.preferences);
        let mut name = None;
        let songs: Vec<&Track> = tracks
            .iter()
            .filter(|track| track.present)
            .filter(|&track| match crediting.name_in(track, key.as_str()) {
                Some(credited) => {
                    name.get_or_insert(credited);
                    true
                }
                None => false,
            })
            .collect();
        let Some(name) = name else {
            return self.close();
        };
        let about = commonest(songs.iter().flat_map(|track| track.genres()));
        self.summary = Some(Summary::of(name, about, &songs));
        false
    }

    /// Where in `tracks` the present songs the artist `key` names is on
    /// are, in the order the user chose for them.
    pub(super) fn songs(&self, tracks: &[Track], key: &str) -> Vec<usize> {
        let crediting = Crediting::of(&self.preferences);
        let mut positions: Vec<usize> = tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.present && crediting.name_in(track, key).is_some())
            .map(|(at, _)| at)
            .collect();
        sort_songs(&mut positions, tracks, self.preferences.songs);
        positions
    }

    /// Everyone `track` credits, by key and as it names them, read as the
    /// user chose.
    pub(super) fn credited_by<'t>(&self, track: &'t Track) -> Vec<(String, &'t str)> {
        Crediting::of(&self.preferences).names(track)
    }

    /// Whether `track` credits the artist `key` names, read as the user
    /// chose.
    pub(super) fn credits(&self, track: &Track, key: &str) -> bool {
        Crediting::of(&self.preferences)
            .name_in(track, key)
            .is_some()
    }

    /// Where in `tracks` the open artist's songs are, as the open artist
    /// lists them; none while no one is open.
    pub(super) fn rows(&self, tracks: &[Track]) -> Vec<usize> {
        self.opened
            .as_ref()
            .map_or_else(Vec::new, |key| self.songs(tracks, key))
    }
}

impl Summary {
    /// What `songs` come to, those of what is called `name`; not empty.
    pub(super) fn of(name: &str, about: String, songs: &[&Track]) -> Self {
        Self {
            name: name.to_owned().into(),
            about: about.into(),
            songs: songs.len(),
            albums: album_count(songs),
            duration_ms: songs
                .iter()
                .map(|track| track.duration_ms.unwrap_or(0))
                .sum(),
            plays: songs.iter().map(|track| u64::from(track.play_count)).sum(),
            cover: cover(songs),
        }
    }
}

/// The tiles of those of `credited` that `query` finds, by any of their
/// songs among `tracks` or by their name, in `order`. They are values of
/// `field`: a filter on it is of them, not of all their songs are of.
pub(super) fn tiles(
    field: Field,
    credited: &[Credited],
    tracks: &[Track],
    query: &str,
    order: Order,
) -> Vec<Tile> {
    struct Found {
        tile: Tile,
        sorted_by: String,
        songs: usize,
        added: i64,
        plays: u64,
    }

    let search = Search::of(query);
    let mut found: Vec<Found> = Vec::new();
    for one in credited {
        let songs: Vec<&Track> = one.positions.iter().map(|&at| &tracks[at]).collect();
        if !search.finds_for(field, &one.name, &songs) && !search.finds_in(&one.name) {
            continue;
        }
        found.push(Found {
            sorted_by: sort_name(&one.key),
            tile: Tile {
                key: one.key.clone().into(),
                name: one.name.clone().into(),
                detail: detail(songs.len(), album_count(&songs)).into(),
                cover: cover(&songs),
            },
            songs: songs.len(),
            added: songs
                .iter()
                .map(|track| track.modified_ns)
                .max()
                .unwrap_or(0),
            plays: songs.iter().map(|track| u64::from(track.play_count)).sum(),
        });
    }
    // By name first: the other sorts keep it among those they find equal.
    found.sort_by(|left, right| left.sorted_by.cmp(&right.sorted_by));
    match order {
        Order::Name => {}
        Order::Songs => found.sort_by_key(|found| Reverse(found.songs)),
        Order::Added => found.sort_by_key(|found| Reverse(found.added)),
        Order::Plays => found.sort_by_key(|found| Reverse(found.plays)),
    }
    found.into_iter().map(|found| found.tile).collect()
}

/// How the user chose to read who a track credits.
struct Crediting {
    /// Where an artist tag splits.
    joins: &'static [&'static str],
    /// Guests named in a title count.
    titles: bool,
    album_artists: bool,
}

const NO_JOINS: [&str; 0] = [];
const ALL_JOINS: [&str; FEATURE_JOINS.len() + EVERY_JOINS.len()] = {
    let mut all = [""; FEATURE_JOINS.len() + EVERY_JOINS.len()];
    let mut at = 0;
    while at < FEATURE_JOINS.len() {
        all[at] = FEATURE_JOINS[at];
        at += 1;
    }
    while at < all.len() {
        all[at] = EVERY_JOINS[at - FEATURE_JOINS.len()];
        at += 1;
    }
    all
};

impl Crediting {
    fn of(preferences: &Preferences) -> Self {
        Self {
            joins: match preferences.credits {
                Credits::Tagged => &NO_JOINS,
                Credits::Featured => &FEATURE_JOINS,
                Credits::Every => &ALL_JOINS,
            },
            titles: preferences.credits != Credits::Tagged,
            album_artists: preferences.album_artists,
        }
    }

    /// Everyone `track` credits, each once, by key: its artists, then its
    /// album artists where they count, then the guests its title names
    /// where they count.
    fn names<'t>(&self, track: &'t Track) -> Vec<(String, &'t str)> {
        let mut names: Vec<(String, &str)> = Vec::new();
        let mut add = |name: &'t str| {
            let key = key(name);
            if !key.is_empty() && names.iter().all(|(other, _)| *other != key) {
                names.push((key, name));
            }
        };
        for artist in track.artists() {
            split(artist, self.joins).into_iter().for_each(&mut add);
        }
        if self.album_artists {
            let filed = track
                .album_artists()
                .filter(|artist| !artist.eq_ignore_ascii_case(VARIOUS_ARTISTS));
            for artist in filed {
                split(artist, self.joins).into_iter().for_each(&mut add);
            }
        }
        if self.titles {
            featured_in(&track.title).into_iter().for_each(&mut add);
        }
        names
    }

    /// How `track` names the artist `key` names, when it credits them.
    fn name_in<'t>(&self, track: &'t Track, key: &str) -> Option<&'t str> {
        self.names(track)
            .into_iter()
            .find(|(credited, _)| credited == key)
            .map(|(_, name)| name)
    }
}

/// An artist, as the tracks credit them; or a genre, as they are of it.
#[derive(Debug, Clone)]
pub(super) struct Credited {
    pub(super) key: String,
    /// How the first of their tracks names them.
    pub(super) name: String,
    /// Where their present tracks are in the tracks, in its order.
    pub(super) positions: Vec<usize>,
}

/// Everyone the present tracks among `tracks` credit, in the order they
/// first come.
fn credited(tracks: &[Track], crediting: &Crediting) -> Vec<Credited> {
    let mut found: Vec<Credited> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (position, track) in tracks.iter().enumerate() {
        if !track.present {
            continue;
        }
        for (key, name) in crediting.names(track) {
            let at = match index.get(&key) {
                Some(&at) => at,
                None => {
                    index.insert(key.clone(), found.len());
                    found.push(Credited {
                        key,
                        name: name.to_owned(),
                        positions: Vec::new(),
                    });
                    found.len() - 1
                }
            };
            found[at].positions.push(position);
        }
    }
    found
}

/// What names an artist among the others.
fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The names in `credit`, split where any of `joins` is (matched
/// lowercased), trimmed of space and brackets; none empty.
fn split<'a>(credit: &'a str, joins: &[&str]) -> Vec<&'a str> {
    // ASCII lowercasing keeps every byte where it was.
    let lower = credit.to_ascii_lowercase();
    let mut names = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < lower.len() {
        match joins.iter().find(|join| lower[at..].starts_with(**join)) {
            Some(join) => {
                names.push(&credit[start..at]);
                at += join.len();
                start = at;
            }
            None => at += lower[at..].chars().next().map_or(1, char::len_utf8),
        }
    }
    names.push(&credit[start..]);
    names
        .into_iter()
        .map(|name| {
            name.trim_matches(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']'))
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// The guests `title` names: "Song (feat. A & B)" names A and B.
fn featured_in(title: &str) -> Vec<&str> {
    let lower = title.to_ascii_lowercase();
    let mut names = Vec::new();
    for marker in TITLE_MARKERS {
        let mut from = 0;
        while let Some(found) = lower[from..].find(marker) {
            let start = from + found + marker.len();
            let end = lower[start..]
                .find([')', ']'])
                .map_or(lower.len(), |at| start + at);
            names.extend(split(&title[start..end], &ALL_JOINS));
            from = end;
        }
    }
    names
}

/// `key` as the grid sorts by it: a leading "the " passed over.
fn sort_name(key: &str) -> String {
    key.strip_prefix("the ").unwrap_or(key).to_owned()
}

/// How many albums `songs` are of.
fn album_count(songs: &[&Track]) -> usize {
    let mut albums: Vec<&str> = songs
        .iter()
        .map(|track| track.album_identity())
        .filter(|album| !album.is_empty())
        .collect();
    albums.sort_unstable();
    albums.dedup();
    albums.len()
}

/// "12 songs · 3 albums"; "1 song" of songs on no album.
fn detail(songs: usize, albums: usize) -> String {
    let counted = |count: usize, one: &str| {
        if count == 1 {
            format!("1 {one}")
        } else {
            format!("{count} {one}s")
        }
    };
    if albums == 0 {
        counted(songs, "song")
    } else {
        format!(
            "{} \u{b7} {}",
            counted(songs, "song"),
            counted(albums, "album")
        )
    }
}

/// The cover that shows an artist: the album most of `songs` are of, the
/// newest of those that tie; the first song's own while none is of one.
/// `songs` is not empty.
fn cover(songs: &[&Track]) -> Source {
    let mut albums: HashMap<&str, (usize, Option<u32>, usize)> = HashMap::new();
    for (at, track) in songs.iter().enumerate() {
        let album = track.album_identity();
        if album.is_empty() {
            continue;
        }
        let entry = albums.entry(album).or_insert((0, track.year, at));
        entry.0 += 1;
        entry.1 = entry.1.max(track.year);
    }
    let chosen = albums
        .into_values()
        .max_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| right.2.cmp(&left.2))
        })
        .map_or(0, |(_, _, at)| at);
    Source::of(songs[chosen])
}

/// The few of `names` that come the most often, the commonest first,
/// whatever their case.
pub(super) fn commonest<'t>(names: impl Iterator<Item = &'t str>) -> String {
    /// How a name is first spelled, how often it comes, and its place
    /// among the names, which goes before that of another as common.
    type Count<'t> = (&'t str, usize, usize);
    let mut spelled: HashMap<&str, usize> = HashMap::new();
    let mut keys: HashMap<String, usize> = HashMap::new();
    let mut counts: Vec<Count<'_>> = Vec::new();
    for name in names {
        // A name is put in lower case once for each way it is spelled.
        let at = *spelled.entry(name).or_insert_with(|| {
            *keys.entry(name.to_lowercase()).or_insert_with(|| {
                counts.push((name, 0, counts.len()));
                counts.len() - 1
            })
        });
        counts[at].1 += 1;
    }
    counts.sort_by_key(|&(_, count, at)| (Reverse(count), at));
    let named: Vec<&str> = counts.iter().take(MAX_NAMED).map(|&(name, ..)| name).collect();
    named.join(", ")
}

/// Puts `positions`, of `tracks`, in `order`.
pub(super) fn sort_songs(positions: &mut [usize], tracks: &[Track], order: SongOrder) {
    // An album is as old as the oldest of its songs here.
    let mut years: HashMap<&str, u32> = HashMap::new();
    for &at in positions.iter() {
        let track = &tracks[at];
        if let Some(year) = track.year {
            let oldest = years.entry(track.album_identity()).or_insert(year);
            *oldest = (*oldest).min(year);
        }
    }
    let year = |track: &Track| years.get(track.album_identity()).copied();
    let by_album = |left: &Track, right: &Track| -> Ordering {
        let loose = |track: &Track| track.album_identity().is_empty();
        loose(left)
            .cmp(&loose(right))
            .then_with(|| {
                let year = |track| year(track).unwrap_or(u32::MAX);
                year(left).cmp(&year(right))
            })
            .then_with(|| left.album_key().cmp(right.album_key()))
            .then_with(|| left.album_identity().cmp(right.album_identity()))
            .then_with(|| {
                left.disc_number
                    .unwrap_or(1)
                    .cmp(&right.disc_number.unwrap_or(1))
            })
            .then_with(|| {
                let number = |track: &Track| track.track_number.unwrap_or(u32::MAX);
                number(left).cmp(&number(right))
            })
            .then_with(|| left.title_key().cmp(right.title_key()))
            .then_with(|| left.id.cmp(&right.id))
    };
    positions.sort_by(|&left, &right| {
        let (left, right) = (&tracks[left], &tracks[right]);
        match order {
            SongOrder::Album => Ordering::Equal,
            SongOrder::Title => left.title_key().cmp(right.title_key()),
            // An untold year last.
            SongOrder::Newest => {
                Reverse(left.year.or(year(left))).cmp(&Reverse(right.year.or(year(right))))
            }
            SongOrder::Plays => right.play_count.cmp(&left.play_count),
        }
        .then_with(|| by_album(left, right))
    });
}

/// What the user chose last, or the defaults.
pub(super) fn saved() -> Preferences {
    match load_from(&choice_path()) {
        Ok(preferences) => preferences.unwrap_or_default(),
        Err(error) => {
            eprintln!("Artist preferences restore failed: {error}");
            Preferences::default()
        }
    }
}

/// Keeps `preferences` for the next launch.
pub(super) fn save(preferences: Preferences) {
    if let Err(error) = save_to(&choice_path(), preferences) {
        eprintln!("Artist preferences save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/artists-v1.txt")
}

fn load_from(path: &Path) -> StoreResult<Option<Preferences>> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    parse(&contents).map(Some)
}

fn parse(contents: &str) -> StoreResult<Preferences> {
    let mut lines = contents.lines();
    if lines.next() != Some(HEADER) {
        return Err("unknown artists header".into());
    }
    let either = |value: &str, yes: &str, no: &str, what: &'static str| match value {
        _ if value == yes => Ok(true),
        _ if value == no => Ok(false),
        _ => Err(what),
    };
    let mut preferences = Preferences::default();
    for line in lines {
        match line.split_once('=') {
            Some(("size", value)) => {
                preferences.size = Size::from_slug(value).ok_or("unknown artist size")?;
            }
            Some(("order", value)) => {
                preferences.order = Order::from_slug(value).ok_or("unknown artist order")?;
            }
            Some(("credits", value)) => {
                preferences.credits = Credits::from_slug(value).ok_or("unknown credits")?;
            }
            Some(("album-artists", value)) => {
                preferences.album_artists =
                    either(value, "counted", "ignored", "unknown album artists choice")?;
            }
            Some(("songs", value)) => {
                preferences.songs = SongOrder::from_slug(value).ok_or("unknown song order")?;
            }
            Some(("cover", value)) => {
                preferences.cover = either(value, "shown", "hidden", "unknown cover choice")?;
            }
            _ => {}
        }
    }
    Ok(preferences)
}

fn save_to(path: &Path, preferences: Preferences) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let album_artists = if preferences.album_artists {
        "counted"
    } else {
        "ignored"
    };
    let cover = if preferences.cover { "shown" } else { "hidden" };
    fs::write(
        path,
        format!(
            "{HEADER}\nsize={}\norder={}\ncredits={}\nalbum-artists={album_artists}\nsongs={}\ncover={cover}\n",
            preferences.size.slug(),
            preferences.order.slug(),
            preferences.credits.slug(),
            preferences.songs.slug(),
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::library::{test_track, test_update};

    /// Song `id` titled `title`, by `artist`, of `album` (none when empty).
    fn song(id: i64, title: &str, artist: &str, album: &str, year: u32) -> Track {
        let path = PathBuf::from(format!("/music/{album}/{id}.flac"));
        let album = Some(album).filter(|album| !album.is_empty());
        let mut track = test_track(id, path, album);
        track.modified_ns = id;
        let mut update = test_update(id, title);
        update.metadata.album = album.map(str::to_owned);
        update.metadata.artist = Some(artist.to_owned());
        update.metadata.year = Some(year);
        update.metadata.track_number = Some(id as u32);
        update.metadata.duration_ms = Some(60_000);
        update.metadata.genre = Some("Rock".to_owned());
        track.apply(update);
        track
    }

    /// Ann's two albums, a song of Bo's that Ann is a guest on, one Cy and
    /// Di share, and The Eels on no album.
    fn library() -> Vec<Track> {
        vec![
            song(1, "One", "Ann", "Blue", 1990),
            song(2, "Two", "Ann", "Blue", 1990),
            song(3, "Three", "Ann", "Red", 2001),
            song(4, "Four (feat. Ann)", "Bo", "Amber", 2020),
            song(5, "Five", "Cy & Di", "Cyan", 2005),
            song(6, "Six", "The Eels", "", 2010),
        ]
    }

    fn names(state: &mut State, tracks: &[Track], query: &str) -> Vec<String> {
        state.list(tracks, query);
        state
            .tiles()
            .iter()
            .map(|tile| tile.name.to_string())
            .collect()
    }

    #[test]
    fn shared_credits_split_as_the_user_chose() {
        let joined = |credit, joins: &[&str]| split(credit, joins);
        assert_eq!(joined("A feat. B", &NO_JOINS), ["A feat. B"]);
        assert_eq!(joined("A Feat. B; C", &FEATURE_JOINS), ["A", "B", "C"]);
        assert_eq!(joined("A (ft. B)", &FEATURE_JOINS), ["A", "B"]);
        assert_eq!(joined("A & B", &FEATURE_JOINS), ["A & B"]);
        assert_eq!(joined("A & B, C x D", &ALL_JOINS), ["A", "B", "C", "D"]);
        assert_eq!(joined("AC/DC", &ALL_JOINS), ["AC/DC"]);
        assert_eq!(featured_in("Song (feat. A & B) [with C]"), ["A", "B", "C"]);
        assert!(featured_in("Song (Live)").is_empty());
    }

    #[test]
    fn the_artists_are_listed_in_the_order_chosen_and_searched_by_their_songs() {
        let tracks = library();
        let mut state = State::default();
        state.mark_stale();
        assert!(state.is_stale());

        assert_eq!(
            names(&mut state, &tracks, ""),
            ["Ann", "Bo", "Cy & Di", "The Eels"]
        );
        assert!(!state.is_stale());
        state.preferences.order = Order::Songs;
        assert_eq!(names(&mut state, &tracks, "")[0], "Ann");
        state.preferences.order = Order::Added;
        assert_eq!(names(&mut state, &tracks, "")[0], "The Eels");

        state.preferences.order = Order::Name;
        state.preferences.credits = Credits::Every;
        assert_eq!(
            names(&mut state, &tracks, ""),
            ["Ann", "Bo", "Cy", "Di", "The Eels"]
        );
        state.preferences.credits = Credits::Tagged;
        assert_eq!(
            names(&mut state, &tracks, ""),
            ["Ann", "Bo", "Cy & Di", "The Eels"]
        );

        // By name, or by a song.
        assert_eq!(names(&mut state, &tracks, " EELS "), ["The Eels"]);
        assert_eq!(names(&mut state, &tracks, "cyan"), ["Cy & Di"]);
        assert!(names(&mut state, &tracks, "nobody").is_empty());
    }

    #[test]
    fn an_artist_is_found_without_the_accents_and_punctuation_of_their_name_or_songs() {
        let tracks = [
            song(1, "Svefn-g-englar", "Sigur Rós", "Ágætis byrjun", 1999),
            song(2, "T.N.T.", "AC/DC", "", 1975),
            song(3, "Hunter (feat. Ólöf)", "Björk", "", 1997),
            song(4, "Pardon", "!!!", "", 2007),
        ];
        let mut state = State::default();
        let mut found = |query: &str| names(&mut state, &tracks, query);
        for query in ["sigur ros", "Sigur Rós", "agaetis", "svefn g englar"] {
            assert_eq!(found(query), ["Sigur Rós"], "{query}");
        }
        for query in ["acdc", "ac dc", "AC/DC"] {
            assert_eq!(found(query), ["AC/DC"], "{query}");
        }
        // A guest a title names, beside whose song it is.
        assert_eq!(found("olof"), ["Björk", "Ólöf"]);
        assert_eq!(found("!!!"), ["!!!"]);
    }

    #[test]
    fn a_tile_tells_how_many_songs_and_albums_an_artist_is_on() {
        let tracks = library();
        let mut state = State::default();
        state.list(&tracks, "");
        let ann = &state.tiles()[0];
        assert_eq!(
            (ann.key.as_str(), ann.detail.as_str()),
            ("ann", "4 songs \u{b7} 3 albums")
        );
        // The cover of the album most of her songs are on.
        assert_eq!(ann.cover, Source::of(&tracks[0]));
        assert_eq!(state.tiles()[3].detail, "1 song");
    }

    #[test]
    fn the_open_artist_lists_every_song_they_are_on_and_closes_when_they_are_gone() {
        let mut tracks = library();
        let mut state = State::default();
        assert!(state.open("ann".into()));
        assert!(!state.open("ann".into()));
        assert!(state.needs_summary() && state.summary().is_none());

        assert!(!state.summarize(&tracks));
        let summary = state.summary().expect("Ann is credited");
        assert_eq!(summary.name, "Ann");
        assert_eq!((summary.songs, summary.albums), (4, 3));
        assert_eq!(summary.duration_ms, 240_000);
        assert_eq!(summary.about, "Rock");

        let ids = |state: &State, tracks: &[Track]| -> Vec<i64> {
            state.rows(tracks).iter().map(|&at| tracks[at].id).collect()
        };
        assert_eq!(ids(&state, &tracks), [1, 2, 3, 4]);
        state.preferences.songs = SongOrder::Newest;
        assert_eq!(ids(&state, &tracks), [4, 3, 1, 2]);
        state.preferences.songs = SongOrder::Title;
        assert_eq!(ids(&state, &tracks), [4, 1, 3, 2]);
        tracks[2].play_count = 5;
        state.preferences.songs = SongOrder::Plays;
        assert_eq!(ids(&state, &tracks)[0], 3);

        // Read as tagged, she is on her own songs only.
        state.preferences.credits = Credits::Tagged;
        assert_eq!(ids(&state, &tracks), [3, 1, 2]);

        // Her songs go: she closes.
        tracks.retain(|track| track.artist.as_deref() != Some("Ann"));
        state.tracks_changed();
        assert!(state.needs_summary());
        assert!(state.summarize(&tracks));
        assert_eq!(state.opened(), None);
        assert!(!state.close());
    }

    #[test]
    fn artists_with_values_of_their_own_are_apart_whatever_the_user_chose() {
        let mut listed = song(2, "Two", "Ann feat. Bo", "Blue", 1990);
        let mut update = test_update(2, "Two");
        update.metadata.artist = Some("Ann feat. Bo".to_owned());
        update.metadata.artists = Some("Ann; Bo Senior".to_owned());
        update.metadata.album_artist = Some("Eve".to_owned());
        update.metadata.album_artists = Some("Eve; Fay".to_owned());
        listed.apply(update);
        let tracks = [song(1, "One", "Ann; Cy & Di", "Blue", 1990), listed];

        let mut state = State::default();
        state.preferences.credits = Credits::Tagged;
        assert_eq!(names(&mut state, &tracks, ""), ["Ann", "Bo Senior", "Cy & Di"]);
        assert_eq!(state.songs(&tracks, "ann").len(), 2);
        assert_eq!(state.songs(&tracks, "bo senior"), [1]);
        // The choice is of what one value says.
        state.preferences.credits = Credits::Every;
        assert_eq!(names(&mut state, &tracks, ""), ["Ann", "Bo Senior", "Cy", "Di"]);
        state.preferences.album_artists = true;
        assert_eq!(names(&mut state, &tracks, "fay"), ["Ann", "Bo Senior", "Eve", "Fay"]);
    }

    #[test]
    fn album_artists_count_where_the_user_says_so_and_various_artists_never() {
        let mut tracks = library();
        let mut update = test_update(1, "One");
        update.metadata.album = Some("Blue".to_owned());
        update.metadata.artist = Some("Ann".to_owned());
        update.metadata.album_artist = Some("Zed".to_owned());
        tracks[0].apply(update);
        let mut update = test_update(2, "Two");
        update.metadata.artist = Some("Ann".to_owned());
        update.metadata.album_artist = Some(VARIOUS_ARTISTS.to_owned());
        tracks[1].apply(update);

        let mut state = State::default();
        assert!(!names(&mut state, &tracks, "").contains(&"Zed".to_owned()));
        state.preferences.album_artists = true;
        let listed = names(&mut state, &tracks, "");
        assert!(listed.contains(&"Zed".to_owned()));
        assert!(!listed.contains(&VARIOUS_ARTISTS.to_owned()));
    }

    #[test]
    fn the_choices_round_trip_and_unknown_lines_are_passed_over() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/artists.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        for size in Size::ALL {
            for order in Order::ALL {
                for credits in Credits::ALL {
                    for songs in SongOrder::ALL {
                        for (album_artists, cover) in [(false, true), (true, false)] {
                            let preferences = Preferences {
                                size,
                                order,
                                credits,
                                album_artists,
                                songs,
                                cover,
                            };
                            save_to(&path, preferences).unwrap();
                            assert_eq!(load_from(&path).unwrap(), Some(preferences));
                        }
                    }
                }
            }
        }
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\norder=plays\n")).unwrap(),
            Preferences {
                order: Order::Plays,
                ..Preferences::default()
            }
        );
        assert!(parse(&format!("{HEADER}\ncredits=some\n")).is_err());
        assert!(parse("618player-artists-v9\norder=name\n").is_err());
    }
}
