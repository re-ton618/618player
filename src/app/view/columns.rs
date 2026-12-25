//! What each [`Column`] of a list of tracks is on screen: its title, the
//! order a press on it sorts by, its width, and what it tells of a track.
//! Which of them a list shows is the user's choice
//! ([`crate::app::lists::Preferences`]). Shared by the listings and the
//! queue.

use nsh_core::prelude::*;

use super::format::timestamp;
use crate::app::{dates, Layout};
use crate::app::lists::Column;
use crate::library::{Opinion, Rating, SortColumn, Track};
use crate::theme as tokens;
use crate::ui::Icon;

/// A column of a few figures (a year, a length, a count), and the least a
/// column of dates is: room for its title and the mark of its order.
const FIGURE_WIDTH: f32 = 58.0;
/// What a character of a date takes at the cells' 12pt, about.
const DATE_CHARACTER_WIDTH: f32 = 7.0;
/// A column of a word or a short figure with its unit (a format, a
/// quality): room for "320 kbps", and for its title and the mark of its
/// order.
const WORD_WIDTH: f32 = 72.0;
/// The column of the favourites' mark: room for its title and the mark of
/// its order.
const FAVOURITE_WIDTH: f32 = 88.0;
const FAVOURITE_SIZE: f32 = 11.0;
/// A rating's five stars, which fit in [`WORD_WIDTH`].
const STAR_SIZE: f32 = 11.0;
const STAR_GAP: f32 = 2.0;

/// The least a column of names is of use at.
const LEAST_NAME_WIDTH: f32 = 56.0;

/// A column's width: a share of the free space, or fixed and right-aligned.
#[derive(Clone, Copy)]
pub(super) enum Width {
    Portion(f32),
    Fixed(f32),
}

impl Width {
    pub(super) fn apply(self, element: View) -> View {
        match self {
            Self::Portion(portion) => element.flex_1().flex_grow(portion).min_w(px(0.0)),
            // A phone's text is as large as its user has it, and its
            // figures with it.
            Self::Fixed(width) => {
                let phone = Layout::current() == Layout::Mobile;
                let scale = move || if phone { font_scale().max(1.0) } else { 1.0 };
                element.w(move || px(width * scale())).flex_shrink_0().items_end()
            }
        }
    }
}

/// The least the column is of use at, at the usual text size: a few letters
/// of a name, all of a figure.
pub(super) fn least(column: Column, dates: dates::Format) -> f32 {
    match width(column, dates) {
        Width::Portion(_) => LEAST_NAME_WIDTH,
        Width::Fixed(width) => width,
    }
}

/// The title over the column.
pub(super) const fn title(column: Column) -> &'static str {
    match column {
        Column::Title => "TITLE",
        Column::Artist => "ARTIST",
        Column::Album => "ALBUM",
        Column::AlbumArtist => "ALBUM ARTIST",
        Column::Genre => "GENRE",
        Column::Year => "YEAR",
        Column::Track => "TRACK",
        Column::Time => "TIME",
        Column::Format => "FORMAT",
        Column::Quality => "QUALITY",
        Column::Added => "ADDED",
        Column::Plays => "PLAYS",
        Column::Favourite => "FAVOURITE",
        Column::Rating => "RATING",
    }
}

/// The order the column is marked by, and a press on its title sorts by,
/// where the list sorts.
pub(super) const fn sort(column: Column) -> SortColumn {
    match column {
        Column::Title => SortColumn::Title,
        Column::Artist => SortColumn::Artist,
        Column::Album => SortColumn::Album,
        Column::AlbumArtist => SortColumn::AlbumArtist,
        Column::Genre => SortColumn::Genre,
        Column::Year => SortColumn::Year,
        Column::Track => SortColumn::TrackNumber,
        Column::Time => SortColumn::Duration,
        Column::Format => SortColumn::Format,
        Column::Quality => SortColumn::Quality,
        Column::Added => SortColumn::Added,
        Column::Plays => SortColumn::Plays,
        Column::Favourite => SortColumn::Favourite,
        Column::Rating => SortColumn::Rating,
    }
}

/// How wide the column is; one of dates, as wide as `dates` writes them.
pub(super) fn width(column: Column, dates: dates::Format) -> Width {
    match column {
        Column::Title => Width::Portion(5.0),
        Column::Album => Width::Portion(4.0),
        Column::Artist | Column::AlbumArtist => Width::Portion(3.0),
        Column::Genre => Width::Portion(2.0),
        Column::Year | Column::Track | Column::Time | Column::Plays => Width::Fixed(FIGURE_WIDTH),
        Column::Format | Column::Quality | Column::Rating => Width::Fixed(WORD_WIDTH),
        Column::Favourite => Width::Fixed(FAVOURITE_WIDTH),
        Column::Added => {
            Width::Fixed((dates.longest() as f32 * DATE_CHARACTER_WIDTH).max(FIGURE_WIDTH))
        }
    }
}

