//! The Albums tab: the library's albums as a grid of covers, and the one
//! of them that is open over the window. How they are shown is the user's
//! choice, kept beside the workspace as a few lines of text, a choice a
//! line. A line this version does not know is passed over, and one that is
//! missing is the default.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use nsh_core::prelude::SharedString;

use super::thumbnails::Source;
use crate::library::{Album, Catalog, Search, Track, VARIOUS_ARTISTS, values};

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-albums-v1";
/// The artists a tile names at most: more than it has the room to show.
const MAX_ARTISTS: usize = 8;

/// How large the covers of the grid are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Size {
    Small,
    Medium,
    #[default]
    Large,
}

impl Size {
    pub(super) const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    pub(super) const fn slug(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub(super) fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.slug() == slug)
    }
}

/// The order the grid's albums are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Order {
    /// By who they are filed under, each artist's oldest first.
    Artist,
    /// By title.
    Title,
    /// The newest music first; an album that tells no year last.
    Year,
    /// The last to come into the library first.
    #[default]
    Added,
}

impl Order {
    pub(super) const ALL: [Self; 4] = [Self::Artist, Self::Title, Self::Year, Self::Added];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Artist => "Artist",
            Self::Title => "Title",
            Self::Year => "Newest",
            Self::Added => "Recently added",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Title => "title",
            Self::Year => "year",
            Self::Added => "added",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|order| order.slug() == slug)
    }
}

/// What the user chose of the Albums tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Preferences {
    pub(super) size: Size,
    pub(super) order: Order,
    /// The open album shows its cover beside what it tells of itself.
    pub(super) cover: bool,
}

/// An album of the grid: what its tile shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tile {
    /// What names the album ([`Track::album_identity`]).
    pub(super) identity: SharedString,
    pub(super) title: SharedString,
    /// Who is on it: who it is filed under, then its tracks' artists.
    pub(super) artists: SharedString,
    pub(super) cover: Source,
}

/// What the open album's header tells of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) title: SharedString,
    /// Who it is filed under.
    pub(super) artist: SharedString,
    pub(super) year: Option<u32>,
    pub(super) tracks: usize,
    pub(super) duration_ms: u64,
    /// What its files are, where they agree: "FLAC · 24-bit"; "Mixed"
    /// where they do not, and nothing while none of them says.
    pub(super) format: SharedString,
    pub(super) cover: Source,
}

#[derive(Clone, Default)]
pub(super) struct State {
    pub(super) preferences: Preferences,
    /// The albums the tab shows: those the search finds, in the order the
    /// user chose. None while they are behind.
    tiles: Vec<Tile>,
    /// The tiles are behind the tracks, the search or the order: they are
    /// made when the tab shows ([`Self::list`]).
    stale: bool,
    /// The album that is open over the window, by its identity.
    opened: Option<SharedString>,
    /// What the open album's header tells, once it is worked out.
    summary: Option<Summary>,
    /// The summary is behind the tracks, or of another album.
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

    /// The tracks differ from what the tiles and the summary were made of.
    pub(super) fn tracks_changed(&mut self) {
        self.mark_stale();
        self.stale_summary = self.opened.is_some();
    }

    /// The album that is open over the window.
    pub(super) fn opened(&self) -> Option<&SharedString> {
        self.opened.as_ref()
    }

    pub(super) fn summary(&self) -> Option<&Summary> {
        self.summary.as_ref()
    }

    /// Whether the open album's summary is to be worked out again.
    pub(super) fn needs_summary(&self) -> bool {
        self.stale_summary
    }

    /// Opens the album `identity` names; false when it already was.
    pub(super) fn open(&mut self, identity: SharedString) -> bool {
        if self.opened.as_ref() == Some(&identity) {
            return false;
        }
        self.opened = Some(identity);
        self.summary = None;
        self.stale_summary = true;
        true
    }

    /// Closes the open album; false when none was.
    pub(super) fn close(&mut self) -> bool {
        self.summary = None;
        self.stale_summary = false;
        self.opened.take().is_some()
    }

