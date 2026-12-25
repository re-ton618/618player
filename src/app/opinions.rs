//! What the user says of tracks: a favourite or not, and how many stars.
//! It shows at once, and the library is told to keep it. The library tells
//! of a track as it had it then, so what it says of these two is taken
//! only when it is the later word ([`take`]).

use super::{Effect, Listing, Model};
use crate::library::rules::Field;
use crate::library::{LibraryCommand, Opinion, Rating, SortColumn};

#[derive(Debug, Clone)]
pub(super) enum Message {
    /// The tracks are favourites from now on, or no longer.
    FavouriteChosen { tracks: Vec<i64>, favourite: bool },
    /// The tracks have these stars from now on, or none.
    RatingChosen {
        tracks: Vec<i64>,
        rating: Option<Rating>,
    },
}

pub(super) fn update(model: &mut Model, message: Message) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    let tracks = match &message {
        Message::FavouriteChosen { tracks, .. } | Message::RatingChosen { tracks, .. } => tracks,
    };
    // Only what changes, of each track that does: the library may know
    // better of the rest.
    let mut said = Vec::with_capacity(tracks.len());
    for &id in tracks {
        let Some(shown) = model.track(id).map(|track| track.opinion) else {
            continue;
        };
        let change = match message {
            Message::FavouriteChosen { favourite, .. } => shown
                .favourite
                .changed(favourite, now_ms)
                .map(|favourite| Opinion {
                    favourite,
                    ..Opinion::default()
                }),
            Message::RatingChosen { rating, .. } => {
                shown.rating.changed(rating, now_ms).map(|rating| Opinion {
                    rating,
                    ..Opinion::default()
                })
            }
        };
        said.extend(change.map(|change| (id, change)));
    }
    if said.is_empty() {
        return Vec::new();
    }
    take(model, &said);
    vec![Effect::Library(LibraryCommand::KeepOpinions(said))]
}

/// Takes what was said of these tracks on another device, where it is the
/// later word, and has the library keep it. Nothing counts as said later
/// than now, here or there: the clock of either may be, or have been, ahead.
#[allow(dead_code, reason = "the screens that sync are yet to come")]
pub(super) fn settle(model: &mut Model, said: Vec<(i64, Opinion)>) -> Vec<Effect> {
    let now_ms = (model.clock)().utc_ms;
    take_as(model, &said, |opinion| opinion.held_to(now_ms));
    if said.is_empty() {
        return Vec::new();
    }
    vec![Effect::Library(LibraryCommand::SettleOpinions { said, now_ms })]
}

/// Shows what is thought of these tracks, where it is a later word than
/// the one shown.
pub(super) fn take(model: &mut Model, told: &[(i64, Opinion)]) {
    take_as(model, told, |opinion| opinion);
}

