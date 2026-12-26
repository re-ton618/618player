//! The Lyric Finder: finds a song by a line of its lyrics, and plays it from
//! there.

use super::{Effect, Model};
use crate::library::lyric_index::{Hit, Song, Told};
use crate::library::Phrase;

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// This was typed in the search of the tab.
    Typed(String),
    /// The song of this id was pressed among those found.
    Pressed(i64),
    /// The index told something.
    Index(Told),
}

/// What an update asks of the index, which is there while the tab is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Work {
    /// The songs there are: the index starts with the first word of them.
    Songs(Vec<Song>),
    Search { search: u64, typed: String },
    /// These words were found for the track.
    Found { track: i64, words: String },
    /// The tab was closed.
    Close,
}

#[derive(Debug, Clone, Default)]
pub(super) struct State {}

/// What the bar under the search says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Bar {
    /// The songs' own lyrics are read.
    Reading { read: usize, of: usize },
    /// Missing ones are looked up, unless that rests for a while.
    Fetching { asked: usize, of: usize, rests: Option<super::lyrics_lookup::Rests> },
    /// There is nothing left to do. How many songs have none is told where
    /// the lookup is off.
    Done { with: usize, without: Option<usize> },
}

impl State {
    /// What is typed in the search.
    pub(super) fn typed(&self) -> &str {
        todo!()
    }

    /// The phrase the songs were found by, and these; none before there is
    /// one long enough to look for. It is the one before while the songs of
    /// the next are looked for.
    pub(super) fn found(&self) -> Option<(&Phrase, &[Hit])> {
        todo!()
    }
}

/// How far reading and looking up are; none while the tab was just opened.
pub(super) fn bar(_model: &Model) -> Option<Bar> {
    todo!()
}

pub(super) fn update(_model: &mut Model, _message: Message) -> Vec<Effect> {
    todo!()
}

/// Has the index be there while the tab is open, with the library as it is.
/// After every update.
pub(super) fn sync(_model: &mut Model) -> Vec<Effect> {
    Vec::new()
}
