//! What the user thinks of a track: whether it is a favourite, and how
//! many stars it has. Kept in the library database alone, never in the
//! file, and by the track's row, so it stays with the track through a
//! rescan, a move and an edit of its tags.
//!
//! Each of the two is kept with when it last changed, taking it back
//! included: wherever it is told twice (here before the library kept it,
//! or on another device), what was said last holds.

/// How many stars a track has: whole ones, 1 to 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Rating(u8);

impl Rating {
    /// Every rating, the best first.
    pub(crate) const ALL: [Self; 5] = [Self(5), Self(4), Self(3), Self(2), Self(1)];

    /// The rating of so many stars; none for what is no rating.
    pub(crate) fn of(stars: i64) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|rating| i64::from(rating.0) == stars)
    }

    pub(crate) fn stars(self) -> u8 {
        self.0
    }
}

/// Something the user said, and when it last changed, in milliseconds
/// since 1970; no moment while they never said anything. In the order they
/// were said in: the moment is compared before the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct Said<T> {
    pub(crate) changed_ms: Option<i64>,
    pub(crate) value: T,
}

impl<T: Copy + PartialEq> Said<T> {
    /// `value` said at `now_ms`; nothing when that is what holds already.
    /// It is later than what it replaces whatever the clock says: one that
    /// was set back must not have the older word win.
    pub(crate) fn changed(self, value: T, now_ms: i64) -> Option<Self> {
        (value != self.value).then(|| Self {
            value,
            changed_ms: Some(
                self.changed_ms
                    .map_or(now_ms, |before| now_ms.max(before.saturating_add(1))),
            ),
        })
    }
}

impl<T: Ord> Said<T> {
    /// Whichever of the two was said last. Two said at one moment, on two
    /// devices, are told apart by what they say, so that both devices
    /// choose the same one: the favourite, and the more stars.
    fn latest(self, other: Self) -> Self {
        self.max(other)
    }
}

/// What the user thinks of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Opinion {
    pub(crate) favourite: Said<bool>,
    pub(crate) rating: Said<Option<Rating>>,
}

impl Opinion {
    /// Of each of the two, whichever was said last. One that was never
    /// said gives way, so an opinion can tell of one of them alone.
    pub(crate) fn latest(self, other: Self) -> Self {
        Self {
            favourite: self.favourite.latest(other.favourite),
            rating: self.rating.latest(other.rating),
        }
    }

    /// This, with no word of it said later than `now_ms`: what a device
    /// whose clock is ahead says would otherwise hold until then.
    pub(crate) fn held_to(self, now_ms: i64) -> Self {
        fn held<T>(said: Said<T>, now_ms: i64) -> Said<T> {
            Said {
                changed_ms: said.changed_ms.map(|changed| changed.min(now_ms)),
                ..said
            }
        }
        Self {
            favourite: held(self.favourite, now_ms),
            rating: held(self.rating, now_ms),
        }
    }

    /// This, as said by a clock that is `by_ms` ahead of the one it was said
    /// by.
    pub(crate) fn shifted_by(self, by_ms: i64) -> Self {
        fn shifted<T>(said: Said<T>, by_ms: i64) -> Said<T> {
            Said {
                changed_ms: said.changed_ms.map(|changed| changed.saturating_add(by_ms)),
                ..said
            }
        }
        Self {
            favourite: shifted(self.favourite, by_ms),
            rating: shifted(self.rating, by_ms),
        }
    }

