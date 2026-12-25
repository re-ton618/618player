//! The lists of tracks the workspace shows. Each is the present tracks,
//! searched, in an order of its own, and sorted only while something reads
//! it. A new one is a variant here, its order in
//! [`Model::sort_of`](super::Model), the tab that shows it here and in
//! [`Model::lists`](super::Model), what makes it another list in
//! [`super::selection`], and its columns in the view.

use super::tabs::Kind;

use super::Model;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listing {
    /// The whole library, sorted as the user chose.
    Library,
    /// The last added first.
    RecentlyAdded,
    /// The tracks listened to, the most often first.
    MostPlayed,
    /// The playlist the Playlists tab shows, in its own order.
    Playlist,
    /// The album open over the window, in disc and track order.
    Album,
    /// Every song of the artist open over the window, in the order the
    /// user chose for them.
    Artist,
    /// What a room's guest picks a track from to ask its host to queue it,
    /// open over the window: the library as it is sorted, under a search
    /// of its own. A press on a row of it picks, and plays nothing.
    Request,
    /// The mix open over the window, in the order it was made in.
    Mix,
    /// The songs in the folder the Folders tab shows, by file name. Its
    /// list has the folders in it over them ([`super::folders`]).
    Folder,
    /// Every song of the genre open over the window, in the order the
    /// user chose for an artist's.
    Genre,
}

impl Listing {
    pub(super) const ALL: [Self; 10] = [
        Self::Library,
        Self::RecentlyAdded,
        Self::MostPlayed,
        Self::Playlist,
        Self::Album,
        Self::Artist,
        Self::Request,
        Self::Mix,
        Self::Folder,
        Self::Genre,
    ];
    pub(super) const COUNT: usize = Self::ALL.len();

    /// Its place in [`Self::ALL`], and in what is kept per listing.
    pub(super) const fn index(self) -> usize {
        self as usize
    }

    /// The tab that shows it; none for one that is open over the window.
    pub(super) const fn tab(self) -> Option<Kind> {
        match self {
            Self::Library => Some(Kind::Library),
            Self::RecentlyAdded => Some(Kind::RecentlyAdded),
            Self::MostPlayed => Some(Kind::MostPlayed),
            Self::Playlist => Some(Kind::Playlists),
            Self::Folder => Some(Kind::Folders),
            Self::Album | Self::Artist | Self::Request | Self::Mix | Self::Genre => None,
        }
    }

    /// Whether a press on a column title sorts it.
    pub(super) const fn sortable(self) -> bool {
        matches!(self, Self::Library)
    }
}

/// What the list of `listing` says while it has no song to show: that the
/// search finds none, or what is to be here. None of those that open over
/// something or have words of their own (a playlist's, a folder's).
pub(super) fn notice(model: &Model, listing: Listing) -> Option<&'static str> {
    if !model.rows(listing).is_empty() {
        return None;
    }
    let searched = !model.search_query.trim().is_empty();
    match listing {
        Listing::Library | Listing::RecentlyAdded | Listing::MostPlayed | Listing::Playlist
            if searched =>
        {
            Some("No songs match the search.")
        }
        Listing::MostPlayed => Some(
            "Nothing here yet. The songs you listen to show here, those you play most first.",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{notice, Listing};
    use crate::app::{tabs, update, Message, Model};
    use crate::library::{test_track, LibraryEvent};

    #[test]
    fn a_list_with_no_songs_says_why_and_one_with_any_says_nothing() {
        let mut app = Model::default();
        let mut song = test_track(1, "/music/a.flac".into(), None);
        let told = |app: &mut Model, song| {
            let changed = LibraryEvent::Changed(vec![song]);
            let _ = update(app, Message::LibraryEvent(changed));
        };
        told(&mut app, song.clone());
        let open = Message::Tabs(tabs::Message::Open(tabs::Kind::MostPlayed));
        let _ = update(&mut app, open);

        assert_eq!(notice(&app, Listing::Library), None);
        assert!(notice(&app, Listing::MostPlayed).unwrap().starts_with("Nothing here yet"));
        song.play_count = 1;
        told(&mut app, song);
        assert_eq!(notice(&app, Listing::MostPlayed), None);

        let _ = update(&mut app, Message::SearchChanged("zzzz".to_owned()));
        for listing in [Listing::Library, Listing::MostPlayed] {
            assert_eq!(notice(&app, listing), Some("No songs match the search."));
        }
        // These say it themselves.
        assert_eq!(notice(&app, Listing::Folder), None);
        assert_eq!(notice(&app, Listing::Request), None);
    }

    #[test]
    fn every_listing_is_in_all_at_its_index() {
        for (index, listing) in Listing::ALL.into_iter().enumerate() {
            assert_eq!(listing.index(), index);
        }
    }
}
