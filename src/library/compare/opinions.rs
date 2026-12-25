//! What a sync says of the songs of the side it goes to: whether each is a
//! favourite and how many stars it has, each where this side's word is the
//! later one. How often a song was played is no opinion and is not told.
//!
//! A word is as late as its device's clock said, and a clock may be ahead:
//! no word counts as said later than now, or that device's would win for
//! good.

use std::collections::BTreeMap;

use super::{Entry, Item, There};
use crate::library::Opinion;

/// What the side `into` is to think of its songs, once it takes the later
/// word of `from`: only what changes there, and of a song that is sent
/// whatever is thought of it here. `there` is what `into` has of the songs
/// of `from`; `goes` tells which are sent.
pub(crate) fn opinions(
    from: &[Entry],
    into: &[Entry],
    there: &[There],
    now_ms: i64,
    goes: impl Fn(usize) -> bool,
) -> Vec<(Item, Opinion)> {
    let mut said: BTreeMap<Item, Opinion> = BTreeMap::new();
    for (song, (entry, &has)) in from.iter().zip(there).enumerate() {
        if let Some(item) = Item::of(song, has, &goes) {
            // Several copies of a song here have one word there.
            let word = said.entry(item).or_default();
            *word = word.latest(entry.opinion.held_to(now_ms));
        }
    }
    said.into_iter()
        .filter_map(|(item, word)| {
            let known = match item {
                Item::There(at) => into.get(at)?.opinion.held_to(now_ms),
                Item::Comes(_) => Opinion::default(),
            };
            let latest = known.latest(word);
            let mut change = Opinion::default();
            if latest.favourite.value != known.favourite.value {
                change.favourite = latest.favourite;
            }
            if latest.rating.value != known.rating.value {
                change.rating = latest.rating;
            }
            (change != Opinion::default()).then_some((item, change))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{entry, flac};
    use super::*;
    use crate::library::{Rating, Said};

    const NOW: i64 = 1_000;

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

    /// What each of the two is to think of a song both have.
    fn settled(ours: Opinion, theirs: Opinion) -> (Option<Opinion>, Option<Opinion>) {
        let (ours, theirs) = ([thought(ours)], [thought(theirs)]);
        let said = |from: &[Entry], into: &[Entry]| {
            let said = opinions(from, into, &[There::Has(0)], NOW, |_| false);
            assert!(said.len() < 2 && said.iter().all(|(item, _)| *item == Item::There(0)));
            said.first().map(|(_, opinion)| *opinion)
        };
        (said(&theirs, &ours), said(&ours, &theirs))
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
    fn a_clock_that_is_ahead_does_not_win_for_good() {
        let ahead = NOW + 1_000_000;
        // Told as said now, it holds this once.
        let (ours, _) = settled(rated(2, NOW - 1), rated(5, ahead));
        assert_eq!(ours, Some(rated(5, NOW)));
        // Once both keep it as said then, what is said here next is later.
        let kept = ours.unwrap();
        assert_eq!(settled(rated(3, NOW + 5), kept), (Some(kept), None));
        let said = |now: i64| {
            let (here, there) = ([thought(rated(3, NOW + 5))], [thought(kept)]);
            opinions(&here, &there, &[There::Has(0)], now, |_| false)
        };
        assert_eq!(said(NOW + 9), [(Item::There(0), rated(3, NOW + 5))]);
    }

    #[test]
    fn a_song_that_is_sent_takes_its_opinion_with_it() {
        let ours = [thought(rated(4, 5)), thought(favourite(false, 5)), thought(favourite(true, 5))];
        let there = [There::Lacks, There::Lacks, There::Apart { at: 0, sure: false }];
        let said = |goes: fn(usize) -> bool| opinions(&ours, &[], &there, NOW, goes);
        assert_eq!(said(|_| true), [(Item::Comes(0), rated(4, 5)), (Item::Comes(2), favourite(true, 5))]);
        assert!(said(|_| false).is_empty());
        assert_eq!(said(|song| song == 0), [(Item::Comes(0), rated(4, 5))]);
    }

    #[test]
    fn copies_of_a_song_have_one_word() {
        let ours = [thought(rated(4, 5)), thought(rated(1, 8))];
        let theirs = [thought(rated(3, 6))];
        let there = [There::Has(0), There::Apart { at: 0, sure: true }];
        let said = opinions(&ours, &theirs, &there, NOW, |_| false);
        assert_eq!(said, [(Item::There(0), rated(1, 8))]);
    }
}