/// What the column tells of `track` in words: nothing of what its tags
/// leave out, nor of what it draws ([`drawn`]).
pub(super) fn cell(column: Column, track: &Track, dates: dates::Format) -> String {
    let named = |value: &Option<String>| value.clone().unwrap_or_default();
    let counted = |value: Option<u32>| value.map(|value| value.to_string()).unwrap_or_default();
    match column {
        Column::Title => track.title.clone(),
        Column::Artist => named(&track.artist),
        Column::Album => named(&track.album),
        Column::AlbumArtist => track.shown_album_artist().unwrap_or_default().to_owned(),
        Column::Genre => named(&track.genre),
        Column::Year => counted(track.year),
        Column::Track => counted(track.track_number),
        Column::Time => track.formatted_duration(),
        Column::Format => track.format().map(Into::into).unwrap_or_default(),
        Column::Quality => track
            .quality()
            .map(|quality| quality.to_string())
            .unwrap_or_default(),
        Column::Added => timestamp(track.modified_ns, dates).unwrap_or_default(),
        Column::Plays => track.play_count.to_string(),
        Column::Favourite | Column::Rating => String::new(),
    }
}

/// What the column draws of a track, in `color`, where it draws rather
/// than writes: the mark of a favourite, or the stars of a rated track.
/// None for a column of words ([`cell`]).
pub(super) fn drawn(
    column: Column,
    opinion: impl Fn() -> Opinion + Copy + 'static,
    color: impl Fn() -> AdaptiveColor + Copy + 'static,
) -> Option<AnyElement> {
    match column {
        Column::Favourite => Some(
            when(
                move || opinion().favourite.value,
                move || {
                    view()
                        .role(AccessibilityRole::Image)
                        .label("Favourite")
                        .child(Icon::Favourite.view(FAVOURITE_SIZE).text_color(color))
                },
            )
            .into_element(),
        ),
        Column::Rating => Some(stars(move || opinion().rating.value, color).into_element()),
        _ => None,
    }
}

/// The five stars of a rating, those given in `color`; nothing without a
/// rating.
pub(super) fn stars(
    rating: impl Fn() -> Option<Rating> + 'static,
    color: impl Fn() -> AdaptiveColor + Copy + 'static,
) -> impl IntoElement {
    let rating = computed(rating);
    dynamic(move || {
        let given = rating.get().map_or(0, Rating::stars);
        if given == 0 {
            return view().into_element();
        }
        view()
            .flex_row()
            .gap(px(STAR_GAP))
            .role(AccessibilityRole::Image)
            .label(format!("{given} of 5 stars"))
            .children((1..=5).map(|nth| {
                if nth <= given {
                    Icon::Star.view(STAR_SIZE).text_color(color)
                } else {
                    Icon::StarEmpty.view(STAR_SIZE).text_color(tokens::text_faint)
                }
            }))
            .into_element()
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::library::test_track;

    #[test]
    fn a_column_tells_its_part_of_a_track_and_nothing_of_what_is_not_tagged() {
        let mut track = test_track(1, PathBuf::from("/music/album/01.flac"), Some("Album"));
        track.genre = Some("Jazz".to_owned());
        track.track_number = Some(3);
        track.play_count = 7;
        let dates = dates::Format::default();
        let told = |column| cell(column, &track, dates);

        assert_eq!(told(Column::Album), "Album");
        assert_eq!(told(Column::Genre), "Jazz");
        assert_eq!(told(Column::Track), "3");
        assert_eq!(told(Column::Plays), "7");
        assert_eq!(told(Column::AlbumArtist), "");
        assert_eq!(told(Column::Year), "");

        // Its format is its extension until its stream is read, and it
        // has no quality to tell until then.
        assert_eq!(told(Column::Format), "FLAC");
        assert_eq!(told(Column::Quality), "");
        track.bit_depth = Some(24);
        assert_eq!(cell(Column::Quality, &track, dates), "24-bit");
        track.bit_depth = None;
        track.bitrate_kbps = Some(320);
        track.codec = Some("MP3".to_owned());
        assert_eq!(cell(Column::Format, &track, dates), "MP3");
        assert_eq!(cell(Column::Quality, &track, dates), "320 kbps");
    }

    #[test]
    fn a_column_of_dates_is_as_wide_as_they_are_written() {
        let fixed = |dates| match width(Column::Added, dates) {
            Width::Fixed(width) => width,
            Width::Portion(_) => 0.0,
        };
        let short = dates::Format::default();
        let timed = dates::Format {
            time: true,
            ..short
        };
        assert!(fixed(timed) > fixed(short));
        assert!(fixed(short) >= FIGURE_WIDTH);
    }
}
