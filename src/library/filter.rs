use std::cmp::Ordering;

use super::catalog::compare_in_album;
use super::{Search, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortColumn {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    /// The track's number in its album.
    TrackNumber,
    Duration,
    /// When the file was last changed: when it came into the library, for
    /// as long as it was not written to since.
    Added,
    /// How many times the track was listened to.
    Plays,
    /// What the file is coded as ([`Track::format`]).
    Format,
    /// How finely the file holds its sound ([`Track::quality`]).
    Quality,
    /// Whether the track is a favourite.
    Favourite,
    /// How many stars the user gave the track.
    Rating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    pub(crate) fn toggled(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    pub(super) fn apply(self, ordering: Ordering) -> Ordering {
        match self {
            Self::Ascending => ordering,
            Self::Descending => ordering.reverse(),
        }
    }
}

/// Where in `tracks` the present ones that match `query` are, sorted.
pub(crate) fn matching_track_indices(
    tracks: &[Track],
    query: &str,
    sort_column: SortColumn,
    sort_direction: SortDirection,
) -> Vec<usize> {
    let search = Search::of(query);
    let mut indices: Vec<_> = tracks
        .iter()
        .enumerate()
        .filter_map(|(index, track)| matches(track, &search).then_some(index))
        .collect();

    indices.sort_unstable_by(|&left_index, &right_index| {
        let left = &tracks[left_index];
        let right = &tracks[right_index];
        compare_tracks(left, right, sort_column, sort_direction)
            .then_with(|| left.id.cmp(&right.id))
    });
    indices
}

/// Which of `positions` in `tracks` are of present tracks that match
/// `query`, in the order they are given (a playlist's).
pub(crate) fn matching_in_order(
    tracks: &[Track],
    positions: impl IntoIterator<Item = usize>,
    query: &str,
) -> Vec<usize> {
    let search = Search::of(query);
    positions
        .into_iter()
        .filter(|&position| matches(&tracks[position], &search))
        .collect()
}

/// Where in `tracks` the present tracks of the album `identity` names
/// ([`Track::album_identity`]) are, in disc and track order.
pub(crate) fn album_track_indices(tracks: &[Track], identity: &str) -> Vec<usize> {
    if identity.is_empty() {
        return Vec::new();
    }
    let mut indices: Vec<_> = tracks
        .iter()
        .enumerate()
        .filter_map(|(index, track)| {
            (track.present && track.album_identity() == identity).then_some(index)
        })
        .collect();
    indices.sort_by(|&left, &right| compare_in_album(&tracks[left], &tracks[right]));
    indices
}

/// The track is there and `search` finds it.
fn matches(track: &Track, search: &Search) -> bool {
    track.present && search.finds(track)
}

pub(super) fn compare_tracks(
    left: &Track,
    right: &Track,
    column: SortColumn,
    direction: SortDirection,
) -> Ordering {
    match column {
        SortColumn::Title => direction.apply(left.title_key().cmp(right.title_key())),
        SortColumn::Artist => compare_optional_text(
            left.artist.as_ref().map(|_| left.artist_key()),
            right.artist.as_ref().map(|_| right.artist_key()),
            direction,
        ),
        // Albums by title, and each album's tracks together in disc and
        // track order whichever way the albums run.
        SortColumn::Album => compare_optional_text(
            left.album.as_ref().map(|_| left.album_key()),
            right.album.as_ref().map(|_| right.album_key()),
            direction,
        )
        .then_with(|| direction.apply(left.album_identity().cmp(right.album_identity())))
        .then_with(|| compare_in_album(left, right)),
        SortColumn::AlbumArtist => compare_optional_text(
            left.album_artist.as_deref().map(Folded),
            right.album_artist.as_deref().map(Folded),
            direction,
        ),
        SortColumn::Genre => compare_optional_text(
            left.genre.as_deref().map(Folded),
            right.genre.as_deref().map(Folded),
            direction,
        ),
        SortColumn::Year => compare_optional(left.year, right.year, direction),
        SortColumn::TrackNumber => {
            compare_optional(left.track_number, right.track_number, direction)
        }
        SortColumn::Duration => compare_optional(left.duration_ms, right.duration_ms, direction),
        SortColumn::Added => direction.apply(left.modified_ns.cmp(&right.modified_ns)),
        // As often heard, by title.
        SortColumn::Plays => direction
            .apply(left.play_count.cmp(&right.play_count))
            .then_with(|| left.title_key().cmp(right.title_key())),
        SortColumn::Format => {
            let (left, right) = (left.format(), right.format());
            compare_optional_text(
                left.as_deref().map(Folded),
                right.as_deref().map(Folded),
                direction,
            )
        }
        // Lossy under lossless, each by its own figure; then by bitrate.
        SortColumn::Quality => compare_optional(left.quality(), right.quality(), direction)
            .then_with(|| direction.apply(left.bitrate_kbps.cmp(&right.bitrate_kbps))),
        // The favourites first either way, by title.
        SortColumn::Favourite => {
            let (left_is, right_is) = (left.opinion.favourite.value, right.opinion.favourite.value);
            right_is
                .cmp(&left_is)
                .then_with(|| direction.apply(left.title_key().cmp(right.title_key())))
        }
        // Of as many stars, by title; the unrated last either way.
        SortColumn::Rating => compare_optional(
            left.opinion.rating.value,
            right.opinion.rating.value,
            direction,
        )
        .then_with(|| left.title_key().cmp(right.title_key())),
    }
}

fn compare_optional<T: Ord>(
    left: Option<T>,
    right: Option<T>,
    direction: SortDirection,
) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => direction.apply(left.cmp(&right)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_optional_text<T: Ord>(
    left: Option<T>,
    right: Option<T>,
    direction: SortDirection,
) -> Ordering {
    compare_optional(left, right, direction)
}

/// Text in the order of its letters whatever their case, for the tags a
/// track keeps no lowercased copy of.
struct Folded<'a>(&'a str);

impl Ord for Folded<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        fn folded(text: &str) -> impl Iterator<Item = char> + '_ {
            text.chars().flat_map(char::to_lowercase)
        }
        folded(self.0).cmp(folded(other.0))
    }
}

