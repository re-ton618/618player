//! What a sync tells of how the songs of both sides were listened to.

use super::{Compared, Entry, Item};
use crate::library::{ListenEnd, Moment};

/// A listen as one device tells it to another. The song and the moment it
/// started name it, by the clock it was heard by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Play {
    pub(crate) started: Moment,
    pub(crate) heard_ms: u64,
    pub(crate) counted: bool,
    pub(crate) end: Option<ListenEnd>,
}

/// The plays of a side's songs, each by the place of its song in that
/// side's list.
pub(crate) type Heard = Vec<(usize, Play)>;

/// The plays a device is to write down, each of one of its songs or of one
/// it is sent.
pub(crate) type Gained = Vec<(Item, Play)>;

/// What is to be written down on this device and on the other. `goes` tells
/// which of its songs each sends: one that is sent takes its plays with it.
pub(crate) fn plays(
    _ours: (&[Entry], &[(usize, Play)]),
    _theirs: (&[Entry], &[(usize, Play)]),
    _compared: &Compared,
    _goes: (impl Fn(usize) -> bool, impl Fn(usize) -> bool),
) -> (Gained, Gained) {
    todo!()
}
