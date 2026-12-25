//! The lists of tracks the workspace shows. Each is the present tracks,
//! searched, in an order of its own, and sorted only while something reads
//! it. A new one is a variant here, its order in
//! [`Model::sort_of`](super::Model), the tab that shows it here and in
//! [`Model::lists`](super::Model), what makes it another list in
//! [`super::selection`], and its columns in the view.

use super::tabs::Kind;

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

#[cfg(test)]
mod tests {
    use super::Listing;

    #[test]
    fn every_listing_is_in_all_at_its_index() {
        for (index, listing) in Listing::ALL.into_iter().enumerate() {
            assert_eq!(listing.index(), index);
        }
    }
}
