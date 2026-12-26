//! How the lists of tracks are drawn: the user's choices, kept beside the
//! workspace as a few lines of text, a choice a line. A line this version
//! does not know is passed over, and one that is missing is the default.

use std::fs;
use std::path::{Path, PathBuf};

use super::listing::Listing;

type StoreResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HEADER: &str = "618player-lists-v1";

/// How much a row of a list shows of its track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Density {
    /// A line of text, as short as it reads.
    Compact,
    /// Taller, with the track's cover in front.
    #[default]
    Detailed,
}

impl Density {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Detailed => "Detailed",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Detailed => "detailed",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        [Self::Compact, Self::Detailed]
            .into_iter()
            .find(|density| density.slug() == slug)
    }
}

/// What a list can tell of a track: a column each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    /// The track's number in its album.
    Track,
    /// How long the track is.
    Time,
    /// What the file is coded as: "FLAC", "MP3".
    Format,
    /// How finely the file holds its sound: its bit depth, or the bitrate
    /// of a stream that has none.
    Quality,
    /// When the file was last changed ([`crate::library::SortColumn::Added`]).
    Added,
    /// How many times the track was listened to.
    Plays,
    /// Whether the track is a favourite.
    Favourite,
    /// How many stars the user gave the track.
    Rating,
}

impl Column {
    /// Every column, in the order Settings offers the ones a list does
    /// not show.
    pub(super) const ALL: [Self; 14] = [
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::AlbumArtist,
        Self::Genre,
        Self::Year,
        Self::Track,
        Self::Time,
        Self::Format,
        Self::Quality,
        Self::Added,
        Self::Plays,
        Self::Favourite,
        Self::Rating,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::AlbumArtist => "Album artist",
            Self::Genre => "Genre",
            Self::Year => "Year",
            Self::Track => "Track number",
            Self::Time => "Time",
            Self::Format => "Format",
            Self::Quality => "Quality",
            Self::Added => "Date added",
            Self::Plays => "Plays",
            Self::Favourite => "Favourite",
            Self::Rating => "Rating",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::AlbumArtist => "album-artist",
            Self::Genre => "genre",
            Self::Year => "year",
            Self::Track => "track",
            Self::Time => "time",
            Self::Format => "format",
            Self::Quality => "quality",
            Self::Added => "added",
            Self::Plays => "plays",
            Self::Favourite => "favourite",
            Self::Rating => "rating",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.slug() == slug)
    }
}

/// A list of tracks whose columns the user chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum List {
    #[default]
    Library,
    RecentlyAdded,
    MostPlayed,
    /// The tracks of the playlist the Playlists tab shows.
    Playlists,
    Queue,
    /// The tracks of the album open over the window.
    Albums,
    /// The songs of the artist open over the window.
    Artists,
    /// The songs of the genre open over the window.
    Genres,
    /// The library in the mini player (a computer's).
    MiniPlayer,
}

impl List {
    /// Every list, in the order Settings > Lists offers them, which leaves
    /// out the mini player's.
    pub(super) const ALL: [Self; 9] = [
        Self::Library,
        Self::RecentlyAdded,
        Self::MostPlayed,
        Self::Playlists,
        Self::Queue,
        Self::Albums,
        Self::Artists,
        Self::Genres,
        Self::MiniPlayer,
    ];
    const COUNT: usize = Self::ALL.len();

    /// Its place in [`Self::ALL`], and in what is kept per list.
    const fn index(self) -> usize {
        self as usize
    }

    /// The list that shows `listing`.
    pub(super) const fn of(listing: Listing) -> Self {
        match listing {
            Listing::Library => Self::Library,
            Listing::RecentlyAdded => Self::RecentlyAdded,
            Listing::MostPlayed => Self::MostPlayed,
            Listing::Playlist => Self::Playlists,
            Listing::Album => Self::Albums,
            Listing::Artist => Self::Artists,
            Listing::Genre => Self::Genres,
            // A mix is a playlist nobody wrote.
            Listing::Mix => Self::Playlists,
            // Picked from as the library is listed.
            Listing::Request => Self::Library,
            // The library, a folder at a time.
            Listing::Folder => Self::Library,
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::RecentlyAdded => "Recent",
            Self::MostPlayed => "Most Played",
            Self::Playlists => "Playlists",
            Self::Queue => "Queue",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
            Self::Genres => "Genres",
            Self::MiniPlayer => "Mini player",
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::RecentlyAdded => "recently-added",
            Self::MostPlayed => "most-played",
            Self::Playlists => "playlists",
            Self::Queue => "queue",
            Self::Albums => "albums",
            Self::Artists => "artists",
            Self::Genres => "genres",
            Self::MiniPlayer => "mini-player",
        }
    }

    fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|list| list.slug() == slug)
    }

    /// The columns it shows until the user chooses others.
    pub(super) const fn defaults(self) -> &'static [Column] {
        use Column::{Added, Album, Artist, Plays, Time, Title, Track, Year};
        match self {
            Self::Library => &[Title, Artist, Album, Added],
            Self::Playlists => &[Title, Artist, Album, Year, Time],
            Self::RecentlyAdded => &[Title, Artist, Album, Added, Time],
            Self::MostPlayed => &[Title, Artist, Album, Plays, Time],
            Self::Queue => &[Title, Artist, Album, Time],
            Self::Albums => &[Track, Title, Artist, Time],
            Self::Artists => &[Title, Album, Artist, Time],
            Self::Genres => &[Title, Artist, Album, Time],
            Self::MiniPlayer => &[Title, Artist],
        }
    }
}

/// What the user chose of the lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Preferences {
    pub(super) density: Density,
    /// The columns each list shows, in the order it shows them: never
    /// none, and none twice.
    columns: [Vec<Column>; List::COUNT],
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            density: Density::default(),
            columns: List::ALL.map(|list| list.defaults().to_vec()),
        }
    }
}

impl Preferences {
    /// The columns `list` shows, in the order it shows them.
    pub(super) fn columns(&self, list: List) -> &[Column] {
        &self.columns[list.index()]
    }

    /// Shows `column` in `list`, after the ones it shows, or hides it
    /// there; the last one shown stays. True when that changed anything.
    pub(super) fn toggle(&mut self, list: List, column: Column) -> bool {
        let shown = &mut self.columns[list.index()];
        match shown.iter().position(|&other| other == column) {
            Some(_) if shown.len() == 1 => false,
            Some(at) => {
                shown.remove(at);
                true
            }
            None => {
                shown.push(column);
                true
            }
        }
    }

    /// Moves `column` of `list` a place earlier or later among the ones
    /// it shows. True when that changed anything.
    pub(super) fn shift(&mut self, list: List, column: Column, earlier: bool) -> bool {
        let shown = &mut self.columns[list.index()];
        let Some(at) = shown.iter().position(|&other| other == column) else {
            return false;
        };
        let to = if earlier {
            at.checked_sub(1)
        } else {
            Some(at + 1).filter(|&to| to < shown.len())
        };
        let Some(to) = to else {
            return false;
        };
        shown.swap(at, to);
        true
    }

    /// Gives `list` the columns it had at first. True when that changed
    /// anything.
    pub(super) fn reset(&mut self, list: List) -> bool {
        if self.columns(list) == list.defaults() {
            return false;
        }
        self.columns[list.index()] = list.defaults().to_vec();
        true
    }
}

/// What the user chose last, or the defaults.
pub(super) fn saved() -> Preferences {
    match load_from(&choice_path()) {
        Ok(preferences) => preferences.unwrap_or_default(),
        Err(error) => {
            eprintln!("List preferences restore failed: {error}");
            Preferences::default()
        }
    }
}

/// Keeps `preferences` for the next launch.
pub(super) fn save(preferences: &Preferences) {
    if let Err(error) = save_to(&choice_path(), preferences) {
        eprintln!("List preferences save failed: {error}");
    }
}

fn choice_path() -> PathBuf {
    crate::platform::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("618player/lists-v1.txt")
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
        return Err("unknown lists header".into());
    }
    let mut preferences = Preferences::default();
    for line in lines {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key == "density" {
            preferences.density = Density::from_slug(value).ok_or("unknown density")?;
        } else if let Some(list) = key.strip_prefix("columns.").and_then(List::from_slug) {
            // A column this version does not know is passed over, as a
            // line is; a list left with none keeps its own.
            let mut shown = Vec::new();
            for column in value.split(',').filter_map(Column::from_slug) {
                if !shown.contains(&column) {
                    shown.push(column);
                }
            }
            if !shown.is_empty() {
                preferences.columns[list.index()] = shown;
            }
        }
    }
    Ok(preferences)
}