    /// Makes the tiles of the albums of `catalog` that `query` finds (an
    /// album any of whose tracks it finds), in the order the user chose.
    /// `track` tells of a track of an album.
    pub(super) fn list<'a>(
        &mut self,
        catalog: &Catalog,
        track: impl Fn(i64) -> Option<&'a Track>,
        query: &str,
    ) {
        struct Found {
            tile: Tile,
            title: String,
            year: Option<u32>,
            added: i64,
        }

        let search = Search::of(query);
        let mut found: Vec<Found> = Vec::new();
        for album in catalog.albums() {
            let tracks = tracks_of(album, &track);
            let Some(first) = tracks.first() else {
                continue;
            };
            if !tracks.iter().any(|track| search.finds(track)) {
                continue;
            }
            found.push(Found {
                tile: Tile {
                    identity: album.identity.clone().into(),
                    title: album.title.clone().into(),
                    artists: artists(album, &tracks).into(),
                    cover: Source::of(first),
                },
                title: album.title.to_lowercase(),
                year: album.year,
                added: tracks
                    .iter()
                    .map(|track| track.modified_ns)
                    .max()
                    .unwrap_or(0),
            });
        }
        // The catalog's own order is by artist, and the sorts keep it
        // among the albums they find equal.
        match self.preferences.order {
            Order::Artist => {}
            Order::Title => found.sort_by(|left, right| left.title.cmp(&right.title)),
            Order::Year => found.sort_by_key(|found| Reverse(found.year)),
            Order::Added => found.sort_by_key(|found| Reverse(found.added)),
        }
        self.tiles = found.into_iter().map(|found| found.tile).collect();
        self.stale = false;
    }

    /// Works out what the open album's header tells, from `catalog`; an
    /// album that is no longer in it (its files are gone, or tagged as
    /// another's) closes. True when it closed.
    pub(super) fn summarize<'a>(
        &mut self,
        catalog: &Catalog,
        track: impl Fn(i64) -> Option<&'a Track>,
    ) -> bool {
        self.stale_summary = false;
        let Some(identity) = &self.opened else {
            return false;
        };
        let summary = catalog
            .albums()
            .iter()
            .find(|album| album.identity == identity.as_str())
            .and_then(|album| Summary::of(album, &tracks_of(album, &track)));
        if summary.is_none() {
            return self.close();
        }
        self.summary = summary;
        false
    }
}

impl Summary {
    /// What `album` tells of itself, `tracks` being its tracks; none of an
    /// album without any.
    fn of(album: &Album, tracks: &[&Track]) -> Option<Self> {
        let first = tracks.first()?;
        Some(Self {
            title: album.title.clone().into(),
            artist: album.artist.clone().into(),
            year: album.year,
            tracks: tracks.len(),
            duration_ms: tracks
                .iter()
                .map(|track| track.duration_ms.unwrap_or(0))
                .sum(),
            format: format(tracks).into(),
            cover: Source::of(first),
        })
    }
}

/// The tracks of `album` that `track` knows, in the album's order.
fn tracks_of<'a>(album: &Album, track: &impl Fn(i64) -> Option<&'a Track>) -> Vec<&'a Track> {
    album.tracks.iter().filter_map(|&id| track(id)).collect()
}

/// Who is on `album`: who it is filed under, unless that is no one in
/// particular, then its tracks' artists in the order they come, each
/// once. An album that names nobody is of various artists.
fn artists(album: &Album, tracks: &[&Track]) -> String {
    let mut seen: HashSet<String> = HashSet::new();
    let mut names: Vec<&str> = Vec::new();
    let filed = Some(album.artist.as_str()).filter(|&artist| artist != VARIOUS_ARTISTS);
    let filed = filed.into_iter().flat_map(values::split);
    let credited = tracks.iter().flat_map(|track| track.artists());
    for name in filed.chain(credited) {
        if names.len() < MAX_ARTISTS && seen.insert(name.to_lowercase()) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return VARIOUS_ARTISTS.to_owned();
    }
    names.join(", ")
}

/// What the files of `tracks` are, where they agree: their format, then
/// how finely they are kept ("FLAC \u{b7} 24-bit"). "Mixed" for files of
/// more than one format; nothing while none of them says.
fn format(tracks: &[&Track]) -> String {
    let agreed = |values: Vec<String>| {
        let first = values.first()?.clone();
        Some(values.iter().all(|value| *value == first).then_some(first))
    };
    let formats = tracks
        .iter()
        .filter_map(|track| track.format().map(|format| format.into_owned()))
        .collect();
    let qualities: Vec<_> = tracks
        .iter()
        .map(|track| track.quality().map(|quality| quality.to_string()))
        .collect();
    let quality = qualities.first().cloned().flatten().filter(|first| {
        qualities
            .iter()
            .all(|quality| quality.as_ref() == Some(first))
    });
    match agreed(formats) {
        None => String::new(),
        Some(None) => "Mixed".to_owned(),
        Some(Some(format)) => match quality {
            Some(quality) => format!("{format} \u{b7} {quality}"),
            None => format,
        },
    }
}

