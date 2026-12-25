//! What a sync says of the songs of both sides: whether each is a favourite
//! and how many stars it has. The latest word there is of a song on either
//! side holds on both, and of every copy of it. How often a song was played
//! is no opinion and is not told.
//!
//! When a word was said is told by the clock of the device it was said on,
//! and one clock may be ahead of the other: the two are compared as they are
//! now, and the difference is taken off ([`Opinion::shifted_by`]) before
//! anything gets here. A word may still be from the future, said before its
//! clock was put right. It counts as said now, and its own device is told
//! so: it would be the later one again at every sync until that day.

use std::collections::HashMap;

use super::{Compared, Entry, Item, There};
use crate::library::Opinion;

/// What is to be thought of a song on the side it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) item: Item,
    /// What was thought of it there, and of each of the two what is from now
    /// on, where that is anything else.
    pub(crate) was: Opinion,
    pub(crate) word: Opinion,
}

/// What a number of changes come to, for whoever is to agree to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Tally {
    /// The songs that become favourites, and those that no longer are.
    pub(crate) hearts: usize,
    pub(crate) hearts_gone: usize,
    /// The songs that get another rating, and those that lose theirs.
    pub(crate) ratings: usize,
    pub(crate) ratings_gone: usize,
}

impl Tally {
    pub(crate) fn of(changes: &[Change]) -> Self {
        let mut tally = Self::default();
        for Change { was, word, .. } in changes {
            if word.favourite.changed_ms.is_some() && word.favourite.value != was.favourite.value {
                let count = if word.favourite.value { &mut tally.hearts } else { &mut tally.hearts_gone };
                *count += 1;
            }
            if word.rating.changed_ms.is_some() && word.rating.value != was.rating.value {
                let count = if word.rating.value.is_some() { &mut tally.ratings } else { &mut tally.ratings_gone };
                *count += 1;
            }
        }
        tally
    }

    /// The two as one.
    pub(crate) fn with(self, other: Self) -> Self {
        Self {
            hearts: self.hearts + other.hearts,
            hearts_gone: self.hearts_gone + other.hearts_gone,
            ratings: self.ratings + other.ratings,
            ratings_gone: self.ratings_gone + other.ratings_gone,
        }
    }

    pub(crate) fn is_nothing(self) -> bool {
        self == Self::default()
    }
}

/// What is to change on this device and on the other. `goes` tells which of
/// its songs each sends: one that is sent takes its opinion with it.
pub(crate) fn opinions(
    ours: &[Entry],
    theirs: &[Entry],
    compared: &Compared,
    now_ms: i64,
    goes: (impl Fn(usize) -> bool, impl Fn(usize) -> bool),
) -> (Vec<Change>, Vec<Change>) {
    // The songs of both, theirs behind this device's own, in sets of one.
    let count = ours.len() + theirs.len();
    let mut set: Vec<usize> = (0..count).collect();
    for (at, there) in compared.ours.iter().enumerate().take(ours.len()) {
        let same = match *there {
            There::Twice(better) => Some(better).filter(|better| *better < ours.len()),
            there => there.same().filter(|same| *same < theirs.len()).map(|same| same + ours.len()),
        };
        same.into_iter().for_each(|same| join(&mut set, at, same));
    }
    for (at, there) in compared.theirs.iter().enumerate().take(theirs.len()) {
        let same = match *there {
            There::Twice(better) => {
                Some(better).filter(|better| *better < theirs.len()).map(|better| better + ours.len())
            }
            there => there.same().filter(|same| *same < ours.len()),
        };
        same.into_iter().for_each(|same| join(&mut set, at + ours.len(), same));
    }

    let entry = |at: usize| ours.get(at).unwrap_or_else(|| &theirs[at - ours.len()]);
    let is_sent = |at: usize| match at.checked_sub(ours.len()) {
        None => goes.0(at),
        Some(at) => goes.1(at),
    };
    // Of each set the latest word, and whether it is on both sides then.
    let mut words: HashMap<usize, (Opinion, [bool; 2])> = HashMap::new();
    for at in 0..count {
        let (word, is_on) = words.entry(root(&mut set, at)).or_default();
        *word = word.latest(entry(at).opinion.held_to(now_ms));
        let side = usize::from(at >= ours.len());
        is_on[side] = true;
        is_on[1 - side] |= is_sent(at);
    }
    let (mut here, mut there) = (Vec::new(), Vec::new());
    for at in 0..count {
        let (word, is_on) = words[&root(&mut set, at)];
        if is_on != [true; 2] {
            continue;
        }
        let (side, other, place) = match at.checked_sub(ours.len()) {
            None => (&mut here, &mut there, at),
            Some(at) => (&mut there, &mut here, at),
        };
        side.extend(change(Item::There(place), entry(at).opinion, word, now_ms));
        if is_sent(at) {
            other.extend(change(Item::Comes(place), Opinion::default(), word, now_ms));
        }
    }
    (here, there)
}