fn format(preferences: &Preferences) -> String {
    let mut text = format!("{HEADER}\ndensity={}\n", preferences.density.slug());
    for list in List::ALL {
        let shown: Vec<_> = preferences
            .columns(list)
            .iter()
            .map(|column| column.slug())
            .collect();
        text.push_str(&format!("columns.{}={}\n", list.slug(), shown.join(",")));
    }
    text
}

fn save_to(path: &Path, preferences: &Preferences) -> StoreResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format(preferences))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_choices_round_trip_and_a_new_file_is_the_defaults() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("nested/lists.txt");
        assert_eq!(load_from(&path).unwrap(), None);
        assert_eq!(Preferences::default().density, Density::Detailed);

        for density in [Density::Compact, Density::Detailed] {
            let mut preferences = Preferences {
                density,
                ..Preferences::default()
            };
            assert!(preferences.toggle(List::Queue, Column::Genre));
            assert!(preferences.shift(List::Library, Column::Added, true));
            save_to(&path, &preferences).unwrap();
            assert_eq!(load_from(&path).unwrap(), Some(preferences));
        }
    }

    #[test]
    fn unknown_lines_are_passed_over_and_unknown_choices_are_not() {
        assert_eq!(
            parse(&format!("{HEADER}\n")).unwrap(),
            Preferences::default()
        );
        // The first version's file: the density alone.
        assert_eq!(
            parse(&format!("{HEADER}\nlater=thing\ndensity=compact\n")).unwrap(),
            Preferences {
                density: Density::Compact,
                ..Preferences::default()
            }
        );
        assert!(parse(&format!("{HEADER}\ndensity=roomy\n")).is_err());
        assert!(parse("618player-lists-v9\ndensity=compact\n").is_err());
    }

    #[test]
    fn a_saved_list_keeps_the_columns_this_version_knows_once_each() {
        let read = |line: &str| parse(&format!("{HEADER}\n{line}\n")).unwrap();
        assert_eq!(
            read("columns.queue=plays,later,title,plays").columns(List::Queue),
            [Column::Plays, Column::Title]
        );
        assert_eq!(
            read("columns.queue=later,").columns(List::Queue),
            List::Queue.defaults()
        );
        assert_eq!(read("columns.later=title"), Preferences::default());
    }

    #[test]
    fn every_list_is_in_all_at_its_index_and_shows_columns_at_first() {
        for (index, list) in List::ALL.into_iter().enumerate() {
            assert_eq!(list.index(), index);
            assert_eq!(List::from_slug(list.slug()), Some(list));
            assert!(!list.defaults().is_empty());
        }
        for column in Column::ALL {
            assert_eq!(Column::from_slug(column.slug()), Some(column));
        }
    }

    #[test]
    fn favourites_and_ratings_are_in_no_list_until_they_are_chosen() {
        let mut preferences = Preferences::default();
        for list in List::ALL {
            for column in [Column::Favourite, Column::Rating] {
                assert!(!list.defaults().contains(&column));
                assert!(preferences.toggle(list, column));
            }
        }
        assert_eq!(parse(&format(&preferences)).unwrap(), preferences);
    }

    #[test]
    fn columns_are_shown_hidden_moved_and_put_back() {
        use Column::{Album, Artist, Genre, Time, Title, Year};
        let mut preferences = Preferences::default();
        // A list that shows these five at first.
        let library = List::Playlists;

        // A column that is shown goes last; one that is hidden leaves.
        assert!(preferences.toggle(library, Genre));
        assert!(preferences.toggle(library, Year));
        assert_eq!(
            preferences.columns(library),
            [Title, Artist, Album, Time, Genre]
        );
        // The other lists keep theirs.
        assert_eq!(preferences.columns(List::Library), List::Library.defaults());

        assert!(preferences.shift(library, Genre, true));
        assert!(preferences.shift(library, Title, false));
        assert_eq!(
            preferences.columns(library),
            [Artist, Title, Album, Genre, Time]
        );
        // Neither end is passed, and a hidden column has no place.
        assert!(!preferences.shift(library, Artist, true));
        assert!(!preferences.shift(library, Time, false));
        assert!(!preferences.shift(library, Year, true));

        assert!(preferences.reset(library));
        assert!(!preferences.reset(library));
        assert_eq!(preferences.columns(library), library.defaults());

        // The last column shown stays.
        let queue = List::Queue;
        for column in [Artist, Album, Time] {
            assert!(preferences.toggle(queue, column));
        }
        assert!(!preferences.toggle(queue, Title));
        assert_eq!(preferences.columns(queue), [Title]);
    }
}
