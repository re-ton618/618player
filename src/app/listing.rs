//! The lists of tracks the workspace shows. Each is the present tracks,
//! searched, in an order of its own, and sorted only while something reads
//! it. A new one is a variant here, its order in
//! [`Model::sort_of`](super::Model), the tab that shows it here and in
//! [`Model::lists`](super::Model), what makes it another list in
//! [`super::selection`], and its columns in the view.

use super::access::Music;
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

/// What a list says in place of rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Notice {
    pub(super) said: &'static str,
    /// A folder added to the library is what it takes: the list offers it.
    pub(super) adds_folder: bool,
}

impl Notice {
    const fn says(said: &'static str) -> Self {
        Self { said, adds_folder: false }
    }

    const fn asks_for_folder(said: &'static str) -> Self {
        Self { said, adds_folder: true }
    }
}

/// What the list of `listing` says while it has no song to show: that the
/// library has none, that the search finds none, or what is to be here.
/// None of those that open over something or have words of their own (a
/// playlist's, a folder's).
pub(super) fn notice(model: &Model, listing: Listing) -> Option<Notice> {
    if !model.rows(listing).is_empty() {
        return None;
    }
    if matches!(listing, Listing::Library | Listing::RecentlyAdded)
        && !model.tracks.iter().any(|track| track.present)
    {
        return no_songs(model);
    }
    let searched = !model.searched(listing).trim().is_empty();
    match listing {
        Listing::Library | Listing::RecentlyAdded | Listing::MostPlayed | Listing::Playlist
            if searched =>
        {
            Some(Notice::says("No songs match the search."))
        }
        Listing::MostPlayed => Some(Notice::says(
            "Nothing here yet. The songs you listen to show here, those you play most first.",
        )),
        _ => None,
    }
}

/// Why the library has no song, and nothing while that is not known yet.
fn no_songs(model: &Model) -> Option<Notice> {
    // Said over the list, with what to do about it (`view::access`).
    if model.access.music() != Music::Readable {
        return None;
    }
    if model.folders.is_empty() {
        return (!model.reads_folders).then_some(Notice::asks_for_folder(
            "Your library is empty. Add a folder with your music to fill it.",
        ));
    }
    Some(if model.folders.iter().all(|folder| !folder.available) {
        Notice::says(
            "The folders of your library are not there now. Their songs are back once they are.",
        )
    } else if model.reads_folders {
        Notice::says("Reading the folders of your library\u{2026}")
    } else {
        Notice::asks_for_folder("There are no songs in the folders of your library.")
    })
}

#[cfg(test)]
mod tests {
    use super::Listing;
    use crate::app::access::{self, Music};
    use crate::app::{tabs, update, Message, Model};
    use crate::library::{test_track, Folder, LibraryEvent};

    fn notice(app: &Model, listing: Listing) -> Option<&'static str> {
        super::notice(app, listing).map(|notice| notice.said)
    }

    #[test]
    fn a_library_without_songs_says_whether_it_lacks_a_folder_or_what_is_in_them() {
        let mut app = Model::default();
        let open = Message::Tabs(tabs::Message::Open(tabs::Kind::RecentlyAdded));
        let _ = update(&mut app, open);
        let mut told = |event| {
            let _ = update(&mut app, Message::LibraryEvent(event));
            let shown = super::notice(&app, Listing::Library);
            assert_eq!(super::notice(&app, Listing::RecentlyAdded), shown);
            shown.map_or(("", false), |shown| (shown.said, shown.adds_folder))
        };
        let folder = |available| Folder { id: 1, path: "/music".into(), available };

        // Not before it is known.
        assert_eq!(told(LibraryEvent::Loaded(Vec::new())), ("", false));
        let (said, adds) = told(LibraryEvent::Complete);
        assert!(said.starts_with("Your library is empty") && adds);

        // The first scan runs, and finds nothing.
        let (said, adds) = told(LibraryEvent::Folders(vec![folder(true)]));
        assert!(said.starts_with("Reading") && !adds);
        let (said, adds) = told(LibraryEvent::Complete);
        assert!(said.starts_with("There are no songs in the folders") && adds);

        // What is gone from the disk is no song of it; an unplugged drive
        // is no empty folder.
        let mut gone = test_track(1, "/music/a.flac".into(), None);
        gone.present = false;
        let (said, _) = told(LibraryEvent::Changed(vec![gone.clone()]));
        assert!(said.starts_with("There are no songs in the folders"));
        let (said, adds) = told(LibraryEvent::Folders(vec![folder(false)]));
        assert!(said.contains("are not there now") && !adds);
        gone.present = true;
        assert_eq!(told(LibraryEvent::Changed(vec![gone])), ("", false));
    }

    #[test]
    fn an_empty_library_is_no_search_without_a_match_and_no_music_that_may_not_be_read() {
        let mut app = Model::default();
        let _ = update(&mut app, Message::LibraryEvent(LibraryEvent::Complete));
        let _ = update(&mut app, Message::SearchChanged("zzzz".to_owned()));
        assert!(notice(&app, Listing::Library).unwrap().starts_with("Your library is empty"));
        let _ = update(&mut app, Message::Access(access::Message::Music(Music::Refused)));
        assert_eq!(notice(&app, Listing::Library), None);
    }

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