/// What is to change of the song of `item`, of which `was` was thought;
/// nothing when that is `word` already.
fn change(item: Item, was: Opinion, word: Opinion, now_ms: i64) -> Option<Change> {
    let is_ahead = |changed_ms: Option<i64>| changed_ms.is_some_and(|changed| changed > now_ms);
    let mut told = Opinion::default();
    if word.favourite.value != was.favourite.value || is_ahead(was.favourite.changed_ms) {
        told.favourite = word.favourite;
    }
    if word.rating.value != was.rating.value || is_ahead(was.rating.changed_ms) {
        told.rating = word.rating;
    }
    let change = Change {
        item,
        was,
        word: told,
    };
    (told != Opinion::default()).then_some(change)
}

fn root(set: &mut [usize], mut at: usize) -> usize {
    while set[at] != at {
        set[at] = set[set[at]];
        at = set[at];
    }
    at
}

fn join(set: &mut [usize], one: usize, other: usize) {
    let (one, other) = (root(set, one), root(set, other));
    set[one.max(other)] = one.min(other);
}

#[cfg(test)]
mod tests {
    use super::super::songs;
    use super::super::tests::{entry, flac, mp3};
    use super::*;
    use crate::library::{Rating, Said};

    const NOW: i64 = 1_000;
    const NONE: fn(usize) -> bool = |_| false;

    fn favourite(value: bool, at: i64) -> Opinion {
        Opinion {
            favourite: Said {
                value,
                changed_ms: Some(at),
            },
            ..Opinion::default()
        }
    }

    fn rated(stars: i64, at: i64) -> Opinion {
        Opinion {
            rating: Said {
                value: Rating::of(stars),
                changed_ms: Some(at),
            },
            ..Opinion::default()
        }
    }

    fn thought(opinion: Opinion) -> Entry {
        Entry {
            opinion,
            ..entry(1, "One", flac())
        }
    }

    /// What is to change of a song both have, on this side and on the other.
    fn settled(ours: Opinion, theirs: Opinion) -> (Option<Opinion>, Option<Opinion>) {
        settled_at(NOW, ours, theirs)
    }

    fn settled_at(now: i64, ours: Opinion, theirs: Opinion) -> (Option<Opinion>, Option<Opinion>) {
        let (ours, theirs) = ([thought(ours)], [thought(theirs)]);
        let compared = songs(&ours, &theirs);
        let (here, there) = opinions(&ours, &theirs, &compared, now, (NONE, NONE));
        let only = |changes: Vec<Change>| {
            assert!(changes.len() < 2 && changes.iter().all(|change| change.item == Item::There(0)));
            changes.first().map(|change| change.word)
        };
        (only(here), only(there))
    }

    #[test]
    fn the_later_word_of_each_holds_on_both() {
        assert_eq!(settled(favourite(true, 5), favourite(false, 4)), (None, Some(favourite(true, 5))));
        // Taking it back is a word too, and what was never said is none.
        assert_eq!(settled(favourite(true, 5), favourite(false, 6)), (Some(favourite(false, 6)), None));
        assert_eq!(settled(rated(4, 5), Opinion::default()), (None, Some(rated(4, 5))));
        assert_eq!(settled(rated(4, 5), rated(4, 9)), (None, None));
        assert_eq!(settled(Opinion::default(), Opinion::default()), (None, None));
        // Each of the two by itself.
        let ours = Opinion { rating: rated(2, 7).rating, ..favourite(true, 3) };
        let theirs = Opinion { rating: rated(5, 3).rating, ..favourite(false, 7) };
        assert_eq!(settled(ours, theirs), (Some(favourite(false, 7)), Some(rated(2, 7))));
        // Said at one moment, both choose the same.
        assert_eq!(settled(rated(2, 5), rated(3, 5)), (Some(rated(3, 5)), None));
    }