impl PartialOrd for Folded<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Folded<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Folded<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::track::tests::track_at;
    use crate::library::track::Metadata;

    fn track(id: i64, title: &str, artist: Option<&str>, year: Option<u32>) -> Track {
        track_at(
            id,
            &format!("{title}.mp3"),
            Metadata {
                title: title.into(),
                artist: artist.map(str::to_owned),
                year,
                ..Metadata::default()
            },
        )
    }

    fn album_track(id: i64, album: &str, artist: &str, disc: u32, number: u32) -> Track {
        track_at(
            id,
            &format!("{artist}/{album}/{disc}-{number}.flac"),
            Metadata {
                title: format!("Track {id}"),
                album: Some(album.into()),
                album_artist: Some(artist.into()),
                disc_number: Some(disc),
                track_number: Some(number),
                ..Metadata::default()
            },
        )
    }

    fn ids(tracks: &[Track], indices: Vec<usize>) -> Vec<i64> {
        indices.into_iter().map(|index| tracks[index].id).collect()
    }

    #[test]
    fn genres_and_album_artists_sort_whatever_their_case_and_track_numbers_as_numbers() {
        let tagged = |id, genre: Option<&str>, number| {
            track_at(
                id,
                &format!("{id}.mp3"),
                Metadata {
                    title: format!("Track {id}"),
                    genre: genre.map(str::to_owned),
                    album_artist: genre.map(str::to_owned),
                    track_number: number,
                    ..Metadata::default()
                },
            )
        };
        let tracks = [
            tagged(1, Some("rock"), Some(10)),
            tagged(2, Some("Jazz"), Some(2)),
            tagged(3, None, None),
            tagged(4, Some("ambient"), Some(1)),
        ];
        let sorted = |column, direction| {
            ids(
                &tracks,
                matching_track_indices(&tracks, "", column, direction),
            )
        };

        for column in [SortColumn::Genre, SortColumn::AlbumArtist] {
            assert_eq!(sorted(column, SortDirection::Ascending), vec![4, 2, 1, 3]);
            assert_eq!(sorted(column, SortDirection::Descending), vec![1, 2, 4, 3]);
        }
        assert_eq!(
            sorted(SortColumn::TrackNumber, SortDirection::Ascending),
            vec![4, 2, 1, 3]
        );
    }

    #[test]
    fn filtering_searches_metadata_case_insensitively() {
        let tracks = [
            track(1, "First", Some("Artist"), Some(2020)),
            track(2, "Second", Some("Other"), Some(2010)),
        ];

        assert_eq!(
            matching_track_indices(
                &tracks,
                "ARTIST",
                SortColumn::Title,
                SortDirection::Ascending
            ),
            vec![0]
        );
    }

    #[test]
    fn missing_values_sort_last_in_both_directions() {
        let tracks = [
            track(1, "Unknown", None, None),
            track(2, "New", Some("Beta"), Some(2020)),
            track(3, "Old", Some("Alpha"), Some(1990)),
        ];

        assert_eq!(
            matching_track_indices(&tracks, "", SortColumn::Year, SortDirection::Ascending),
            vec![2, 1, 0]
        );
        assert_eq!(
            matching_track_indices(&tracks, "", SortColumn::Year, SortDirection::Descending),
            vec![1, 2, 0]
        );
    }

    #[test]
    fn unrated_songs_sort_last_and_favourites_first_in_both_directions() {
        use crate::library::Rating;

        let said = |id, title, stars, favourite| {
            let mut track = track(id, title, None, None);
            track.opinion.rating.value = Rating::of(stars);
            track.opinion.favourite.value = favourite;
            track
        };
        let tracks = [
            said(1, "Delta", 0, true),
            said(2, "Charlie", 5, false),
            said(3, "Bravo", 1, true),
            said(4, "Alpha", 0, false),
            said(5, "Echo", 1, false),
        ];
        let sorted = |column, direction| {
            ids(
                &tracks,
                matching_track_indices(&tracks, "", column, direction),
            )
        };

        let (up, down) = (SortDirection::Ascending, SortDirection::Descending);
        assert_eq!(sorted(SortColumn::Rating, up), [3, 5, 2, 4, 1]);
        assert_eq!(sorted(SortColumn::Rating, down), [2, 3, 5, 4, 1]);
        assert_eq!(sorted(SortColumn::Favourite, up), [3, 1, 4, 2, 5]);
        assert_eq!(sorted(SortColumn::Favourite, down), [1, 3, 5, 2, 4]);
    }

    #[test]
    fn search_reaches_album_artist_genre_and_composer_and_skips_absent_tracks() {
        let tagged = |id: i64, title: &str, change: fn(&mut Metadata)| {
            let mut metadata = Metadata {
                title: title.into(),
                ..Metadata::default()
            };
            change(&mut metadata);
            track_at(id, &format!("{title}.mp3"), metadata)
        };
        let mut tracks = [
            tagged(1, "One", |tags| {
                tags.album_artist = Some("The Ensemble".into())
            }),
            tagged(2, "Two", |tags| tags.genre = Some("Baroque".into())),
            tagged(3, "Three", |tags| tags.composer = Some("Telemann".into())),
            tagged(4, "Four", |tags| tags.composer = Some("Telemann".into())),
        ];
        tracks[3].present = false;
        let found = |query: &str| {
            ids(
                &tracks,
                matching_track_indices(&tracks, query, SortColumn::Title, SortDirection::Ascending),
            )
        };

        assert_eq!(found("ensemble"), [1]);
        assert_eq!(found("BAROQUE"), [2]);
        assert_eq!(found("telemann"), [3]);
        assert_eq!(found(""), [1, 3, 2]);
    }

    #[test]
    fn a_search_without_accents_or_punctuation_finds_songs_and_leaves_their_order() {
        let tracks = [
            track(1, "Svefn-g-englar", Some("Sigur Rós"), None),
            track(2, "Ágætis byrjun", Some("Sigur Rós"), None),
            track(3, "T.N.T.", Some("AC/DC"), None),
            track(4, "Zebra", Some("Other"), None),
        ];
        let found = |query: &str| {
            ids(
                &tracks,
                matching_track_indices(&tracks, query, SortColumn::Title, SortDirection::Ascending),
            )
        };
        // "Á" still sorts after "z".
        assert_eq!(found("sigur ros"), [1, 2]);
        assert_eq!(found(""), [1, 3, 4, 2]);
        assert_eq!(found("svefn g englar"), [1]);
        assert_eq!(found("agaetis"), [2]);
        assert_eq!(found("acdc"), [3]);
        assert_eq!(found("ac dc"), [3]);
        assert_eq!(found("tnt"), [3]);
        assert_eq!(matching_in_order(&tracks, [3, 2, 1, 0], "sigur ros"), [1, 0]);
    }

    #[test]
    fn sorting_by_album_keeps_each_album_together_in_disc_and_track_order() {
        let tracks = [
            album_track(1, "Hits", "Queen", 1, 2),
            album_track(2, "Hits", "ABBA", 1, 2),
            album_track(3, "Hits", "Queen", 1, 1),
            album_track(4, "Hits", "ABBA", 1, 1),
            album_track(5, "Box", "Band", 2, 1),
            album_track(6, "Box", "Band", 1, 10),
            album_track(7, "Box", "Band", 1, 9),
            track(8, "Loose", None, None),
        ];
        let sorted = |direction| {
            ids(
                &tracks,
                matching_track_indices(&tracks, "", SortColumn::Album, direction),
            )
        };

        // Two albums of one title do not mix; the albumless come last.
        assert_eq!(sorted(SortDirection::Ascending), [7, 6, 5, 4, 2, 3, 1, 8]);
        // Descending turns the albums around, not the tracks within one.
        assert_eq!(sorted(SortDirection::Descending), [3, 1, 4, 2, 7, 6, 5, 8]);
    }

    #[test]
    fn a_playlist_keeps_its_order_through_a_search_and_skips_absent_tracks() {
        let mut tracks = [
            track(1, "Alpha", Some("Band"), None),
            track(2, "Beta", Some("Other"), None),
            track(3, "Gamma", Some("Band"), None),
        ];
        tracks[1].present = false;
        assert_eq!(matching_in_order(&tracks, [2, 1, 0], ""), [2, 0]);
        assert_eq!(matching_in_order(&tracks, [2, 1, 0], " BAND "), [2, 0]);
        assert_eq!(matching_in_order(&tracks, [0, 2], "gamma"), [2]);
    }
}
