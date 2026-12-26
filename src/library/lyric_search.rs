//! Finds where in a song's lyrics a phrase is sung, for the Lyric Finder.

use std::ops::Range;

use super::lyrics::Lyrics;

/// What was typed, ready to be looked for: as in the main search
/// ([`super::search`]) accents, capitals and punctuation do not matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Phrase(String);

impl Phrase {
    /// None of what is too short to look for: two characters it takes.
    pub(crate) fn of(_typed: &str) -> Option<Self> {
        todo!()
    }

    /// The part of `said`, a line as it is written, that is the phrase.
    pub(crate) fn part_of(&self, _said: &str) -> Option<Range<usize>> {
        todo!()
    }

    /// Where it is sung in the song: the first place it is there in whole
    /// words, else the first place at all.
    pub(super) fn place(&self, _sung: &Sung) -> Option<Place> {
        todo!()
    }
}

/// The words of a song, ready to be looked through.
#[derive(Debug)]
pub(super) struct Sung {}

impl Sung {
    pub(super) fn of(_lyrics: &Lyrics) -> Self {
        todo!()
    }
}

/// Where a phrase is in a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    /// It begins and ends where words do.
    pub(super) whole: bool,
    /// The line it is in as it is written, with those it runs on into.
    pub(super) said: String,
    /// When that line starts; none of lyrics without times.
    pub(super) at_ms: Option<u64>,
}