/// What the user chose last, or the defaults.
pub(super) fn saved() -> Preferences {
    match load_from(&choice_path()) {
        Ok(preferences) => preferences.unwrap_or_default(),
        Err(error) => {
            eprintln!("Album preferences restore failed: {error}");
            Preferences::default()
        }
    }
}

/// Keeps `preferences` for the next launch.
pub(super) fn save(preferences: Preferences) {
    if let Err(error) = save_to(&choice_path(), preferences) {
        eprintln!("Album preferences save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/albums-v1.txt")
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
        return Err("unknown albums header".into());
    }
    let mut preferences = Preferences::default();
    for line in lines {
        match line.split_once('=') {
            Some(("size", value)) => {
                preferences.size = Size::from_slug(value).ok_or("unknown album size")?;
            }
            Some(("order", value)) => {
                preferences.order = Order::from_slug(value).ok_or("unknown album order")?;
            }
            Some(("cover", value)) => {
                preferences.cover = match value {
                    "shown" => true,
                    "hidden" => false,
                    _ => return Err("unknown album cover choice".into()),
                };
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
    let cover = if preferences.cover { "shown" } else { "hidden" };
    fs::write(
        path,
        format!(
            "{HEADER}\nsize={}\norder={}\ncover={cover}\n",
            preferences.size.slug(),
            preferences.order.slug(),
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use tempfile::tempdir;

    use super::*;
    use crate::library::{test_track, test_update};

    /// A track of `album` by `artist`, added at `added`.
    fn track(id: i64, album: &str, artist: &str, year: u32, added: i64) -> Track {
        let path = PathBuf::from(format!("/music/{album}/{id}.flac"));
        let mut track = test_track(id, path, Some(album));
        track.modified_ns = added;
        let mut update = test_update(id, &format!("Track {id}"));
        update.metadata.album = Some(album.to_owned());
        update.metadata.artist = Some(artist.to_owned());
        update.metadata.year = Some(year);
        update.metadata.track_number = Some(id as u32);
        update.metadata.duration_ms = Some(60_000);
        update.metadata.codec = Some("FLAC".to_owned());
        update.metadata.bit_depth = Some(16);
        track.apply(update);
        track
    }

    /// Three albums: "Blue" by Ann (1990, added last), "Amber" by Bo
    /// (2020, added first) and "Cyan", which Cy and Di share (2005, added
    /// between).
    fn library() -> Vec<Track> {
        vec![
            track(1, "Blue", "Ann", 1990, 30),
            track(2, "Blue", "Ann", 1990, 30),
            track(3, "Amber", "Bo", 2020, 10),
            track(4, "Cyan", "Cy", 2005, 20),
            track(5, "Cyan", "Di", 2005, 20),
        ]
    }

    fn listed(state: &mut State, tracks: &[Track], query: &str) -> Vec<String> {
        let by_id: HashMap<i64, &Track> = tracks.iter().map(|track| (track.id, track)).collect();
        state.list(&Catalog::of(tracks), |id| by_id.get(&id).copied(), query);
        state
            .tiles()
            .iter()
            .map(|tile| tile.title.to_string())
            .collect()
    }

    #[test]
    fn the_albums_are_listed_in_the_order_chosen_and_searched_by_their_tracks() {
        let tracks = library();
        let mut state = State::default();
        state.mark_stale();
        assert!(state.is_stale());

        // Filed under Ann, Bo, and for the shared one various artists.
        state.preferences.order = Order::Artist;
        assert_eq!(listed(&mut state, &tracks, ""), ["Blue", "Amber", "Cyan"]);
        assert!(!state.is_stale());
        state.preferences.order = Order::Title;
        assert_eq!(listed(&mut state, &tracks, ""), ["Amber", "Blue", "Cyan"]);
        state.preferences.order = Order::Year;
        assert_eq!(listed(&mut state, &tracks, ""), ["Amber", "Cyan", "Blue"]);
        state.preferences.order = Order::Added;
        assert_eq!(listed(&mut state, &tracks, ""), ["Blue", "Cyan", "Amber"]);

        // An album any of whose tracks the search finds.
        assert_eq!(listed(&mut state, &tracks, " di "), ["Cyan"]);
        assert!(listed(&mut state, &tracks, "nobody").is_empty());
    }

    #[test]
    fn an_album_is_found_without_its_accents_and_punctuation_and_one_of_only_those_too() {
        let tracks = [
            track(1, "Ágætis byrjun", "Sigur Rós", 1999, 5),
            track(2, "Svefn-g-englar", "Sigur Rós", 1999, 4),
            track(3, "Powerage", "AC/DC", 1978, 3),
            track(4, "!!!", "Chk Chk Chk", 2001, 2),
            track(5, "!!!", "Chk Chk Chk", 2001, 2),
            track(6, "???", "Nobody", 2001, 1),
        ];
        let mut state = State::default();
        let mut found = |query: &str| listed(&mut state, &tracks, query);
        assert_eq!(found("sigur ros"), ["Ágætis byrjun", "Svefn-g-englar"]);
        assert_eq!(found("Sigur Rós"), ["Ágætis byrjun", "Svefn-g-englar"]);
        assert_eq!(found("agaetis"), ["Ágætis byrjun"]);
        assert_eq!(found("svefn g englar"), ["Svefn-g-englar"]);
        assert_eq!(found("acdc"), ["Powerage"]);
        assert_eq!(found("ac dc"), ["Powerage"]);
        // One album of two songs, and not the other of only punctuation.
        assert_eq!(found("!!!"), ["!!!"]);
        assert_eq!(found("").len(), 5);
    }

    #[test]
    fn a_tile_names_who_is_on_its_album_each_once() {
        let tracks = library();
        let mut state = State::default();
        listed(&mut state, &tracks, "");
        let artists = |title: &str| {
            state
                .tiles()
                .iter()
                .find(|tile| tile.title == title)
                .map(|tile| tile.artists.to_string())
        };
        assert_eq!(artists("Blue").as_deref(), Some("Ann"));
        assert_eq!(artists("Cyan").as_deref(), Some("Cy, Di"));
    }

    #[test]
    fn a_tile_names_each_artist_of_a_song_of_several() {
        let tracks = [
            track(1, "Blue", "Ann; Bo", 1990, 1),
            track(2, "Blue", "Ann; Cy", 1990, 1),
        ];
        let mut state = State::default();
        listed(&mut state, &tracks, "");
        assert_eq!(state.tiles()[0].artists, "Ann, Bo, Cy");
    }

    #[test]
    fn the_open_album_tells_of_itself_and_closes_when_it_is_gone() {
        let mut tracks = library();
        let by_id = |tracks: &[Track]| -> HashMap<i64, Track> {
            tracks
                .iter()
                .map(|track| (track.id, track.clone()))
                .collect()
        };
        let identity = SharedString::from(tracks[0].album_identity().to_owned());
        let mut state = State::default();
        assert!(state.open(identity.clone()));
        assert!(!state.open(identity.clone()));
        assert!(state.needs_summary() && state.summary().is_none());

        let known = by_id(&tracks);
        assert!(!state.summarize(&Catalog::of(&tracks), |id| known.get(&id)));
        let summary = state.summary().expect("the album is in the catalog");
        assert_eq!(summary.title, "Blue");
        assert_eq!(summary.artist, "Ann");
        assert_eq!((summary.tracks, summary.duration_ms), (2, 120_000));
        assert_eq!(summary.year, Some(1990));
        assert_eq!(summary.format, "FLAC \u{b7} 16-bit");

        // Its files go: it closes.
        tracks.retain(|track| track.album.as_deref() != Some("Blue"));
        state.tracks_changed();
        assert!(state.needs_summary());
        let known = by_id(&tracks);
        assert!(state.summarize(&Catalog::of(&tracks), |id| known.get(&id)));
        assert_eq!(state.opened(), None);
        assert!(!state.close());
    }

    #[test]
    fn the_format_is_what_the_files_agree_on() {
        let mut tracks = library();
        let of = |tracks: &[Track]| format(&tracks.iter().collect::<Vec<_>>());
        assert_eq!(of(&tracks[..2]), "FLAC \u{b7} 16-bit");
        tracks[1].bit_depth = Some(24);
        assert_eq!(of(&tracks[..2]), "FLAC");
        tracks[1].codec = Some("MP3".to_owned());
        assert_eq!(of(&tracks[..2]), "Mixed");
        assert_eq!(of(&[]), "");
    }

    #[test]
    fn the_choices_round_trip_and_unknown_lines_are_passed_over() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/albums.txt");
        assert_eq!(load_from(&path).unwrap(), None);

        for size in Size::ALL {
            for order in Order::ALL {
                for cover in [false, true] {
                    let preferences = Preferences { size, order, cover };
                    save_to(&path, preferences).unwrap();
                    assert_eq!(load_from(&path).unwrap(), Some(preferences));
                }
            }
        }
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\nsize=large\n")).unwrap(),
            Preferences {
                size: Size::Large,
                ..Preferences::default()
            }
        );
        assert!(parse(&format!("{HEADER}\nsize=huge\n")).is_err());
        assert!(parse("618player-albums-v9\nsize=large\n").is_err());
    }
}
