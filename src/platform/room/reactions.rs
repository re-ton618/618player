//! What the people of a room make of its songs: a reaction is one of a
//! small fixed set, said by its number in it and never as text, and a song
//! has one of each from a person at most. It is said of a time a song plays
//! ([`super::Programme::play`]), not of the song: the same one played again
//! starts with none.
//!
//! A guest says all its reactions to a play at once, and the host all of
//! everybody's: whichever word came last is the whole of it, and one that
//! was lost or held back is made good by the next.

use super::Member;

/// The last plays of a room that are reacted to: what is said of one from
/// before them is not taken.
pub(crate) const MOST_PLAYS: usize = 16;
/// The people whose reactions one play has, at most. More are not taken:
/// far more than a room has at once, as those who left stay among them.
pub(crate) const MOST_REACTED: usize = 64;

/// A reaction. Its number is its place in [`Self::ALL`], from 1 on: a later
/// version may have more of them, at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Reaction {
    Like,
    Love,
    Fire,
    Laugh,
    Wow,
    Dislike,
}

impl Reaction {
    pub(crate) const ALL: [Self; 6] =
        [Self::Like, Self::Love, Self::Fire, Self::Laugh, Self::Wow, Self::Dislike];

    pub(crate) const fn emoji(self) -> &'static str {
        match self {
            Self::Like => "\u{1f44d}",
            // With the mark that has it drawn in color.
            Self::Love => "\u{2764}\u{fe0f}",
            Self::Fire => "\u{1f525}",
            Self::Laugh => "\u{1f602}",
            Self::Wow => "\u{1f62e}",
            Self::Dislike => "\u{1f44e}",
        }
    }

    /// What it is called where it is read out.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Like => "Thumbs up",
            Self::Love => "Heart",
            Self::Fire => "Fire",
            Self::Laugh => "Laughing",
            Self::Wow => "Surprised",
            Self::Dislike => "Thumbs down",
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// The reactions of a person to a play: each once at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Reactions(u8);

impl Reactions {
    /// Those of `numbers` this version knows.
    pub(super) fn of(numbers: impl Iterator<Item = u64>) -> Self {
        let known = |number: u64| {
            let place = usize::try_from(number).ok()?.checked_sub(1)?;
            Reaction::ALL.get(place)
        };
        Self(numbers.filter_map(known).fold(0, |all, reaction| all | reaction.bit()))
    }

    pub(super) fn numbers(self) -> impl Iterator<Item = u64> {
        let of = Reaction::ALL.into_iter().zip(1..);
        of.filter(move |(reaction, _)| self.has(*reaction)).map(|(_, number)| number)
    }

    pub(crate) fn has(self, reaction: Reaction) -> bool {
        self.0 & reaction.bit() != 0
    }

    /// These with `reaction` added, or taken back when it is among them.
    pub(crate) fn toggled(self, reaction: Reaction) -> Self {
        Self(self.0 ^ reaction.bit())
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// What a person of the room made of a play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reacted {
    /// Who: as they were called then, as they may have left since.
    pub(crate) member: Member,
    pub(crate) reactions: Reactions,
}
