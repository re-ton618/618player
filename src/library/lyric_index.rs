//! The lyrics of every song of the library, for the Lyric Finder to search:
//! a thread of its own that is there while the tab is open.

use std::path::PathBuf;

use super::lrclib::Question;

/// A song whose lyrics are to be searched, as the library knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Song {
    pub(crate) track: i64,
    pub(crate) path: PathBuf,
    /// Which file it is of: one that is another by either is read again.
    pub(crate) size: u64,
    pub(crate) modified_ns: i64,
    /// What the lists sort it by as they sort by title.
    pub(crate) title_key: String,
    /// What LRCLIB would be asked about it; none when it cannot be.
    pub(crate) question: Option<Question>,
}

/// What the thread tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Told {
    /// Of the songs whose own lyrics are to be read, so many are.
    Reading { read: usize, of: usize },
    /// All of them are read. `unasked` are those without lyrics that LRCLIB
    /// can be asked about, and was not in the last week.
    Read {
        with: usize,
        without: usize,
        unasked: Vec<i64>,
    },
    /// What the search of this number found, best first. Told again under
    /// the same number it is more of it, found in lyrics that came since:
    /// it goes behind what was told before.
    Found { search: u64, hits: Vec<Hit> },
}

/// A song a phrase is sung in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hit {
    pub(crate) track: i64,
    /// The line it is in as it is written, with those it runs on into.
    pub(crate) said: String,
    /// When that line starts; none of lyrics without times.
    pub(crate) at_ms: Option<u64>,
}

/// The handle of the thread, which ends when this is dropped.
pub(crate) struct LyricIndex {}

impl LyricIndex {
    /// Starts it on the user's library, whose database is there by now. It
    /// reports through `tell` until that returns false.
    pub(crate) fn spawn(_tell: impl FnMut(Told) -> bool + Send + 'static) -> Self {
        todo!()
    }

    /// The songs there are: at first, and whenever the library is another.
    pub(crate) fn songs(&self, _songs: Vec<Song>) {
        todo!()
    }

    /// Looks for what was typed, in place of what was before.
    pub(crate) fn search(&self, _search: u64, _typed: String) {
        todo!()
    }

    /// These words were found for the track, which had none.
    pub(crate) fn found(&self, _track: i64, _words: String) {
        todo!()
    }
}