    /// What is thought of a song once the copies `gone` are merged into
    /// the one of this opinion: a favourite if any copy was, and this
    /// one's rating, or without one the rating given last. What it takes
    /// from a copy it takes with when it was said there, or right after
    /// what this one said itself.
    pub(super) fn merged(self, gone: &[Self]) -> Self {
        let favourite = gone
            .iter()
            .map(|copy| copy.favourite)
            .filter(|favourite| favourite.value)
            .max()
            .and_then(|theirs| {
                self.favourite
                    .changed(true, theirs.changed_ms.unwrap_or_default())
            });
        let rating = gone
            .iter()
            .map(|copy| copy.rating)
            .filter(|rating| self.rating.value.is_none() && rating.value.is_some())
            .max()
            .and_then(|theirs| {
                self.rating
                    .changed(theirs.value, theirs.changed_ms.unwrap_or_default())
            });
        Self {
            favourite: favourite.unwrap_or(self.favourite),
            rating: rating.unwrap_or(self.rating),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn favourite(value: bool, changed_ms: i64) -> Opinion {
        Opinion {
            favourite: Said {
                value,
                changed_ms: Some(changed_ms),
            },
            ..Opinion::default()
        }
    }

    fn rated(stars: i64, changed_ms: i64) -> Opinion {
        Opinion {
            rating: Said {
                value: Rating::of(stars),
                changed_ms: Some(changed_ms),
            },
            ..Opinion::default()
        }
    }

    #[test]
    fn nothing_counts_as_said_later_than_now() {
        assert_eq!(favourite(true, 9).held_to(5), favourite(true, 5));
        assert_eq!(rated(3, 4).held_to(5), rated(3, 4));
        assert_eq!(Opinion::default().held_to(5), Opinion::default());
    }

    #[test]
    fn a_word_told_by_another_clock_keeps_what_it_says() {
        assert_eq!(rated(3, 4).shifted_by(-9), rated(3, -5));
        assert_eq!(favourite(true, i64::MAX).shifted_by(1), favourite(true, i64::MAX));
        assert_eq!(Opinion::default().shifted_by(5), Opinion::default());
    }

    #[test]
    fn a_rating_is_one_to_five_whole_stars() {
        assert_eq!(Rating::of(0), None);
        assert_eq!(Rating::of(6), None);
        assert_eq!(Rating::of(-1), None);
        for stars in 1..=5 {
            assert_eq!(Rating::of(stars).map(|rating| i64::from(rating.stars())), Some(stars));
        }
    }

    #[test]
    fn a_change_is_later_than_what_it_replaces_though_the_clock_was_set_back() {
        let first = Said::default().changed(true, 1_000).unwrap();
        assert_eq!(first.changed_ms, Some(1_000));
        let taken_back = first.changed(false, 400).unwrap();
        assert_eq!((taken_back.value, taken_back.changed_ms), (false, Some(1_001)));
        assert_eq!(first.latest(taken_back), taken_back);
        assert_eq!(taken_back.latest(first), taken_back);
        // Saying what holds already changes nothing, not even when.
        assert_eq!(first.changed(true, 2_000), None);
    }

    #[test]
    fn two_words_of_one_moment_come_out_the_same_whichever_is_asked_first() {
        for (left, right, wins) in [
            (favourite(true, 7), favourite(false, 7), favourite(true, 7)),
            (rated(2, 7), rated(5, 7), rated(5, 7)),
            (rated(1, 7), rated(0, 7), rated(1, 7)),
        ] {
            assert_eq!(left.latest(right), wins);
            assert_eq!(right.latest(left), wins);
        }
    }

    #[test]
    fn the_last_word_on_each_of_the_two_holds_by_itself() {
        let here = Opinion {
            rating: rated(3, 50).rating,
            ..favourite(true, 10)
        };
        let there = Opinion {
            rating: rated(5, 40).rating,
            ..favourite(false, 20)
        };
        let both = Opinion {
            rating: here.rating,
            ..there
        };
        assert_eq!(here.latest(there), both);
        assert_eq!(there.latest(here), both);
        // An opinion that tells of the rating alone leaves the favourite.
        assert_eq!(here.latest(rated(1, 60)).favourite, here.favourite);
    }

    #[test]
    fn a_merged_song_is_a_favourite_if_any_copy_was_and_keeps_the_rating_it_has() {
        let none = Opinion::default();
        let merged = none.merged(&[rated(2, 10), favourite(true, 20), rated(4, 30), rated(5, 5)]);
        assert_eq!(merged.favourite, favourite(true, 20).favourite);
        assert_eq!(merged.rating, rated(4, 30).rating);

        // A rating of its own stays, however old.
        assert_eq!(rated(1, 1).merged(&[rated(5, 99)]), rated(1, 1));
        // What the copy that stays took back is given again, later than
        // that, or the older word would come back.
        let merged = favourite(false, 500).merged(&[favourite(true, 300)]);
        assert_eq!(merged, favourite(true, 501));
        let cleared = Opinion {
            rating: Said {
                value: None,
                changed_ms: Some(500),
            },
            ..none
        };
        assert_eq!(cleared.merged(&[rated(3, 900)]), rated(3, 900));

        // A copy that is no favourite and has no stars takes nothing away.
        assert_eq!(favourite(true, 1).merged(&[favourite(false, 9)]), favourite(true, 1));
        assert_eq!(none.merged(&[none, favourite(false, 9)]), none);
    }
}