/// [`take`], of what is shown and what is told each as `held` has it.
fn take_as(model: &mut Model, told: &[(i64, Opinion)], held: impl Fn(Opinion) -> Opinion) {
    let (mut favourites, mut ratings) = (false, false);
    for &(id, opinion) in told {
        let Some(&position) = model.track_positions.get(&id) else {
            continue;
        };
        let shown = model.tracks[position].opinion;
        let latest = held(shown).latest(held(opinion));
        if latest != shown {
            model.tracks[position].opinion = latest;
            favourites |= latest.favourite.value != shown.favourite.value;
            ratings |= latest.rating.value != shown.rating.value;
        }
    }
    if favourites {
        model.search_follows(&[Field::Favourite]);
    }
    if ratings {
        model.search_follows(&[Field::Rating]);
    }
    // The lists in the order the user chose are in another one now, where
    // that is the order of what changed.
    let reordered = match model.sort_column {
        SortColumn::Favourite => favourites,
        SortColumn::Rating => ratings,
        _ => false,
    };
    if reordered {
        model.mark_stale(Listing::Library);
        model.mark_stale(Listing::Request);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::{update as app_update, Message as AppMessage};
    use super::*;
    use crate::library::{test_track, test_update, LibraryEvent, Moment, Said, Track};

    fn app() -> Model {
        let mut app = Model {
            clock: || Moment {
                utc_ms: 1_000,
                offset_min: 0,
            },
            ..Model::default()
        };
        let tracks = (1..=3)
            .map(|id| test_track(id, PathBuf::from(format!("/music/{id}.flac")), None))
            .collect();
        let _ = tell(&mut app, LibraryEvent::Loaded(tracks));
        app
    }

    fn tell(app: &mut Model, event: LibraryEvent) -> Vec<Effect> {
        app_update(app, AppMessage::LibraryEvent(event))
    }

    fn rate(app: &mut Model, tracks: Vec<i64>, stars: i64) -> Vec<Effect> {
        let rating = Rating::of(stars);
        app_update(app, AppMessage::Opinions(Message::RatingChosen { tracks, rating }))
    }

    fn favour(app: &mut Model, tracks: Vec<i64>, favourite: bool) -> Vec<Effect> {
        let message = Message::FavouriteChosen { tracks, favourite };
        app_update(app, AppMessage::Opinions(message))
    }

    /// What `effects` ask the library to keep.
    fn kept(effects: Vec<Effect>) -> Vec<(i64, Opinion)> {
        effects
            .into_iter()
            .find_map(|effect| match effect {
                Effect::Library(LibraryCommand::KeepOpinions(said)) => Some(said),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn track(app: &Model, id: i64) -> &Track {
        app.track(id).unwrap()
    }

    #[test]
    fn what_another_device_said_holds_when_it_is_later_and_never_from_the_future() {
        let mut app = app();
        let rated = |stars, at| Opinion {
            rating: Said {
                value: Rating::of(stars),
                changed_ms: Some(at),
            },
            ..Opinion::default()
        };
        // This clock was ahead when the first was rated here; the other's is
        // ahead now. Neither wins by that: both were said by now.
        take(&mut app, &[(1, rated(2, 9_000)), (2, rated(2, 900)), (3, rated(2, 900))]);
        let said = vec![(1, rated(5, 1_000)), (2, rated(4, 9_000)), (3, rated(4, 800))];
        let effects = settle(&mut app, said.clone());
        let settled = LibraryCommand::SettleOpinions { said, now_ms: 1_000 };
        assert_eq!(effects, [Effect::Library(settled)]);
        let shown = [1, 2, 3].map(|id| track(&app, id).opinion);
        assert_eq!(shown, [rated(5, 1_000), rated(4, 1_000), rated(2, 900)]);
        // What is said here next is the later word again.
        assert_eq!(kept(rate(&mut app, vec![2], 1)), [(2, rated(1, 1_001))]);
        assert!(settle(&mut app, Vec::new()).is_empty());
    }

    #[test]
    fn what_is_said_shows_at_once_and_only_what_changed_is_kept() {
        let mut app = app();
        let said = kept(rate(&mut app, vec![1, 2, 999], 4));
        let four = Said {
            value: Rating::of(4),
            changed_ms: Some(1_000),
        };
        let only_rated = Opinion {
            rating: four,
            ..Opinion::default()
        };
        assert_eq!(said, [(1, only_rated), (2, only_rated)]);
        assert_eq!(track(&app, 1).opinion.rating, four);

        // The same again is nothing for the one that has it.
        let said = kept(rate(&mut app, vec![2, 3], 4));
        assert_eq!(said, [(3, only_rated)]);
        assert!(kept(rate(&mut app, vec![1, 2, 3], 4)).is_empty());

        // Taking both back is a change too, with its moment.
        assert_eq!(kept(favour(&mut app, vec![1], true)).len(), 1);
        let said = kept(favour(&mut app, vec![1], false));
        assert_eq!(said[0].1.favourite.changed_ms, Some(1_001));
        let said = kept(rate(&mut app, vec![1], 0));
        assert_eq!(
            said[0].1.rating,
            Said {
                value: None,
                changed_ms: Some(1_001),
            }
        );
    }

    #[test]
    fn a_track_told_as_it_was_before_does_not_undo_what_was_said_of_it() {
        let mut app = app();
        let before = track(&app, 1).clone();
        let _ = rate(&mut app, vec![1], 5);
        let _ = favour(&mut app, vec![1], true);
        let said = track(&app, 1).opinion;

        // Its tags were read, or its file moved, before the library was
        // told: the rest is taken, these two are not.
        let mut read = before.clone();
        read.apply(test_update(1, "Read"));
        let _ = tell(&mut app, LibraryEvent::MetadataBatch(vec![read]));
        assert_eq!(track(&app, 1).title, "Read");
        assert_eq!(track(&app, 1).opinion, said);
        let _ = tell(&mut app, LibraryEvent::Changed(vec![before.clone()]));
        assert_eq!(track(&app, 1).opinion, said);
        let old = vec![(1, before.opinion)];
        let _ = tell(&mut app, LibraryEvent::Opinions(old));
        assert_eq!(track(&app, 1).opinion, said);

        // A later word of the library's is taken.
        let mut later = before;
        later.opinion.rating = said.rating.changed(None, 2_000).unwrap();
        let cleared = later.opinion.rating;
        let _ = tell(&mut app, LibraryEvent::Changed(vec![later]));
        assert_eq!(track(&app, 1).opinion.rating, cleared);
        assert_eq!(track(&app, 1).opinion.favourite, said.favourite);
    }

    #[test]
    fn only_what_a_list_is_sorted_by_sorts_it_again() {
        let mut app = app();
        // The rows are made again when they are behind, and only then:
        // put in an order they are not sorted in, they tell which.
        let mut sorted_again = |by, said: &dyn Fn(&mut Model)| {
            app.sort_column = by;
            app.listed[Listing::Library.index()] = vec![2, 1, 0];
            app.stale[Listing::Library.index()] = false;
            said(&mut app);
            app.rows(Listing::Library) != [2, 1, 0]
        };
        let heart = |app: &mut Model| {
            let favourite = !track(app, 1).opinion.favourite.value;
            let _ = favour(app, vec![1], favourite);
        };
        let stars = |app: &mut Model| {
            let stars = track(app, 1).opinion.rating.value.map_or(5, |_| 0);
            let _ = rate(app, vec![1], stars);
        };
        assert!(sorted_again(SortColumn::Favourite, &heart));
        assert!(!sorted_again(SortColumn::Rating, &heart));
        assert!(sorted_again(SortColumn::Rating, &stars));
        assert!(!sorted_again(SortColumn::Favourite, &stars));
        assert!(!sorted_again(SortColumn::Title, &heart));
    }

    #[test]
    fn a_library_sorted_by_rating_follows_a_rating_and_leaves_unrated_songs_last() {
        let mut app = app();
        let _ = app_update(&mut app, AppMessage::SortChanged(SortColumn::Rating));
        let listed = |app: &Model| -> Vec<i64> {
            (0..app.rows(Listing::Library).len())
                .filter_map(|row| app.listed_track(Listing::Library, row))
                .map(|track| track.id)
                .collect()
        };
        assert_eq!(listed(&app), [1, 2, 3]);
        let _ = rate(&mut app, vec![3], 2);
        let _ = rate(&mut app, vec![2], 1);
        assert_eq!(listed(&app), [2, 3, 1]);
        let _ = app_update(&mut app, AppMessage::SortChanged(SortColumn::Rating));
        assert_eq!(listed(&app), [3, 2, 1]);
        let _ = rate(&mut app, vec![1], 5);
        assert_eq!(listed(&app), [1, 3, 2]);
        let _ = rate(&mut app, vec![1], 0);
        assert_eq!(listed(&app), [3, 2, 1]);
    }
}