    #[test]
    fn a_clock_that_is_ahead_takes_no_word_back_that_was_said_after_it() {
        // The phone's clock is a day ahead: it says 2 stars, and an hour on
        // this device says 5. That is a sync, and one more after it.
        let ahead = 24 * 3_600_000;
        let (hour, noon) = (3_600_000, 1_000_000_000);
        let phone = rated(2, noon + ahead).shifted_by(-ahead);
        assert_eq!(settled_at(noon + hour, Opinion::default(), phone).0, Some(rated(2, noon)));
        let here = rated(5, noon + hour);
        assert_eq!(settled_at(noon + 2 * hour, here, phone), (None, Some(here)));
        // Told in the phone's own time, it is the later word there as well.
        let told = here.shifted_by(ahead);
        assert_eq!(rated(2, noon + ahead).latest(told), told);
    }

    #[test]
    fn a_word_from_before_a_clock_was_put_right_is_written_down_as_said_now() {
        // Said by a clock that was ahead and no longer is.
        let ahead = rated(2, NOW + 1_000_000);
        assert_eq!(settled(rated(5, NOW - 1), ahead), (Some(rated(2, NOW)), Some(rated(2, NOW))));
        // Both keep it as said then, so that what is said next is later.
        let kept = rated(2, NOW);
        assert_eq!(settled_at(NOW + 9, rated(3, NOW + 5), kept), (None, Some(rated(3, NOW + 5))));
        // Written down is all it is: nothing of it is told as a change.
        let same = [Change { item: Item::There(0), was: ahead, word: rated(2, NOW) }];
        assert!(Tally::of(&same).is_nothing());
    }

    #[test]
    fn a_song_that_is_sent_takes_its_opinion_with_it() {
        let named = |title: &str, opinion| Entry { opinion, ..entry(1, title, flac()) };
        let ours = [
            named("One", rated(4, 5)),
            named("Two", Opinion::default()),
            named("Three", favourite(true, 5)),
        ];
        let compared = songs(&ours, &[]);
        let said = |goes: fn(usize) -> bool| {
            let (here, there) = opinions(&ours, &[], &compared, NOW, (goes, NONE));
            assert!(here.is_empty());
            there.iter().map(|change| (change.item, change.word)).collect::<Vec<_>>()
        };
        assert_eq!(said(|_| true), [(Item::Comes(0), rated(4, 5)), (Item::Comes(2), favourite(true, 5))]);
        assert!(said(NONE).is_empty());
        assert_eq!(said(|song| song == 0), [(Item::Comes(0), rated(4, 5))]);
    }

    #[test]
    fn every_copy_of_a_song_gets_the_latest_word_of_them_all() {
        let copy = |id, format, opinion| Entry { opinion, ..entry(id, "One", format) };
        let ours = [copy(1, flac(), rated(4, 5)), copy(2, mp3(320), rated(1, 8))];
        let both = |ours: &[Entry], theirs: &[Entry], goes: fn(usize) -> bool| {
            let compared = songs(ours, theirs);
            let (here, there) = opinions(ours, theirs, &compared, NOW, (goes, NONE));
            let told = |changes: Vec<Change>| -> Vec<(Item, Opinion)> {
                changes.iter().map(|change| (change.item, change.word)).collect()
            };
            (told(here), told(there))
        };
        // Said last on the second copy here, and then on the one there.
        let (first, second) = (Item::There(0), Item::There(1));
        let (here, there) = both(&ours, &[copy(7, flac(), rated(3, 6))], NONE);
        assert_eq!((here, there), (vec![(first, rated(1, 8))], vec![(first, rated(1, 8))]));
        let (here, there) = both(&ours, &[copy(7, flac(), rated(3, 9))], NONE);
        assert_eq!(here, [(first, rated(3, 9)), (second, rated(3, 9))]);
        assert!(there.is_empty());
        // The better one goes alone, with the word of the other.
        let (here, there) = both(&ours, &[], |song| song == 0);
        assert_eq!((here, there), (vec![(first, rated(1, 8))], vec![(Item::Comes(0), rated(1, 8))]));
        // Nothing is said of copies the other side has nothing of.
        assert_eq!(both(&ours, &[], NONE), (Vec::new(), Vec::new()));
    }

    #[test]
    fn what_changes_is_counted_and_what_is_taken_away_by_itself() {
        let change = |was, word| Change { item: Item::There(0), was, word };
        let tally = Tally::of(&[
            change(Opinion::default(), favourite(true, 5)),
            change(favourite(true, 1), favourite(false, 5)),
            change(rated(2, 1), rated(4, 5)),
            change(rated(2, 1), rated(0, 5)),
            change(Opinion::default(), rated(1, 5)),
        ]);
        let expected = Tally { hearts: 1, hearts_gone: 1, ratings: 2, ratings_gone: 1 };
        assert_eq!(tally, expected);
        assert!(!tally.is_nothing());
    }
}
